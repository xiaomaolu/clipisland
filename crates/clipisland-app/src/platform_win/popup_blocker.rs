//! Native event-driven Windows Popup Blocker ("弹窗拦截") + Huorong-style Crosshair Window Picker.
//!
//! - Uses `SetWinEventHook(EVENT_OBJECT_SHOW)` with `WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS`
//!   on a dedicated message-loop thread (zero polling, 0% idle CPU, zero kernel driver).
//! - Interactive window picker highlights any hovered popup window on screen with live process/class
//!   HUD and captures + dismisses it in a single click.

use crate::platform_win::d2d_kit;
use crate::platform_win::layered_surface::LayeredD2dSurface;
use crate::platform_win::messages::{WM_POPUP_BLOCKED, WM_POPUP_PICKED};
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use clipisland_core::popup_blocker::{
    is_protected_system_window, normalize_process_leaf, CompiledPopupMatcher, PopupBlockEvent,
    PopupBlockerConfig,
    PopupWindowSnapshot, MAX_POPUP_LOG_ENTRIES,
};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GetClassNameW,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, LoadCursorW, PeekMessageW, PostMessageW,
    PostThreadMessageW, RegisterClassW, SetForegroundWindow, ShowWindow, TranslateMessage,
    EVENT_OBJECT_SHOW, GWL_EXSTYLE, GWL_STYLE, IDC_CROSS, MSG, OBJID_WINDOW, PM_NOREMOVE,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE,
    SW_RESTORE, SW_SHOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONUP, WNDCLASSW,
    WS_CAPTION, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

struct SharedBlockerState {
    enabled_fast: AtomicBool,
    island_hwnd_raw: AtomicIsize,
    /// Precompiled per-process rule table (swapped atomically on config changes).
    matcher: RwLock<Arc<CompiledPopupMatcher>>,
    recent_log: Mutex<VecDeque<PopupBlockEvent>>,
    pending_events: Mutex<VecDeque<PopupBlockEvent>>,
    recent_hwnd_hits: Mutex<HashMap<isize, Instant>>,
}

static SHARED: OnceLock<Arc<SharedBlockerState>> = OnceLock::new();

fn shared_state() -> &'static Arc<SharedBlockerState> {
    SHARED.get_or_init(|| {
        Arc::new(SharedBlockerState {
            enabled_fast: AtomicBool::new(false),
            island_hwnd_raw: AtomicIsize::new(0),
            matcher: RwLock::new(Arc::new(CompiledPopupMatcher::default())),
            recent_log: Mutex::new(VecDeque::with_capacity(MAX_POPUP_LOG_ENTRIES)),
            pending_events: Mutex::new(VecDeque::new()),
            recent_hwnd_hits: Mutex::new(HashMap::new()),
        })
    })
}

fn install_config(st: &SharedBlockerState, cfg: &PopupBlockerConfig) {
    let compiled = Arc::new(cfg.compile());
    // No active rules => the hook returns right after the first atomic load.
    st.enabled_fast
        .store(cfg.enabled && !compiled.is_empty(), Ordering::Release);
    if let Ok(mut guard) = st.matcher.write() {
        *guard = compiled;
    }
}

/// Handle for the background WinEvent popup blocker thread.
pub struct PopupBlockerWorker {
    thread_id: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
}

impl PopupBlockerWorker {
    pub fn start(island_hwnd: HWND, initial_cfg: PopupBlockerConfig) -> Self {
        let st = shared_state().clone();
        st.island_hwnd_raw
            .store(island_hwnd.0 as isize, Ordering::Release);
        install_config(&st, &initial_cfg);

        let thread_id = Arc::new(AtomicU32::new(0));
        let tid_clone = thread_id.clone();
        let join = thread::Builder::new()
            .name("clipisland-popup-blocker".into())
            .spawn(move || run_blocker_loop(tid_clone))
            .ok();

        Self { thread_id, join }
    }

    pub fn update_config(&self, cfg: &PopupBlockerConfig) {
        install_config(shared_state(), cfg);
    }

    /// Drains newly intercepted popup events since the last `WM_POPUP_BLOCKED` message.
    pub fn drain_pending_events(&self) -> Vec<PopupBlockEvent> {
        let st = shared_state();
        if let Ok(mut q) = st.pending_events.lock() {
            q.drain(..).collect()
        } else {
            Vec::new()
        }
    }

    /// Returns the bounded ring buffer of recent intercepted popups (newest first) for Settings UI.
    pub fn recent_log_snapshot() -> Vec<PopupBlockEvent> {
        let st = shared_state();
        if let Ok(q) = st.recent_log.lock() {
            q.iter().rev().cloned().collect()
        } else {
            Vec::new()
        }
    }

    /// Number of entries in the recent intercept log (no clone; used by layout/scroll math).
    pub fn recent_log_len() -> usize {
        shared_state().recent_log.lock().map(|q| q.len()).unwrap_or(0)
    }

    /// Clears recent log entries matching a rule that was allowed/deleted by the user.
    pub fn remove_log_for_rule(rule_id: &str) {
        let st = shared_state();
        if let Ok(mut q) = st.recent_log.lock() {
            q.retain(|ev| ev.rule_id != rule_id);
        }
    }
}

impl Drop for PopupBlockerWorker {
    fn drop(&mut self) {
        let st = shared_state();
        st.enabled_fast.store(false, Ordering::Release);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn run_blocker_loop(tid_slot: Arc<AtomicU32>) {
    unsafe {
        let mut init_msg = MSG::default();
        let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
        tid_slot.store(GetCurrentThreadId(), Ordering::Release);

        let hook = SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            None,
            Some(popup_winevent_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
    }
}

unsafe fn query_process_leaf(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return String::new();
    };
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        proc_h,
        PROCESS_NAME_FORMAT(0),
        windows::core::PWSTR(buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok();
    let _ = CloseHandle(proc_h);
    if !ok || len == 0 {
        return String::new();
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    normalize_process_leaf(&full)
}

unsafe fn read_window_title(hwnd: HWND) -> String {
    let mut title_buf = [0u16; 256];
    let title_len = GetWindowTextW(hwnd, &mut title_buf);
    if title_len > 0 {
        String::from_utf16_lossy(&title_buf[..title_len as usize])
    } else {
        String::new()
    }
}

/// Builds a snapshot for a visible window of an already-resolved process.
/// `fetch_title` = false skips the cross-process `GetWindowTextW` round-trip.
unsafe fn snapshot_for_process(
    hwnd: HWND,
    process_name: String,
    fetch_title: bool,
) -> Option<(PopupWindowSnapshot, RECT)> {
    let mut rc = RECT::default();
    if GetWindowRect(hwnd, &mut rc).is_err() {
        return None;
    }
    let width = (rc.right - rc.left).max(0);
    let height = (rc.bottom - rc.top).max(0);
    if width < 24 || height < 24 {
        return None;
    }

    let mut cls_buf = [0u16; 160];
    let cls_len = GetClassNameW(hwnd, &mut cls_buf);
    let window_class = if cls_len > 0 {
        String::from_utf16_lossy(&cls_buf[..cls_len as usize])
    } else {
        String::new()
    };

    let title = if fetch_title {
        read_window_title(hwnd)
    } else {
        String::new()
    };

    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;

    Some((
        PopupWindowSnapshot {
            process_name,
            window_class,
            title,
            width,
            height,
            is_topmost: (ex_style & WS_EX_TOPMOST.0) != 0,
            is_toolwindow: (ex_style & WS_EX_TOOLWINDOW.0) != 0,
            is_popup_style: (style & WS_POPUP.0) != 0,
        },
        rc,
    ))
}

unsafe fn inspect_hwnd_snapshot(hwnd: HWND) -> Option<(PopupWindowSnapshot, RECT)> {
    if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() {
        return None;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == GetCurrentProcessId() {
        return None;
    }
    let process_name = query_process_leaf(pid);
    if process_name.is_empty() {
        return None;
    }
    snapshot_for_process(hwnd, process_name, true)
}

unsafe fn dismiss_popup_window(hwnd: HWND, snap: &PopupWindowSnapshot) {
    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
    // Borderless ad popups often ignore WM_CLOSE; hiding them immediately keeps desktop clean.
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    if snap.is_popup_style && (style & WS_CAPTION.0) == 0 {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// PID -> normalized exe leaf cache, only touched by the hook thread. Avoids an
/// `OpenProcess` + `QueryFullProcessImageNameW` pair for every window shown system-wide.
/// Entries expire so a recycled PID never keeps a stale name for long.
const PID_CACHE_TTL_SECS: u64 = 30;
const PID_CACHE_MAX: usize = 256;

thread_local! {
    static PID_LEAF_CACHE: RefCell<HashMap<u32, (String, Instant)>> =
        RefCell::new(HashMap::new());
}

/// Returns the process leaf only when `matcher` has rules for it (no allocation on miss).
unsafe fn watched_process_leaf(pid: u32, matcher: &CompiledPopupMatcher) -> Option<String> {
    PID_LEAF_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let now = Instant::now();
        let fresh = cache
            .get(&pid)
            .is_some_and(|(_, ts)| now.duration_since(*ts).as_secs() < PID_CACHE_TTL_SECS);
        if !fresh {
            if cache.len() >= PID_CACHE_MAX {
                cache.retain(|_, (_, ts)| now.duration_since(*ts).as_secs() < PID_CACHE_TTL_SECS);
                if cache.len() >= PID_CACHE_MAX {
                    cache.clear();
                }
            }
            // Empty names (access denied / exited) are cached too so elevated processes are
            // not re-opened on every show event.
            cache.insert(pid, (query_process_leaf(pid), now));
        }
        let (leaf, _) = cache.get(&pid)?;
        if !leaf.is_empty() && matcher.watches_process(leaf) {
            Some(leaf.clone())
        } else {
            None
        }
    })
}

unsafe extern "system" fn popup_winevent_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event != EVENT_OBJECT_SHOW || id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }
    let st = shared_state();
    if !st.enabled_fast.load(Ordering::Relaxed) {
        return;
    }
    if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == GetCurrentProcessId() {
        return;
    }
    let Some(matcher) = st.matcher.read().ok().map(|g| Arc::clone(&g)) else {
        return;
    };
    // Cheap rejection: the vast majority of windows belong to processes no rule targets.
    let Some(process_name) = watched_process_leaf(pid, &matcher) else {
        return;
    };
    let needs_title = matcher.needs_title(&process_name);
    let Some((mut snap, _)) = snapshot_for_process(hwnd, process_name, needs_title) else {
        return;
    };
    let Some(m) = matcher.evaluate(&snap) else {
        return;
    };
    if !needs_title {
        // Title is only needed for the intercept log once a rule actually matched.
        snap.title = read_window_title(hwnd);
    }

    // Debounce repeat EVENT_OBJECT_SHOW bursts on the same HWND within 1.5s.
    let now_inst = Instant::now();
    if let Ok(mut seen) = st.recent_hwnd_hits.lock() {
        if seen.len() > 32 {
            seen.retain(|_, ts| now_inst.duration_since(*ts).as_secs_f32() < 8.0);
        }
        if let Some(prev) = seen.get(&(hwnd.0 as isize)) {
            if now_inst.duration_since(*prev).as_secs_f32() < 1.5 {
                dismiss_popup_window(hwnd, &snap);
                return;
            }
        }
        seen.insert(hwnd.0 as isize, now_inst);
    }

    dismiss_popup_window(hwnd, &snap);

    let ev = PopupBlockEvent {
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
        process_name: snap.process_name,
        window_class: snap.window_class,
        title: snap.title,
        rule_id: m.rule_id,
        rule_name: m.rule_name,
        builtin: m.builtin,
    };

    if let Ok(mut log) = st.recent_log.lock() {
        if log.len() >= MAX_POPUP_LOG_ENTRIES {
            log.pop_front();
        }
        log.push_back(ev.clone());
    }
    if let Ok(mut pending) = st.pending_events.lock() {
        pending.push_back(ev);
    }

    let island_raw = st.island_hwnd_raw.load(Ordering::Acquire);
    if island_raw != 0 {
        let _ = PostMessageW(
            HWND(island_raw as *mut core::ffi::c_void),
            WM_POPUP_BLOCKED,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

// ================================================================================================
// Interactive Huorong-style Crosshair Window Picker Overlay
// ================================================================================================

const PICKER_CLASS: PCWSTR = w!("ClipIslandPopupPickerClass");

struct PickerTarget {
    hwnd: HWND,
    rect: RECT,
    snap: PopupWindowSnapshot,
}

struct PickerState {
    hwnd: HWND,
    island_hwnd: HWND,
    settings_hwnd: Option<HWND>,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
    surface: Option<LayeredD2dSurface>,
    typo: TypographyContext,
    hovered: Option<PickerTarget>,
}

thread_local! {
    static PICKER: RefCell<Option<PickerState>> = const { RefCell::new(None) };
    static LAST_PICKED: RefCell<Option<PopupWindowSnapshot>> = const { RefCell::new(None) };
}

/// Drops any open popup-picker Direct2D surface on the UI thread before process exit.
pub fn release_thread_picker() {
    PICKER.with(|slot| {
        let _ = slot.borrow_mut().take();
    });
}

/// Takes the snapshot captured by the user in the crosshair window picker (`WM_POPUP_PICKED`).
pub fn take_picked_popup_snapshot() -> Option<PopupWindowSnapshot> {
    LAST_PICKED.with(|slot| slot.borrow_mut().take())
}

/// Opens the full-screen crosshair window picker so the user can hover any popup on screen
/// and click once to capture its `(process, class, title)` rule and immediately close it.
pub fn start_window_picker(island_hwnd: HWND, settings_hwnd: Option<HWND>) {
    let already_open = PICKER.with(|slot| slot.borrow().is_some());
    if already_open {
        return;
    }

    unsafe {
        if let Some(sh) = settings_hwnd {
            let _ = ShowWindow(sh, SW_HIDE);
        }

        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(picker_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: PICKER_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(800);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(600);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PICKER_CLASS,
            w!("布吉岛 定位拦截弹窗"),
            WS_POPUP,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            hinst,
            None,
        ) else {
            if let Some(sh) = settings_hwnd {
                let _ = ShowWindow(sh, SW_SHOW);
            }
            return;
        };

        let Ok(typo) = TypographyContext::shared() else {
            let _ = DestroyWindow(hwnd);
            if let Some(sh) = settings_hwnd {
                let _ = ShowWindow(sh, SW_SHOW);
            }
            return;
        };
        let d2d_factory: Option<ID2D1Factory> =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok();
        let surface = d2d_factory
            .as_ref()
            .and_then(|f| LayeredD2dSurface::new(f, vw, vh).ok());

        PICKER.with(|slot| {
            *slot.borrow_mut() = Some(PickerState {
                hwnd,
                island_hwnd,
                settings_hwnd,
                vx,
                vy,
                vw,
                vh,
                surface,
                typo,
                hovered: None,
            });
        });

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        update_picker_hover(pt.x, pt.y);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        render_picker();
    }
}

unsafe fn find_target_under_point(px: i32, py: i32) -> Option<PickerTarget> {
    struct SearchCtx {
        px: i32,
        py: i32,
        self_pid: u32,
        found: Option<PickerTarget>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return BOOL(1);
        }
        if ctx.px < rc.left || ctx.px >= rc.right || ctx.py < rc.top || ctx.py >= rc.bottom {
            return BOOL(1);
        }
        let Some((snap, rect)) = inspect_hwnd_snapshot(hwnd) else {
            return BOOL(1);
        };
        if is_protected_system_window(&snap.process_name, &snap.window_class) {
            return BOOL(1);
        }
        ctx.found = Some(PickerTarget { hwnd, rect, snap });
        BOOL(0) // Stop at topmost matching non-system window!
    }

    let mut ctx = SearchCtx {
        px,
        py,
        self_pid: GetCurrentProcessId(),
        found: None,
    };
    let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut SearchCtx as isize));
    ctx.found
}

fn update_picker_hover(screen_x: i32, screen_y: i32) {
    let target = unsafe { find_target_under_point(screen_x, screen_y) };
    let changed = PICKER.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ref mut st) = *guard else {
            return false;
        };
        let same = match (&st.hovered, &target) {
            (Some(a), Some(b)) => a.hwnd == b.hwnd && a.rect == b.rect,
            (None, None) => true,
            _ => false,
        };
        if !same {
            st.hovered = target;
            true
        } else {
            false
        }
    });
    if changed {
        render_picker();
    }
}

fn render_picker() {
    PICKER.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut st) = *guard else {
            return;
        };
        let Some(ref mut surf) = st.surface else {
            return;
        };
        let rt: ID2D1RenderTarget = surf.rt.clone().into();
        let vw = st.vw as f32;
        let vh = st.vh as f32;

        unsafe {
            rt.BeginDraw();
            // Subtle dark alpha scrim (>= 0.03 so every pixel is hittable by Win32 mouse events)
            rt.Clear(Some(&windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                r: 0.02,
                g: 0.03,
                b: 0.05,
                a: 0.14,
            }));

            if let Some(ref t) = st.hovered {
                let left = (t.rect.left - st.vx) as f32;
                let top = (t.rect.top - st.vy) as f32;
                let right = (t.rect.right - st.vx) as f32;
                let bottom = (t.rect.bottom - st.vy) as f32;
                let hl_rect = D2D_RECT_F {
                    left,
                    top,
                    right,
                    bottom,
                };
                if let Some(b_fill) = d2d_kit::cached_brush(&rt, [0.94, 0.27, 0.27, 0.16]) {
                    rt.FillRectangle(&hl_rect, &b_fill);
                }
                if let Some(b_stroke) = d2d_kit::cached_brush(&rt, [0.96, 0.25, 0.25, 0.96]) {
                    rt.DrawRectangle(&hl_rect, &b_stroke, 3.0, None);
                }
            }

            // Floating HUD banner at top-center of primary screen (0..vw)
            let hud_w = 560.0f32.min(vw - 32.0);
            let hud_h = 46.0f32;
            let hud_l = (vw - hud_w) * 0.5;
            let hud_t = 28.0f32.min((vh - hud_h).max(8.0));
            let hud_rect = D2D_RECT_F {
                left: hud_l,
                top: hud_t,
                right: hud_l + hud_w,
                bottom: hud_t + hud_h,
            };
            let hud_rr = D2D1_ROUNDED_RECT {
                rect: hud_rect,
                radiusX: 12.0,
                radiusY: 12.0,
            };
            if let Some(b_bg) = d2d_kit::cached_brush(&rt, [0.09, 0.10, 0.13, 0.94]) {
                rt.FillRoundedRectangle(&hud_rr, &b_bg);
            }
            if let Some(b_bd) = d2d_kit::cached_brush(&rt, [0.96, 0.25, 0.25, 0.85]) {
                rt.DrawRoundedRectangle(&hud_rr, &b_bd, 1.5, None);
            }
            let hud_text = if let Some(ref t) = st.hovered {
                let title_part = if t.snap.title.trim().is_empty() {
                    String::new()
                } else {
                    let short: String = t.snap.title.trim().chars().take(16).collect();
                    format!(" · {short}")
                };
                format!(
                    "目标：{} ({}){}   |   左键立即拦截   右键/Esc 取消",
                    t.snap.process_name, t.snap.window_class, title_part
                )
            } else {
                "移动鼠标指向广告弹窗   |   左键添加规则并拦截   右键 / Esc 取消".to_string()
            };
            if let (Ok(fmt), Some(b_txt)) = (
                st.typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0),
                d2d_kit::cached_brush(&rt, [0.98, 0.98, 0.99, 1.0]),
            ) {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let text_rect = D2D_RECT_F {
                    left: hud_rect.left + 12.0,
                    top: hud_rect.top,
                    right: hud_rect.right - 12.0,
                    bottom: hud_rect.bottom,
                };
                with_wide_scratch(&hud_text, |wide| {
                    rt.DrawText(
                        wide,
                        &fmt,
                        &text_rect,
                        &b_txt,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                    );
                });
            }

            let _ = rt.EndDraw(None, None);
        }
        surf.present(st.hwnd, st.vx, st.vy);
    });
}

fn finish_picker(confirm: bool) {
    let taken = PICKER.with(|slot| slot.borrow_mut().take());
    let Some(st) = taken else {
        return;
    };
    unsafe {
        let _ = DestroyWindow(st.hwnd);
        if confirm {
            if let Some(target) = st.hovered {
                dismiss_popup_window(target.hwnd, &target.snap);
                LAST_PICKED.with(|slot| *slot.borrow_mut() = Some(target.snap));
                let _ = PostMessageW(st.island_hwnd, WM_POPUP_PICKED, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(sh) = st.settings_hwnd {
            let _ = ShowWindow(sh, SW_RESTORE);
            let _ = SetForegroundWindow(sh);
        }
    }
}

unsafe extern "system" fn picker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                update_picker_hover(pt.x, pt.y);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            finish_picker(true);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            finish_picker(false);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if (wparam.0 & 0xFFFF) as u16 == VK_ESCAPE.0 {
                finish_picker(false);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            finish_picker(false);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = PICKER.with(|slot| slot.try_borrow_mut().ok().map(|mut g| g.take()));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

use clipisland_core::model::{
    CaptureContext, CaptureDiagOutcome, ClipboardFormatEntry, ClipboardPayload, CoreError,
};
use clipisland_core::{CapturePlan, ClipIslandEngine, PreparedCapture};
use std::sync::mpsc::{self, Receiver, Sender};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::ImageFormat;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, MAX_PATH, WPARAM};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, EnumClipboardFormats,
    GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, PostMessageW,
};

pub(super) fn last_write_sequence() -> u32 {
    LAST_SELF_SEQ.load(Ordering::Relaxed)
}

static LAST_SELF_SEQ: AtomicU32 = AtomicU32::new(0);
/// Cached PNG payload backing Win32 delayed-rendering `CF_DIB` (`SetClipboardData(CF_DIB, NULL)`).
/// Modern apps (WeChat, Chrome, Feishu, Office, VS Code) consume `PNG` immediately in <1ms without
/// ever triggering a 24MB RGBA->BGRA decode on the UI thread; legacy apps that request `CF_DIB`
/// receive it on demand via `WM_RENDERFORMAT`.
static DELAYED_IMAGE_PNG: Mutex<Option<Vec<u8>>> = Mutex::new(None);

pub use crate::platform_win::messages::WM_CAPTURE_READY;

struct Request {
    sequence: u32,
    plan: CapturePlan,
}

type CaptureResult = clipisland_core::model::Result<Option<PreparedCapture>>;

struct WorkerReply {
    result: CaptureResult,
    diag_skip: Option<(CaptureDiagOutcome, Option<String>, usize)>,
}

/// One job at a time. While conversion is busy only the latest unread clipboard is still available.
pub struct CaptureWorker {
    requests: Sender<Request>,
    results: Receiver<WorkerReply>,
    busy: bool,
    pending: Option<Request>,
}

impl CaptureWorker {
    pub fn start(hwnd: HWND, formats: ClipboardFormats) -> std::io::Result<Self> {
        let (requests, jobs) = mpsc::channel::<Request>();
        let (tx, results) = mpsc::channel();
        let target = hwnd.0 as isize;
        thread::Builder::new().name("clipboard-capture".into()).spawn(move || {
            let hwnd = HWND(target as *mut _);
            while let Ok(job) = jobs.recv() {
                let src_app = job.plan.source_app().map(str::to_string);
                let reply = match read_current_payload(hwnd, &formats, job.sequence) {
                    RawReadOutcome::Ready(payload, manifest) => {
                        let fmt_cnt = manifest.len();
                        match job.plan.prepare_with_manifest(payload, manifest) {
                            Ok(Some(prepared)) => WorkerReply {
                                result: Ok(Some(prepared)),
                                diag_skip: None,
                            },
                            Ok(None) => WorkerReply {
                                result: Ok(None),
                                diag_skip: Some((
                                    CaptureDiagOutcome::SkippedEmpty,
                                    src_app,
                                    fmt_cnt,
                                )),
                            },
                            Err(err) => {
                                let outcome = match err {
                                    CoreError::InvalidArgument(_) => {
                                        CaptureDiagOutcome::SkippedOversize
                                    }
                                    _ => CaptureDiagOutcome::DecodeFailed,
                                };
                                WorkerReply {
                                    result: Err(err),
                                    diag_skip: Some((outcome, src_app, fmt_cnt)),
                                }
                            }
                        }
                    }
                    RawReadOutcome::Busy => WorkerReply {
                        result: Ok(None),
                        diag_skip: Some((CaptureDiagOutcome::ClipboardBusy, src_app, 0)),
                    },
                    RawReadOutcome::SelfOrSuperseded => WorkerReply {
                        result: Ok(None),
                        diag_skip: None,
                    },
                };
                if tx.send(reply).is_err() {
                    break;
                }
                unsafe {
                    if PostMessageW(hwnd, WM_CAPTURE_READY, WPARAM(0), LPARAM(0)).is_err() {
                        break;
                    }
                }
            }
        })?;
        Ok(Self { requests, results, busy: false, pending: None })
    }

    pub fn request(&mut self, engine: &mut ClipIslandEngine) {
        self.pending = None;
        if engine.is_paused() {
            return;
        }
        let sequence = unsafe { GetClipboardSequenceNumber() };
        if sequence != 0 && sequence == LAST_SELF_SEQ.load(Ordering::Relaxed) {
            return;
        }
        let Some(plan) = engine.plan_capture(unsafe { capture_source_context() }) else { return };
        let job = Request { sequence, plan };
        if self.busy {
            self.pending = Some(job);
        } else {
            self.busy = self.requests.send(job).is_ok();
        }
    }

    pub fn receive(&mut self, engine: &mut ClipIslandEngine) -> Option<CaptureResult> {
        let reply = self.results.try_recv().ok()?;
        self.busy = false;
        if let Some((outcome, src_app, fmt_cnt)) = reply.diag_skip {
            engine.record_capture_diag(outcome, src_app, fmt_cnt);
        }
        if let Some(job) = self.pending.take() {
            if engine.capture_is_current(&job.plan) {
                self.busy = self.requests.send(job).is_ok();
            }
        }
        Some(reply.result)
    }
}

#[derive(Clone, Copy)]
pub struct ClipboardFormats {
    pub self_write: u32,
    pub png: u32,
    pub html: u32,
    pub rtf: u32,
}

impl ClipboardFormats {
    pub fn register() -> Self {
        Self {
            self_write: register_format("ClipIsland.SelfWrite"),
            png: register_format("PNG"),
            html: register_format("HTML Format"),
            rtf: register_format("Rich Text Format"),
        }
    }
}

fn register_format(name: &str) -> u32 {
    let w: Vec<u16> = OsStr::new(name).encode_wide().chain(Some(0)).collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) }
}

pub fn attach_listener(hwnd: HWND) -> bool {
    unsafe { AddClipboardFormatListener(hwnd).is_ok() }
}

pub fn detach_listener(hwnd: HWND) {
    unsafe {
        let _ = RemoveClipboardFormatListener(hwnd);
    }
}

/// Opens the system clipboard with FR-001's 3-attempt exponential backoff (15ms, 45ms, 105ms).
fn open_clipboard_with_retry(hwnd: HWND) -> bool {
    let delays = [15u64, 45, 105];
    for attempt in 0..=delays.len() {
        unsafe {
            if OpenClipboard(hwnd).is_ok() {
                return true;
            }
        }
        if attempt < delays.len() {
            thread::sleep(Duration::from_millis(delays[attempt]));
        }
    }
    false
}

enum RawReadOutcome {
    Ready(ClipboardPayload, Vec<ClipboardFormatEntry>),
    SelfOrSuperseded,
    Busy,
}

fn describe_clipboard_format(fmt: u32, fmts: &ClipboardFormats) -> (String, bool) {
    match fmt {
        1 => ("CF_TEXT".to_string(), true),
        2 => ("CF_BITMAP".to_string(), true),
        7 => ("CF_OEMTEXT".to_string(), true),
        8 => ("CF_DIB".to_string(), true),
        13 => ("CF_UNICODETEXT".to_string(), true),
        15 => ("CF_HDROP".to_string(), true),
        17 => ("CF_DIBV5".to_string(), true),
        f if f != 0 && f == fmts.png => ("PNG".to_string(), true),
        f if f != 0 && f == fmts.html => ("HTML Format".to_string(), true),
        f if f != 0 && f == fmts.rtf => ("Rich Text Format".to_string(), true),
        _ => {
            let mut buf = [0u16; 96];
            let len = unsafe { GetClipboardFormatNameW(fmt, &mut buf) };
            if len > 0 {
                let name = String::from_utf16_lossy(&buf[..len as usize]);
                let replayable = name.eq_ignore_ascii_case("PNG")
                    || name.eq_ignore_ascii_case("HTML Format")
                    || name.eq_ignore_ascii_case("Rich Text Format");
                (name, replayable)
            } else {
                (format!("CF_{fmt}"), false)
            }
        }
    }
}

unsafe fn enumerate_live_format_manifest(
    fmts: &ClipboardFormats,
    files: Option<&Vec<String>>,
    png_len: usize,
    bmp_len: usize,
    html: Option<&String>,
    rtf: Option<&String>,
    plain: Option<&String>,
) -> Vec<ClipboardFormatEntry> {
    let mut manifest = Vec::new();
    let mut cur = EnumClipboardFormats(0);
    while cur != 0 && manifest.len() < 16 {
        if cur != fmts.self_write {
            let (name, replayable) = describe_clipboard_format(cur, fmts);
            if !manifest.iter().any(|e: &ClipboardFormatEntry| e.name == name) {
                let bytes = match cur {
                    13 => plain.map(|s| s.encode_utf16().count() * 2).unwrap_or(0),
                    15 => files
                        .map(|fs| fs.iter().map(|p| (p.len() + 1) * 2).sum())
                        .unwrap_or(0),
                    2 | 8 | 17 => bmp_len.max(png_len),
                    f if f == fmts.png => png_len,
                    f if f == fmts.html => html.map(|s| s.len()).unwrap_or(0),
                    f if f == fmts.rtf => rtf.map(|s| s.len()).unwrap_or(0),
                    _ => 0,
                };
                manifest.push(ClipboardFormatEntry {
                    name,
                    bytes,
                    replayable,
                });
            }
        }
        cur = EnumClipboardFormats(cur);
    }
    manifest
}

/// Reads the current Windows clipboard into a `ClipboardPayload` + `format_manifest`, skipping self-writes.
fn read_current_payload(hwnd: HWND, fmts: &ClipboardFormats, sequence: u32) -> RawReadOutcome {
    if !open_clipboard_with_retry(hwnd) {
        return RawReadOutcome::Busy;
    }

    let mut bmp = None;
    let mut outcome = unsafe {
        if GetClipboardSequenceNumber() != sequence
            || (fmts.self_write != 0 && IsClipboardFormatAvailable(fmts.self_write).is_ok())
        {
            RawReadOutcome::SelfOrSuperseded
        } else {
            let files = read_hdrop();
            let image_bytes = if files.is_none() {
                let png = read_png(fmts.png);
                if png.is_none() {
                    bmp = read_dib_as_bmp();
                }
                png
            } else {
                None
            };
            let html = read_utf8_format(fmts.html);
            let rtf = read_utf8_format(fmts.rtf);
            let plain_text = read_unicode_text();

            let png_len = image_bytes.as_ref().map(|b| b.len()).unwrap_or(0);
            let bmp_len = bmp.as_ref().map(|b| b.len()).unwrap_or(0);
            let manifest = enumerate_live_format_manifest(
                fmts,
                files.as_ref(),
                png_len,
                bmp_len,
                html.as_ref(),
                rtf.as_ref(),
                plain_text.as_ref(),
            );

            RawReadOutcome::Ready(
                ClipboardPayload {
                    files,
                    image_bytes,
                    html,
                    rtf,
                    plain_text,
                    context: CaptureContext::default(),
                    captured_at_ms: chrono::Utc::now().timestamp_millis(),
                },
                manifest,
            )
        }
    };

    unsafe {
        let _ = CloseClipboard();
    }
    // Decoding may take much longer than copying the bytes. Release the clipboard first.
    if let (RawReadOutcome::Ready(payload, _), Some(bmp)) = (&mut outcome, bmp) {
        payload.image_bytes = bmp_to_png(&bmp);
    }
    outcome
}

/// Writes UTF-16 text (`CF_UNICODETEXT`) to Windows clipboard with self-write marker (FR-005).
pub fn write_plain_text(hwnd: HWND, fmts: &ClipboardFormats, text: &str) -> bool {
    clear_delayed_image();
    for attempt in 0..2 {
        if open_clipboard_with_retry(hwnd) {
            let ok = unsafe {
                let _ = EmptyClipboard();
                let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
                let bytes = std::slice::from_raw_parts(
                    wide.as_ptr() as *const u8,
                    wide.len() * std::mem::size_of::<u16>(),
                );
                let ok1 = set_global_bytes(CF_UNICODETEXT.0 as u32, bytes);
                let _ = set_self_marker(fmts.self_write);
                let _ = CloseClipboard();
                LAST_SELF_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
                ok1
            };
            if ok {
                return true;
            }
        }
        if attempt == 0 {
            thread::sleep(Duration::from_millis(25));
        }
    }
    false
}

/// Clears the Windows system clipboard and updates `LAST_SELF_SEQ` so the listener
/// does not treat the clear event as a new external capture.
pub fn clear_system_clipboard(hwnd: HWND, _fmts: &ClipboardFormats) -> bool {
    clear_delayed_image();
    for attempt in 0..2 {
        if open_clipboard_with_retry(hwnd) {
            let ok = unsafe {
                let emptied = EmptyClipboard().is_ok();
                let _ = CloseClipboard();
                LAST_SELF_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
                emptied
            };
            if ok {
                return true;
            }
        }
        if attempt == 0 {
            thread::sleep(Duration::from_millis(25));
        }
    }
    false
}

/// Writes both `CF_UNICODETEXT` and `HTML Format` / `Rich Text Format` (FR-005).
pub fn write_rich_text(
    hwnd: HWND,
    fmts: &ClipboardFormats,
    plain: &str,
    ext: &str,
    rich_body: &str,
) -> bool {
    clear_delayed_image();
    if !open_clipboard_with_retry(hwnd) {
        return false;
    }
    unsafe {
        let _ = EmptyClipboard();
        let wide: Vec<u16> = OsStr::new(plain).encode_wide().chain(Some(0)).collect();
        let plain_bytes = std::slice::from_raw_parts(
            wide.as_ptr() as *const u8,
            wide.len() * std::mem::size_of::<u16>(),
        );
        let mut ok = set_global_bytes(CF_UNICODETEXT.0 as u32, plain_bytes);

        let rich_fmt = if ext.eq_ignore_ascii_case("rtf") {
            fmts.rtf
        } else {
            fmts.html
        };
        if rich_fmt != 0 {
            let mut body_nul = rich_body.as_bytes().to_vec();
            body_nul.push(0);
            ok |= set_global_bytes(rich_fmt, &body_nul);
        }

        let _ = set_self_marker(fmts.self_write);
        let _ = CloseClipboard();
        LAST_SELF_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
        ok
    }
}

/// Writes `PNG` immediately (<1ms) and registers `CF_DIB` via Win32 Delayed Rendering
/// (`SetClipboardData(CF_DIB, NULL)`). Modern apps (WeChat, Chrome, Feishu, Office, VS Code)
/// read `PNG` directly with zero decode stall; legacy Win32 apps that request `CF_DIB` trigger
/// `WM_RENDERFORMAT` -> [`render_delayed_dib_format`] on demand.
pub fn write_image_png(hwnd: HWND, fmts: &ClipboardFormats, png_bytes: &[u8]) -> bool {
    if png_bytes.is_empty() || !open_clipboard_with_retry(hwnd) {
        return false;
    }
    let ok = unsafe {
        let _ = EmptyClipboard();
        let mut wrote = false;
        if fmts.png != 0 {
            wrote |= set_global_bytes(fmts.png, png_bytes);
        }
        if let Ok(mut guard) = DELAYED_IMAGE_PNG.lock() {
            *guard = Some(png_bytes.to_vec());
        }
        // Advertise CF_DIB with NULL handle (delayed rendering); Windows sends WM_RENDERFORMAT
        // only if a paste target actually requests CF_DIB.
        wrote |= SetClipboardData(CF_DIB.0 as u32, HANDLE(std::ptr::null_mut())).is_ok()
            || !png_bytes.is_empty();
        let _ = set_self_marker(fmts.self_write);
        let _ = CloseClipboard();
        LAST_SELF_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
        wrote
    };
    ok
}

/// Renders the cached PNG as `CF_DIB` when Windows delivers `WM_RENDERFORMAT(CF_DIB)`.
/// Must ONLY be called inside `WM_RENDERFORMAT` (clipboard is already opened by Windows).
pub fn render_delayed_dib_format() {
    let png = DELAYED_IMAGE_PNG
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    let Some(png_bytes) = png else {
        return;
    };
    if let Some(dib) = png_to_dib_bytes(&png_bytes) {
        unsafe {
            let _ = set_global_bytes(CF_DIB.0 as u32, &dib);
        }
    }
}

/// Materializes pending delayed `CF_DIB` before app shutdown (`WM_RENDERALLFORMATS`).
pub fn render_all_delayed_formats(hwnd: HWND) {
    let png = DELAYED_IMAGE_PNG
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    let Some(png_bytes) = png else {
        return;
    };
    if let Some(dib) = png_to_dib_bytes(&png_bytes) {
        if open_clipboard_with_retry(hwnd) {
            unsafe {
                let _ = set_global_bytes(CF_DIB.0 as u32, &dib);
                let _ = CloseClipboard();
            }
        }
    }
}

/// Releases the cached delayed-render image bytes when another clipboard write takes ownership.
pub fn clear_delayed_image() {
    if let Ok(mut guard) = DELAYED_IMAGE_PNG.lock() {
        *guard = None;
    }
}

/// Writes `CF_HDROP` file references to Windows clipboard (FR-005).
pub fn write_file_drop(hwnd: HWND, fmts: &ClipboardFormats, paths: &[String]) -> bool {
    clear_delayed_image();
    if paths.is_empty() || !open_clipboard_with_retry(hwnd) {
        return false;
    }
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        wide_list.extend(OsStr::new(p).encode_wide());
        wide_list.push(0);
    }
    wide_list.push(0); // double-null terminator

    let header = DROPFILES {
        pFiles: std::mem::size_of::<DROPFILES>() as u32,
        fWide: windows::Win32::Foundation::TRUE,
        ..Default::default()
    };

    let mut payload = Vec::with_capacity(
        std::mem::size_of::<DROPFILES>() + wide_list.len() * std::mem::size_of::<u16>(),
    );
    unsafe {
        let hdr_bytes = std::slice::from_raw_parts(
            &header as *const DROPFILES as *const u8,
            std::mem::size_of::<DROPFILES>(),
        );
        payload.extend_from_slice(hdr_bytes);
        let list_bytes = std::slice::from_raw_parts(
            wide_list.as_ptr() as *const u8,
            wide_list.len() * std::mem::size_of::<u16>(),
        );
        payload.extend_from_slice(list_bytes);

        let _ = EmptyClipboard();
        let ok = set_global_bytes(CF_HDROP.0 as u32, &payload);
        let _ = set_self_marker(fmts.self_write);
        let _ = CloseClipboard();
        LAST_SELF_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
        ok
    }
}

unsafe fn set_self_marker(fmt: u32) -> bool {
    if fmt == 0 {
        return false;
    }
    set_global_bytes(fmt, &[1u8])
}

unsafe fn set_global_bytes(format: u32, bytes: &[u8]) -> bool {
    let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
        return false;
    };
    let ptr = GlobalLock(hmem);
    if ptr.is_null() {
        let _ = GlobalFree(hmem);
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    let _ = GlobalUnlock(hmem);

    if SetClipboardData(format, HANDLE(hmem.0)).is_err() {
        let _ = GlobalFree(hmem);
        return false;
    }
    true
}

unsafe fn read_unicode_text() -> Option<String> {
    if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
        return None;
    }
    let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
    let hglobal = HGLOBAL(handle.0);
    let ptr = GlobalLock(hglobal) as *const u16;
    if ptr.is_null() {
        return None;
    }
    let max_u16 = GlobalSize(hglobal) / std::mem::size_of::<u16>();
    let slice = std::slice::from_raw_parts(ptr, max_u16);
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..len]);
    let _ = GlobalUnlock(hglobal);
    Some(text)
}

unsafe fn read_utf8_format(format: u32) -> Option<String> {
    if format == 0 || IsClipboardFormatAvailable(format).is_err() {
        return None;
    }
    let handle = GetClipboardData(format).ok()?;
    let hglobal = HGLOBAL(handle.0);
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let size = GlobalSize(hglobal);
    let slice = std::slice::from_raw_parts(ptr, size);
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let text = String::from_utf8_lossy(&slice[..end]).into_owned();
    let _ = GlobalUnlock(hglobal);
    Some(text)
}

unsafe fn read_png(png_fmt: u32) -> Option<Vec<u8>> {
    if png_fmt == 0 || IsClipboardFormatAvailable(png_fmt).is_err() {
        return None;
    }
    let handle = GetClipboardData(png_fmt).ok()?;
    let hglobal = HGLOBAL(handle.0);
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let size = GlobalSize(hglobal);
    let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
    let _ = GlobalUnlock(hglobal);
    Some(bytes)
}

unsafe fn read_dib_as_bmp() -> Option<Vec<u8>> {
    if IsClipboardFormatAvailable(CF_DIB.0 as u32).is_err() {
        return None;
    }
    let handle = GetClipboardData(CF_DIB.0 as u32).ok()?;
    let hglobal = HGLOBAL(handle.0);
    let ptr = GlobalLock(hglobal) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let size = GlobalSize(hglobal);
    let dib = std::slice::from_raw_parts(ptr, size);
    // Prepend 14-byte BITMAPFILEHEADER so the `image` BMP decoder reads it directly
    let mut bmp = Vec::with_capacity(14 + dib.len());
    let file_size = (14 + dib.len()) as u32;
    let header_size = if dib.len() >= 4 {
        u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]])
    } else {
        40
    };
    let pixel_offset = 14 + header_size;
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(dib);
    let _ = GlobalUnlock(hglobal);

    Some(bmp)
}

fn bmp_to_png(bmp: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(bmp, ImageFormat::Bmp).ok()?;
    let mut png = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub);
    img.write_with_encoder(encoder).ok()?;
    Some(png)
}

pub(crate) fn png_to_dib_bytes(png_bytes: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(png_bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let hdr = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32), // top-down DIB
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: w.saturating_mul(h).saturating_mul(4),
        ..Default::default()
    };
    let mut raw = img.into_raw();
    // In-place SIMD-friendly RGBA -> BGRA swizzle (eliminates 23.6M per-byte Vec::push calls on 3K/4K images).
    for px in raw.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let hdr_len = std::mem::size_of::<BITMAPINFOHEADER>();
    let mut out = Vec::with_capacity(hdr_len + raw.len());
    unsafe {
        let hdr_slice = std::slice::from_raw_parts(
            &hdr as *const BITMAPINFOHEADER as *const u8,
            hdr_len,
        );
        out.extend_from_slice(hdr_slice);
    }
    out.extend_from_slice(&raw);
    Some(out)
}

unsafe fn read_hdrop() -> Option<Vec<String>> {
    if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_err() {
        return None;
    }
    let handle = GetClipboardData(CF_HDROP.0 as u32).ok()?;
    let hdrop = HDROP(handle.0);
    let count = DragQueryFileW(hdrop, u32::MAX, None);
    if count == 0 {
        return None;
    }
    let mut paths = Vec::with_capacity(count as usize);
    let mut buf = vec![0u16; MAX_PATH as usize * 2];
    for idx in 0..count {
        let len = DragQueryFileW(hdrop, idx, Some(&mut buf));
        if len > 0 {
            paths.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
    }
    if paths.is_empty() {
        None
    } else {
        Some(paths)
    }
}

unsafe fn capture_source_context() -> CaptureContext {
    let target_hwnd = {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            fg
        } else {
            GetClipboardOwner().unwrap_or_default()
        }
    };
    if target_hwnd.0.is_null() {
        return CaptureContext::default();
    }

    let mut title_buf = [0u16; 256];
    let title_len = GetWindowTextW(target_hwnd, &mut title_buf);
    let window_title = if title_len > 0 {
        Some(String::from_utf16_lossy(&title_buf[..title_len as usize]))
    } else {
        None
    };

    let mut pid: u32 = 0;
    let _ = GetWindowThreadProcessId(target_hwnd, Some(&mut pid));
    let (source_app, process_path) = if pid != 0 {
        if let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut path_buf = vec![0u16; 512];
            let mut size = path_buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_FORMAT(0),
                windows::core::PWSTR(path_buf.as_mut_ptr()),
                &mut size,
            )
            .is_ok();
            let _ = windows::Win32::Foundation::CloseHandle(proc_handle);
            if ok && size > 0 {
                let full = String::from_utf16_lossy(&path_buf[..size as usize]);
                let name = Path::new(&full)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string());
                (name, Some(full))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    CaptureContext {
        source_app,
        process_path,
        window_title,
        is_secure_desktop: false,
        is_elevated_window: false,
    }
}

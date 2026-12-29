//! Shared asynchronous Windows Shell icon & image-thumbnail loader.
//!
//! Runs `SHGetFileInfoW` / image decoding strictly off the UI thread so desktop zones
//! (including OneDrive placeholder files) and the Top File Drop Shelf render with zero
//! UI blocking, sharing one bounded premultiplied-BGRA cache across all windows.

use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PostMessageW, ICONINFO};

pub use crate::platform_win::messages::WM_SHELL_ICON_READY;

const MAX_CACHED_ICONS: usize = 512;
const MAX_THUMB_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct IconRgba {
    pub width: u32,
    pub height: u32,
    pub bgra_premul: Arc<Vec<u8>>,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct CacheKey {
    path: PathBuf,
    prefer_thumb: bool,
}

struct ShellIconService {
    cache: Arc<Mutex<HashMap<CacheKey, Option<IconRgba>>>>,
    in_flight: Arc<Mutex<HashSet<CacheKey>>>,
    tx: Sender<(CacheKey, usize)>,
}

static SERVICE: OnceLock<ShellIconService> = OnceLock::new();

fn service() -> &'static ShellIconService {
    SERVICE.get_or_init(|| {
        let cache: Arc<Mutex<HashMap<CacheKey, Option<IconRgba>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let in_flight: Arc<Mutex<HashSet<CacheKey>>> = Arc::new(Mutex::new(HashSet::new()));
        let (tx, rx) = mpsc::channel::<(CacheKey, usize)>();

        let cache_bg = cache.clone();
        let flight_bg = in_flight.clone();
        let _ = thread::Builder::new()
            .name("clipisland-shell-icons".into())
            .spawn(move || unsafe {
                // SHGetFileInfoW requires COM initialized on the worker thread.
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                while let Ok((key, notify_raw)) = rx.recv() {
                    let decoded = if key.prefer_thumb {
                        decode_image_thumb_bgra(&key.path)
                            .or_else(|| extract_shell_icon_bgra(&key.path))
                    } else {
                        extract_shell_icon_bgra(&key.path)
                    };
                    if let Ok(mut map) = cache_bg.lock() {
                        if map.len() >= MAX_CACHED_ICONS {
                            map.clear();
                        }
                        map.insert(key.clone(), decoded);
                    }
                    if let Ok(mut set) = flight_bg.lock() {
                        set.remove(&key);
                    }
                    if notify_raw != 0 {
                        let _ = PostMessageW(
                            HWND(notify_raw as *mut c_void),
                            WM_SHELL_ICON_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                CoUninitialize();
            });

        ShellIconService {
            cache,
            in_flight,
            tx,
        }
    })
}

/// Non-blocking cache lookup: returns the decoded premultiplied-BGRA icon if ready,
/// or queues an async background extraction that posts `WM_SHELL_ICON_READY` to `notify_hwnd`.
pub fn get_or_request(path: &Path, notify_hwnd: HWND, prefer_thumb: bool) -> Option<IconRgba> {
    let svc = service();
    let key = CacheKey {
        path: path.to_path_buf(),
        prefer_thumb,
    };
    if let Ok(map) = svc.cache.lock() {
        if let Some(entry) = map.get(&key) {
            return entry.clone();
        }
    }
    let should_send = svc
        .in_flight
        .lock()
        .map(|mut set| set.insert(key.clone()))
        .unwrap_or(false);
    if should_send {
        let _ = svc.tx.send((key, notify_hwnd.0 as usize));
    }
    None
}

/// Uploads a premultiplied-BGRA [`IconRgba`] into a Direct2D `ID2D1Bitmap`.
pub unsafe fn create_d2d_bitmap(rt: &ID2D1RenderTarget, icon: &IconRgba) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    rt.CreateBitmap(
        D2D_SIZE_U {
            width: icon.width,
            height: icon.height,
        },
        Some(icon.bgra_premul.as_ptr() as *const c_void),
        icon.width * 4,
        &props,
    )
    .ok()
}

fn decode_image_thumb_bgra(path: &Path) -> Option<IconRgba> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_THUMB_FILE_BYTES {
        return None;
    }
    let img = image::open(path).ok()?;
    let thumb = img.thumbnail(48, 48).to_rgba8();
    let (w, h) = thumb.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for px in thumb.pixels() {
        let a = px[3] as u32;
        let r = ((px[0] as u32 * a + 127) / 255) as u8;
        let g = ((px[1] as u32 * a + 127) / 255) as u8;
        let b = ((px[2] as u32 * a + 127) / 255) as u8;
        bgra.extend_from_slice(&[b, g, r, px[3]]);
    }
    Some(IconRgba {
        width: w,
        height: h,
        bgra_premul: Arc::new(bgra),
    })
}

/// Extracts a 32-bit premultiplied BGRA bitmap from Windows Shell for any file, shortcut, or folder.
pub fn extract_shell_icon_bgra(path: &Path) -> Option<IconRgba> {
    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || sfi.hIcon.is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let got_info = GetIconInfo(sfi.hIcon, &mut info).is_ok();
        let result = if got_info && !info.hbmColor.is_invalid() {
            let mut bm = BITMAP::default();
            let got_obj = GetObjectW(
                HGDIOBJ(info.hbmColor.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut c_void),
            );
            if got_obj > 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                let w = bm.bmWidth as u32;
                let h = bm.bmHeight as u32;
                let hdc = CreateCompatibleDC(None);
                let mut bgra = vec![0u8; (w * h * 4) as usize];
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let rows = GetDIBits(
                    hdc,
                    info.hbmColor,
                    0,
                    h,
                    Some(bgra.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if rows > 0 {
                    let all_zero_alpha = bgra.chunks_exact(4).all(|px| px[3] == 0);
                    if all_zero_alpha && !info.hbmMask.is_invalid() {
                        let mut mask_bgra = vec![0u8; (w * h * 4) as usize];
                        let mask_rows = GetDIBits(
                            hdc,
                            info.hbmMask,
                            0,
                            h,
                            Some(mask_bgra.as_mut_ptr() as *mut c_void),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        if mask_rows > 0 {
                            for (dst, m) in bgra.chunks_exact_mut(4).zip(mask_bgra.chunks_exact(4))
                            {
                                dst[3] = if m[0] == 0 { 255 } else { 0 };
                            }
                        } else {
                            for dst in bgra.chunks_exact_mut(4) {
                                dst[3] = 255;
                            }
                        }
                    }
                    for px in bgra.chunks_exact_mut(4) {
                        let a = px[3] as u32;
                        px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                        px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                        px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                    }
                    let _ = DeleteDC(hdc);
                    Some(IconRgba {
                        width: w,
                        height: h,
                        bgra_premul: Arc::new(bgra),
                    })
                } else {
                    let _ = DeleteDC(hdc);
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        }
        let _ = DestroyIcon(sfi.hIcon);
        result
    }
}

static APP_PATH_CACHE: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();

/// Resolves a real `.exe` path for a clipboard source application so `get_or_request`
/// can load its native Windows icon asynchronously.
///
/// Priority:
/// 1. Stored `process_path` recorded at capture time (if it exists on disk)
/// 2. Cached lookup in Windows `App Paths` registry (`HKCU` then `HKLM`)
/// 3. `%SystemRoot%\<exe>` and `%SystemRoot%\System32\<exe>`
pub fn resolve_app_exe_path(
    source_app: Option<&str>,
    stored_process_path: Option<&str>,
) -> Option<PathBuf> {
    if let Some(raw) = stored_process_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = source_app.map(str::trim).filter(|s| !s.is_empty())?;
    let key = exe.to_ascii_lowercase();
    let cache = APP_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(found) = map.get(&key) {
            return found.clone();
        }
    }

    let resolved = lookup_app_paths_registry(exe).or_else(|| lookup_system_root_exe(exe));
    if let Ok(mut map) = cache.lock() {
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(key, resolved.clone());
    }
    resolved
}

fn lookup_app_paths_registry(exe: &str) -> Option<PathBuf> {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    let subkey = format!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{}",
        exe
    );
    let wide_subkey: Vec<u16> = OsStr::new(&subkey)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(wide_subkey.as_ptr()), 0, KEY_READ, &mut hkey).is_ok() {
                let mut val_type = REG_VALUE_TYPE(0);
                let mut buf = [0u16; 520];
                let mut byte_len = (buf.len() * 2) as u32;
                let ok = RegQueryValueExW(
                    hkey,
                    PCWSTR::null(),
                    None,
                    Some(&mut val_type),
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut byte_len),
                )
                .is_ok();
                let _ = RegCloseKey(hkey);
                if ok && (val_type == REG_SZ || val_type == REG_EXPAND_SZ) {
                    let u16_len = (byte_len as usize / 2).min(buf.len());
                    let s = String::from_utf16_lossy(&buf[..u16_len]);
                    let cleaned = s.trim_end_matches('\0').trim().trim_matches('"');
                    if !cleaned.is_empty() {
                        let p = PathBuf::from(cleaned);
                        if p.is_file() {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

fn lookup_system_root_exe(exe: &str) -> Option<PathBuf> {
    let sys_root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)?;
    for candidate in [sys_root.join(exe), sys_root.join("System32").join(exe)] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

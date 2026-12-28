use clipisland_core::updater::{
    extract_exe_from_zip, is_newer_version, parse_github_release, validate_pe_binary, ReleaseInfo,
    CURRENT_VERSION, LATEST_RELEASE_API,
};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_UPDATE_EVENT: u32 = WM_APP + 24;

pub enum UpdateEvent {
    CheckedUpToDate {
        checked_at: String,
        silent: bool,
    },
    CheckedAvailable {
        info: ReleaseInfo,
    },
    Progress {
        version: String,
        downloaded: u64,
        total: u64,
    },
    DownloadedReady {
        version: String,
        staged_exe: PathBuf,
    },
    Failed {
        message: String,
        silent: bool,
    },
}

enum UpdateCmd {
    Check {
        silent: bool,
    },
    Download {
        info: ReleaseInfo,
        staging_dir: PathBuf,
    },
}

/// Pure native Windows background updater using OS-built-in `winhttp.dll`.
/// Zero external libraries, respects Windows system proxy automatically.
pub struct UpdateWorker {
    tx: Sender<UpdateCmd>,
    rx: Receiver<UpdateEvent>,
}

impl UpdateWorker {
    pub fn start(hwnd: HWND) -> std::io::Result<Self> {
        let (tx, cmds) = mpsc::channel::<UpdateCmd>();
        let (ev_tx, rx) = mpsc::channel::<UpdateEvent>();
        let target = hwnd.0 as isize;

        thread::Builder::new()
            .name("clipisland-updater".into())
            .spawn(move || {
                let hwnd = HWND(target as *mut _);
                let notify = |ev: UpdateEvent| -> bool {
                    if ev_tx.send(ev).is_err() {
                        return false;
                    }
                    unsafe { PostMessageW(hwnd, WM_UPDATE_EVENT, WPARAM(0), LPARAM(0)).is_ok() }
                };

                while let Ok(cmd) = cmds.recv() {
                    match cmd {
                        UpdateCmd::Check { silent } => {
                            let mut noop = |_: u64, _: u64| {};
                            match http_get_bytes(LATEST_RELEASE_API, &mut noop) {
                                Ok(bytes) => {
                                    let body = String::from_utf8_lossy(&bytes);
                                    match parse_github_release(&body) {
                                        Ok(info) => {
                                            if is_newer_version(CURRENT_VERSION, &info.version) {
                                                if !notify(UpdateEvent::CheckedAvailable { info }) {
                                                    break;
                                                }
                                            } else {
                                                let checked_at =
                                                    chrono::Local::now().format("%H:%M:%S").to_string();
                                                if !notify(UpdateEvent::CheckedUpToDate {
                                                    checked_at,
                                                    silent,
                                                }) {
                                                    break;
                                                }
                                            }
                                        }
                                        Err(msg) => {
                                            if !notify(UpdateEvent::Failed { message: msg, silent })
                                            {
                                                break;
                                            }
                                        }
                                    }
                                }
                                Err(msg) => {
                                    if !notify(UpdateEvent::Failed { message: msg, silent }) {
                                        break;
                                    }
                                }
                            }
                        }
                        UpdateCmd::Download { info, staging_dir } => {
                            let version = info.version.clone();
                            let expected_total = info.asset_size;
                            let mut last_reported = 0u64;
                            let mut progress_cb = |downloaded: u64, total: u64| {
                                let eff_total = if total > 0 { total } else { expected_total };
                                if downloaded == 0
                                    || downloaded.saturating_sub(last_reported) >= 64 * 1024
                                    || (eff_total > 0 && downloaded >= eff_total)
                                {
                                    last_reported = downloaded;
                                    let _ = notify(UpdateEvent::Progress {
                                        version: version.clone(),
                                        downloaded,
                                        total: eff_total,
                                    });
                                }
                            };

                            match http_get_bytes(&info.download_url, &mut progress_cb) {
                                Ok(raw) => {
                                    let exe_bytes = if info.is_zip {
                                        extract_exe_from_zip(&raw)
                                    } else {
                                        validate_pe_binary(&raw).map(|_| raw)
                                    };
                                    match exe_bytes {
                                        Ok(pe) => {
                                            let _ = fs::create_dir_all(&staging_dir);
                                            let staged = staging_dir.join(format!(
                                                "clipisland-{}.exe.new",
                                                info.version
                                            ));
                                            match fs::write(&staged, &pe) {
                                                Ok(()) => {
                                                    if !notify(UpdateEvent::DownloadedReady {
                                                        version: info.version,
                                                        staged_exe: staged,
                                                    }) {
                                                        break;
                                                    }
                                                }
                                                Err(e) => {
                                                    if !notify(UpdateEvent::Failed {
                                                        message: format!("写入更新文件失败: {e}"),
                                                        silent: false,
                                                    }) {
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                        Err(msg) => {
                                            if !notify(UpdateEvent::Failed {
                                                message: msg,
                                                silent: false,
                                            }) {
                                                break;
                                            }
                                        }
                                    }
                                }
                                Err(msg) => {
                                    if !notify(UpdateEvent::Failed {
                                        message: msg,
                                        silent: false,
                                    }) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            })?;

        Ok(Self { tx, rx })
    }

    pub fn request_check(&self, silent: bool) {
        let _ = self.tx.send(UpdateCmd::Check { silent });
    }

    pub fn request_download(&self, info: ReleaseInfo, staging_dir: PathBuf) {
        let _ = self.tx.send(UpdateCmd::Download { info, staging_dir });
    }

    pub fn drain_events(&self) -> Vec<UpdateEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

/// Runs right at startup:
/// 1. If launched after a hot-swap (`--after-update-pid <pid>`), waits cleanly for the previous
///    process to release hotkeys, tray icon, and SQLite locks.
/// 2. Silently removes any leftover `clipisland.exe.old` binary from the previous update.
pub fn handle_post_update_startup() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--after-update-pid") {
        if let Some(pid_str) = args.get(pos + 1) {
            if let Ok(pid) = pid_str.parse::<u32>() {
                unsafe {
                    if let Ok(proc_h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                        let _ = WaitForSingleObject(proc_h, 4000);
                        let _ = CloseHandle(proc_h);
                    }
                }
            }
        }
    }

    if let Ok(current) = std::env::current_exe() {
        let old_path = old_backup_path(&current);
        if old_path.exists() {
            for _ in 0..4 {
                if fs::remove_file(&old_path).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(80));
            }
        }
    }
}

/// Atomically hot-swaps the running `clipisland.exe` using Windows PE rename semantics
/// (`clipisland.exe` -> `clipisland.exe.old`, then places new binary at `clipisland.exe`)
/// and launches the updated executable with original CLI flags (`--portable`, etc.).
pub fn apply_staged_update(staged_exe: &Path) -> Result<(), String> {
    if !staged_exe.exists() {
        return Err("暂存的更新文件已丢失，请重新下载".to_string());
    }
    let current = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径: {e}"))?;
    let backup = old_backup_path(&current);

    let current_w = to_wide_null(current.as_os_str());
    let backup_w = to_wide_null(backup.as_os_str());

    // Step 1: Rename running executable out of the way (allowed by Windows even while running!)
    unsafe {
        MoveFileExW(
            PCWSTR(current_w.as_ptr()),
            PCWSTR(backup_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING,
        )
        .map_err(|_| "当前程序目录无写入权限，请点击「打开 Release 页面」手动更新".to_string())?;
    }

    // Step 2: Install new binary at original path; roll back atomically on any failure.
    if let Err(copy_err) = fs::copy(staged_exe, &current) {
        unsafe {
            let _ = MoveFileExW(
                PCWSTR(backup_w.as_ptr()),
                PCWSTR(current_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING,
            );
        }
        return Err(format!("替换新版本失败（已自动回滚）: {copy_err}"));
    }
    let _ = fs::remove_file(staged_exe);

    // Step 3: Preserve user CLI args (e.g. `--portable`) and pass current PID for smooth handoff
    let mut forward_args: Vec<String> = Vec::new();
    let mut skip_next = false;
    for arg in std::env::args().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--after-update-pid" {
            skip_next = true;
            continue;
        }
        forward_args.push(arg);
    }
    forward_args.push("--after-update-pid".to_string());
    forward_args.push(std::process::id().to_string());

    let mut cmd = Command::new(&current);
    cmd.args(&forward_args);
    if let Some(parent) = current.parent() {
        cmd.current_dir(parent);
    }
    if let Err(spawn_err) = cmd.spawn() {
        // Roll back if spawning new binary somehow failed
        unsafe {
            let _ = MoveFileExW(
                PCWSTR(backup_w.as_ptr()),
                PCWSTR(current_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING,
            );
        }
        return Err(format!("启动新版本失败（已自动回滚）: {spawn_err}"));
    }

    Ok(())
}

fn old_backup_path(current: &Path) -> PathBuf {
    let mut os = current.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

struct WinHttpGuard(*mut core::ffi::c_void);
impl Drop for WinHttpGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn http_get_bytes(url: &str, on_progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>, String> {
    let url_w: Vec<u16> = OsStr::new(url).encode_wide().collect();
    let mut host_buf = [0u16; 256];
    let mut path_buf = [0u16; 2048];
    let mut comps = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: windows::core::PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        ..Default::default()
    };

    unsafe {
        WinHttpCrackUrl(&url_w, 0, &mut comps)
            .map_err(|_| "更新地址格式无效".to_string())?;

        let host_len = comps.dwHostNameLength as usize;
        let path_len = comps.dwUrlPathLength as usize;
        let mut host_w = host_buf[..host_len].to_vec();
        host_w.push(0);
        let mut path_w = if path_len > 0 {
            path_buf[..path_len].to_vec()
        } else {
            vec![b'/' as u16]
        };
        path_w.push(0);

        let ua = format!("ClipIsland/{CURRENT_VERSION}");
        let ua_w = to_wide_null(OsStr::new(&ua));

        let mut h_session = WinHttpOpen(
            PCWSTR(ua_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            h_session = WinHttpOpen(
                PCWSTR(ua_w.as_ptr()),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
        }
        if h_session.is_null() {
            return Err("无法初始化 Windows 网络服务 (WinHTTP)".to_string());
        }
        let _sess = WinHttpGuard(h_session);
        let _ = WinHttpSetTimeouts(h_session, 10_000, 10_000, 15_000, 30_000);

        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), comps.nPort, 0);
        if h_connect.is_null() {
            return Err("无法连接到 GitHub 更新服务器".to_string());
        }
        let _conn = WinHttpGuard(h_connect);

        let verb_w = to_wide_null(OsStr::new("GET"));
        let flags = if comps.nScheme
            == windows::Win32::Networking::WinHttp::WINHTTP_INTERNET_SCHEME(2)
        {
            WINHTTP_FLAG_SECURE
        } else {
            windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_req = WinHttpOpenRequest(
            h_connect,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h_req.is_null() {
            return Err("创建更新请求失败".to_string());
        }
        let _req = WinHttpGuard(h_req);

        let headers_w = to_wide_null(OsStr::new("Accept: application/vnd.github+json\r\n"));
        WinHttpSendRequest(
            h_req,
            Some(&headers_w[..headers_w.len() - 1]),
            None,
            0,
            0,
            0,
        )
        .map_err(|_| "网络请求失败，请检查网络连接或系统代理".to_string())?;

        WinHttpReceiveResponse(h_req, std::ptr::null_mut())
            .map_err(|_| "等待更新服务器响应超时".to_string())?;

        let mut status_code: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|_| "无法读取服务器响应状态".to_string())?;

        if status_code == 403 {
            return Err("GitHub API 请求频率受限 (HTTP 403)，请稍后再试".to_string());
        }
        if status_code == 404 {
            return Err("未找到已发布的版本 (HTTP 404)".to_string());
        }
        if status_code != 200 {
            return Err(format!("更新服务器返回异常状态 (HTTP {status_code})"));
        }

        // Optional Content-Length for smooth download progress bar
        let mut content_len: u64 = 0;
        let mut cl_buf = [0u16; 32];
        let mut cl_bytes = (cl_buf.len() * 2) as u32;
        if WinHttpQueryHeaders(
            h_req,
            WINHTTP_QUERY_CONTENT_LENGTH,
            PCWSTR::null(),
            Some(cl_buf.as_mut_ptr() as *mut _),
            &mut cl_bytes,
            std::ptr::null_mut(),
        )
        .is_ok()
        {
            let chars = (cl_bytes as usize) / 2;
            let s = String::from_utf16_lossy(&cl_buf[..chars]);
            content_len = s.trim().parse::<u64>().unwrap_or(0);
        }

        let mut body = Vec::with_capacity((content_len as usize).min(16 * 1024 * 1024));
        let mut chunk = vec![0u8; 32 * 1024];
        on_progress(0, content_len);

        loop {
            let mut avail: u32 = 0;
            WinHttpQueryDataAvailable(h_req, &mut avail)
                .map_err(|_| "下载更新数据中断".to_string())?;
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(chunk.len()) as u32;
            let mut read: u32 = 0;
            WinHttpReadData(h_req, chunk.as_mut_ptr() as *mut _, to_read, &mut read)
                .map_err(|_| "读取更新数据失败".to_string())?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > 64 * 1024 * 1024 {
                return Err("下载内容体积异常，已中止".to_string());
            }
            on_progress(body.len() as u64, content_len);
        }

        Ok(body)
    }
}

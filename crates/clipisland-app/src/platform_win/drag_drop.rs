use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{implement, Error, PCWSTR, Result};
use windows::Win32::Foundation::{
    BOOL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
    E_NOTIMPL, HGLOBAL, HWND, POINT, S_OK,
};
use windows::Win32::System::Com::{
    IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, DATADIR_GET,
    DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GHND, GLOBAL_ALLOC_FLAGS,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_DIB, CF_HDROP, CF_TEXT, CF_UNICODETEXT, DROPEFFECT,
    DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    DragQueryFileW, SHCreateStdEnumFmtEtc, SHFileOperationW, ShellExecuteW, DROPFILES, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_SILENT, FO_DELETE, HDROP, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Payload prepared for a native Win32 OLE Drag-Out operation across diverse target apps
/// (WeChat, Feishu, Explorer, Chrome/Edge, VS Code, Office, Photoshop, Figma, Notepad).
pub enum DragPayload {
    Files(Vec<PathBuf>),
    Text(String),
    Link(String),
    Image { path: PathBuf, png_bytes: Vec<u8> },
}

fn registered_format(name: &str) -> u16 {
    let wide: Vec<u16> = OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) as u16 }
}

fn png_clip_format() -> u16 {
    use std::sync::OnceLock;
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| registered_format("PNG"))
}

fn url_wide_clip_format() -> u16 {
    use std::sync::OnceLock;
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| registered_format("UniformResourceLocatorW"))
}

fn url_ansi_clip_format() -> u16 {
    use std::sync::OnceLock;
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| registered_format("UniformResourceLocator"))
}

fn make_format_etc(cf: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

unsafe fn alloc_hglobal_bytes(bytes: &[u8]) -> Result<HGLOBAL> {
    let hmem = GlobalAlloc(GLOBAL_ALLOC_FLAGS(GHND.0), bytes.len())?;
    let ptr = GlobalLock(hmem) as *mut u8;
    if ptr.is_null() {
        return Err(Error::from_win32());
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    let _ = GlobalUnlock(hmem);
    Ok(hmem)
}

unsafe fn alloc_hglobal_wide_nul(text: &str) -> Result<HGLOBAL> {
    let wide: Vec<u16> = OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let byte_slice = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
    alloc_hglobal_bytes(byte_slice)
}

unsafe fn alloc_hglobal_ansi_nul(text: &str) -> Result<HGLOBAL> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    alloc_hglobal_bytes(&bytes)
}

unsafe fn alloc_hglobal_hdrop(paths: &[PathBuf]) -> Result<HGLOBAL> {
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
        wide.extend(p.as_os_str().encode_wide());
        wide.push(0);
    }
    wide.push(0);
    let header_sz = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_sz + wide.len() * 2;
    let hmem = GlobalAlloc(GLOBAL_ALLOC_FLAGS(GHND.0), total_bytes)?;
    let ptr = GlobalLock(hmem) as *mut u8;
    if ptr.is_null() {
        return Err(Error::from_win32());
    }
    let df = DROPFILES {
        pFiles: header_sz as u32,
        pt: POINT::default(),
        fNC: BOOL(0),
        fWide: BOOL(1),
    };
    std::ptr::write(ptr as *mut DROPFILES, df);
    std::ptr::copy_nonoverlapping(
        wide.as_ptr() as *const u8,
        ptr.add(header_sz),
        wide.len() * 2,
    );
    let _ = GlobalUnlock(hmem);
    Ok(hmem)
}

/// High-level events emitted by a registered native Win32 OLE [`FileDropTarget`].
#[derive(Debug, Clone)]
pub enum DropEvent {
    DragEnter,
    DragLeave,
    Drop(Vec<PathBuf>),
}

#[implement(IDropTarget)]
struct FileDropTarget {
    on_event: Box<dyn Fn(DropEvent)>,
}

fn hdrop_format_etc() -> FORMATETC {
    make_format_etc(CF_HDROP.0)
}

fn has_hdrop_files(data_obj: &Option<IDataObject>) -> bool {
    let Some(obj) = data_obj.as_ref() else {
        return false;
    };
    let fmt = hdrop_format_etc();
    unsafe { obj.QueryGetData(&fmt).is_ok() }
}

fn extract_hdrop_paths(data_obj: &Option<IDataObject>) -> Vec<PathBuf> {
    let Some(obj) = data_obj.as_ref() else {
        return Vec::new();
    };
    let fmt = hdrop_format_etc();
    let Ok(mut medium) = (unsafe { obj.GetData(&fmt) }) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    unsafe {
        if (medium.tymed & (TYMED_HGLOBAL.0 as u32)) != 0 {
            let hglobal = medium.u.hGlobal;
            if !hglobal.0.is_null() {
                let hdrop = HDROP(hglobal.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for idx in 0..count {
                    let len = DragQueryFileW(hdrop, idx, None) as usize;
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len + 1];
                    let written = DragQueryFileW(hdrop, idx, Some(&mut buf)) as usize;
                    if written > 0 {
                        let s = String::from_utf16_lossy(&buf[..written]);
                        if !s.is_empty() {
                            paths.push(PathBuf::from(s));
                        }
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
    }
    paths
}

impl IDropTarget_Impl for FileDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &windows::Win32::Foundation::POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let supported = has_hdrop_files(&pdataobj.cloned());
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if supported {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if supported {
            (self.on_event)(DropEvent::DragEnter);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &windows::Win32::Foundation::POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_COPY;
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        (self.on_event)(DropEvent::DragLeave);
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &windows::Win32::Foundation::POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        let paths = extract_hdrop_paths(&pdataobj.cloned());
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if paths.is_empty() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
        }
        if !paths.is_empty() {
            (self.on_event)(DropEvent::Drop(paths));
        } else {
            (self.on_event)(DropEvent::DragLeave);
        }
        Ok(())
    }
}

/// Registers a native OLE `IDropTarget` accepting `CF_HDROP` files/folders on `hwnd`.
pub fn register_file_drop_target(hwnd: HWND, on_event: impl Fn(DropEvent) + 'static) -> bool {
    let target: IDropTarget = FileDropTarget {
        on_event: Box::new(on_event),
    }
    .into();
    unsafe { RegisterDragDrop(hwnd, &target).is_ok() }
}

/// Revokes a previously registered OLE `IDropTarget` before window destruction.
pub fn revoke_file_drop_target(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

#[implement(IDropSource)]
struct ClipDropSource;

impl IDropSource_Impl for ClipDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> windows::core::HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> windows::core::HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[implement(IDataObject)]
struct ClipDataObject {
    payload: DragPayload,
}

impl ClipDataObject {
    fn supported_formats(&self) -> Vec<FORMATETC> {
        match &self.payload {
            DragPayload::Files(_) => {
                vec![make_format_etc(CF_HDROP.0), make_format_etc(CF_UNICODETEXT.0)]
            }
            DragPayload::Text(_) => {
                vec![make_format_etc(CF_UNICODETEXT.0), make_format_etc(CF_TEXT.0)]
            }
            DragPayload::Link(_) => {
                let mut v = vec![make_format_etc(CF_UNICODETEXT.0), make_format_etc(CF_TEXT.0)];
                let uw = url_wide_clip_format();
                if uw != 0 {
                    v.push(make_format_etc(uw));
                }
                let ua = url_ansi_clip_format();
                if ua != 0 {
                    v.push(make_format_etc(ua));
                }
                v
            }
            DragPayload::Image { .. } => {
                let mut v = vec![make_format_etc(CF_HDROP.0)];
                let png_cf = png_clip_format();
                if png_cf != 0 {
                    v.push(make_format_etc(png_cf));
                }
                v.push(make_format_etc(CF_DIB.0));
                v
            }
        }
    }

    fn matches(&self, fmt: &FORMATETC) -> bool {
        if (fmt.tymed & (TYMED_HGLOBAL.0 as u32)) == 0
            || (fmt.dwAspect != DVASPECT_CONTENT.0 && fmt.dwAspect != 0)
        {
            return false;
        }
        self.supported_formats()
            .iter()
            .any(|f| f.cfFormat == fmt.cfFormat)
    }

    fn alloc_hglobal_for(&self, cf: u16) -> Result<HGLOBAL> {
        unsafe {
            match &self.payload {
                DragPayload::Text(text) => {
                    if cf == CF_UNICODETEXT.0 {
                        alloc_hglobal_wide_nul(text)
                    } else if cf == CF_TEXT.0 {
                        alloc_hglobal_ansi_nul(text)
                    } else {
                        Err(Error::from_hresult(DV_E_FORMATETC))
                    }
                }
                DragPayload::Link(url) => {
                    if cf == CF_UNICODETEXT.0 || (cf != 0 && cf == url_wide_clip_format()) {
                        alloc_hglobal_wide_nul(url)
                    } else if cf == CF_TEXT.0 || (cf != 0 && cf == url_ansi_clip_format()) {
                        alloc_hglobal_ansi_nul(url)
                    } else {
                        Err(Error::from_hresult(DV_E_FORMATETC))
                    }
                }
                DragPayload::Files(paths) => {
                    if cf == CF_HDROP.0 {
                        alloc_hglobal_hdrop(paths)
                    } else if cf == CF_UNICODETEXT.0 {
                        let joined = paths
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect::<Vec<_>>()
                            .join("\r\n");
                        alloc_hglobal_wide_nul(&joined)
                    } else {
                        Err(Error::from_hresult(DV_E_FORMATETC))
                    }
                }
                DragPayload::Image { path, png_bytes } => {
                    if cf == CF_HDROP.0 {
                        alloc_hglobal_hdrop(std::slice::from_ref(path))
                    } else if cf != 0 && cf == png_clip_format() {
                        alloc_hglobal_bytes(png_bytes)
                    } else if cf == CF_DIB.0 {
                        let dib = crate::platform_win::clipboard::png_to_dib_bytes(png_bytes)
                            .ok_or_else(|| Error::from_hresult(DV_E_FORMATETC))?;
                        alloc_hglobal_bytes(&dib)
                    } else {
                        Err(Error::from_hresult(DV_E_FORMATETC))
                    }
                }
            }
        }
    }
}

impl IDataObject_Impl for ClipDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
        let Some(fmt) = (unsafe { pformatetcin.as_ref() }) else {
            return Err(Error::from_hresult(DV_E_FORMATETC));
        };
        if !self.matches(fmt) {
            return Err(Error::from_hresult(DV_E_FORMATETC));
        }
        let hglobal = self.alloc_hglobal_for(fmt.cfFormat)?;
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> windows::core::HRESULT {
        let Some(fmt) = (unsafe { pformatetc.as_ref() }) else {
            return DV_E_FORMATETC;
        };
        if self.matches(fmt) {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> windows::core::HRESULT {
        if !pformatetcout.is_null() {
            unsafe {
                (*pformatetcout).ptd = std::ptr::null_mut();
            }
        }
        windows::Win32::Foundation::DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *const STGMEDIUM,
        _frelease: BOOL,
    ) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let fmts = self.supported_formats();
        unsafe { SHCreateStdEnumFmtEtc(&fmts) }
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Option<&IAdviseSink>,
    ) -> Result<u32> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
}

/// Runs a native Win32 OLE Drag-and-Drop session (`DoDragDrop`) so images, files, links, and text
/// can be dragged directly from ClipIsland into WeChat, Figma, Feishu, Explorer, Word, VS Code, or browsers.
pub fn start_ole_drag(payload: DragPayload) -> bool {
    let data_obj: IDataObject = ClipDataObject { payload }.into();
    let drop_src: IDropSource = ClipDropSource.into();
    let mut effect = DROPEFFECT::default();
    let hr = unsafe {
        DoDragDrop(
            &data_obj,
            &drop_src,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        )
    };
    hr == DRAGDROP_S_DROP && effect.0 != 0
}

/// Materializes an image PNG into a short-lived `drag_tmp/` file for universal `CF_HDROP` drop targets.
pub fn materialize_drag_image(data_dir: &Path, item_id: &str, png_bytes: &[u8]) -> Option<PathBuf> {
    let dir = data_dir.join("drag_tmp");
    let _ = fs::create_dir_all(&dir);
    let short: String = item_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let path = dir.join(format!("clipisland-{short}.png"));
    // Fast-path cache hit: skip re-writing multi-MB PNG if already materialized on disk
    if fs::metadata(&path)
        .map(|m| m.len() as usize == png_bytes.len())
        .unwrap_or(false)
    {
        return Some(path);
    }
    // Keep drag_tmp bounded (at most 12 recent files)
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        if files.len() > 12 {
            files.sort();
            for old in files.iter().take(files.len() - 10) {
                let _ = fs::remove_file(old);
            }
        }
    }
    fs::write(&path, png_bytes).ok()?;
    Some(path)
}

/// Opens a validated `http://` or `https://` URL in the user's default browser via `ShellExecuteW`.
pub fn open_url_in_browser(url: &str) -> bool {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return false;
    }
    let verb: Vec<u16> = OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let target: Vec<u16> = OsStr::new(trimmed)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let res = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

/// Opens any local file, shortcut (`.lnk`), or folder natively via `ShellExecuteW`.
pub fn open_shell_path(path: &Path) -> bool {
    let verb: Vec<u16> = OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let target: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let res = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

/// Opens Windows Explorer and highlights `path` (`/select,"<path>"`).
pub fn reveal_in_explorer(path: &Path) -> bool {
    let verb: Vec<u16> = OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let exe: Vec<u16> = OsStr::new("explorer.exe")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let arg_str = format!("/select,\"{}\"", path.to_string_lossy());
    let args: Vec<u16> = OsStr::new(&arg_str)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let res = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(exe.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

/// Safely moves a local file or folder to the Windows Recycle Bin (`FOF_ALLOWUNDO`).
pub fn recycle_path(path: &Path) -> bool {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0); // Double-null terminated for SHFileOperationW
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT).0 as u16,
        fAnyOperationsAborted: BOOL(0),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

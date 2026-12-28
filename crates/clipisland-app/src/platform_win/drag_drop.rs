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
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, CF_HDROP, CF_UNICODETEXT, DROPEFFECT,
    DROPEFFECT_COPY,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{SHCreateStdEnumFmtEtc, ShellExecuteW, DROPFILES};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Payload prepared for a native Win32 OLE Drag-Out operation.
pub enum DragPayload {
    Files(Vec<PathBuf>),
    Text(String),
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
    fn format_etc(&self) -> FORMATETC {
        let cf = match self.payload {
            DragPayload::Files(_) => CF_HDROP.0,
            DragPayload::Text(_) => CF_UNICODETEXT.0,
        };
        FORMATETC {
            cfFormat: cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        }
    }

    fn matches(&self, fmt: &FORMATETC) -> bool {
        let expected = self.format_etc();
        fmt.cfFormat == expected.cfFormat
            && (fmt.tymed & (TYMED_HGLOBAL.0 as u32)) != 0
            && (fmt.dwAspect == DVASPECT_CONTENT.0 || fmt.dwAspect == 0)
    }

    fn alloc_hglobal(&self) -> Result<HGLOBAL> {
        match &self.payload {
            DragPayload::Text(text) => {
                let wide: Vec<u16> = OsStr::new(text)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let bytes = wide.len() * 2;
                unsafe {
                    let hmem = GlobalAlloc(GLOBAL_ALLOC_FLAGS(GHND.0), bytes)?;
                    let ptr = GlobalLock(hmem) as *mut u16;
                    if ptr.is_null() {
                        return Err(Error::from_win32());
                    }
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    let _ = GlobalUnlock(hmem);
                    Ok(hmem)
                }
            }
            DragPayload::Files(paths) => {
                let mut wide: Vec<u16> = Vec::new();
                for p in paths {
                    wide.extend(p.as_os_str().encode_wide());
                    wide.push(0);
                }
                wide.push(0);
                let header_sz = std::mem::size_of::<DROPFILES>();
                let total_bytes = header_sz + wide.len() * 2;
                unsafe {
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
        let hglobal = self.alloc_hglobal()?;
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
        let fmts = [self.format_etc()];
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

/// Runs a native Win32 OLE Drag-and-Drop session (`DoDragDrop`) so images, files, and text
/// can be dragged directly from ClipIsland into WeChat, Figma, Feishu, Explorer, or browsers.
pub fn start_ole_drag(payload: DragPayload) -> bool {
    let data_obj: IDataObject = ClipDataObject { payload }.into();
    let drop_src: IDropSource = ClipDropSource.into();
    let mut effect = DROPEFFECT::default();
    let hr = unsafe { DoDragDrop(&data_obj, &drop_src, DROPEFFECT_COPY, &mut effect) };
    hr == DRAGDROP_S_DROP && effect.0 != 0
}

/// Materializes an image PNG into a short-lived `drag_tmp/` file for universal `CF_HDROP` drop targets.
pub fn materialize_drag_image(data_dir: &Path, item_id: &str, png_bytes: &[u8]) -> Option<PathBuf> {
    let dir = data_dir.join("drag_tmp");
    let _ = fs::create_dir_all(&dir);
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
    let short: String = item_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect();
    let path = dir.join(format!("clipisland-{short}.png"));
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

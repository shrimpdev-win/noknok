use crate::media::wide;
use nk_types::AppResult;
use std::{
    fs::File,
    io::BufReader,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    core::{implement, w, Error, Result, BOOL, HRESULT, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Storage::FileSystem::GetShortPathNameW,
        System::{
            Com::*,
            DataExchange::RegisterClipboardFormatW,
            Memory::*,
            Ole::*,
            SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON, SW_SHOWNORMAL},
        },
    },
};

fn strip_verbatim_prefix(w: &[u16]) -> Vec<u16> {
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if w.len() >= 8
        && w.starts_with(&VERBATIM)
        && w[4..7]
            .iter()
            .zip(b"UNC")
            .all(|(&a, &b)| u8::try_from(a).is_ok_and(|c| c.eq_ignore_ascii_case(&b)))
        && w[7] == u16::from(b'\\')
    {
        let mut out = Vec::with_capacity(w.len() - 6);
        out.extend_from_slice(&[u16::from(b'\\'), u16::from(b'\\')]);
        out.extend_from_slice(&w[8..]);
        return out;
    }
    if w.starts_with(&VERBATIM) {
        return w[4..].to_vec();
    }
    w.to_vec()
}

fn shell_wide(path: &Path) -> Result<Vec<u16>> {
    let abs = std::path::absolute(path).map_err(|_| Error::from(E_INVALIDARG))?;
    let raw: Vec<u16> = abs.as_os_str().encode_wide().collect();
    if raw.is_empty() || raw.contains(&0) {
        return Err(E_INVALIDARG.into());
    }
    let mut plain = strip_verbatim_prefix(&raw);
    if plain.len() >= 260 {
        let long_w = wide(&abs)?;
        let needed = unsafe { GetShortPathNameW(PCWSTR(long_w.as_ptr()), None) };
        if needed > 0 {
            let mut buf = vec![0u16; needed as usize];
            let len = unsafe { GetShortPathNameW(PCWSTR(long_w.as_ptr()), Some(&mut buf)) };
            if len > 0 && (len as usize) < buf.len() {
                buf.truncate(len as usize);
                let short = strip_verbatim_prefix(&buf);
                if !short.is_empty() && !short.contains(&0) {
                    plain = short;
                }
            }
        }
    }
    plain.push(0);
    Ok(plain)
}
struct Ole;
impl Ole {
    fn start() -> Result<Self> {
        unsafe {
            OleInitialize(None)?;
        }
        Ok(Self)
    }
}
impl Drop for Ole {
    fn drop(&mut self) {
        unsafe {
            OleUninitialize();
        }
    }
}
struct Pidl(*mut ITEMIDLIST);
impl Pidl {
    fn parse(p: &Path) -> Result<Self> {
        let mut ptr = ptr::null_mut();
        unsafe {
            SHParseDisplayName(PCWSTR(shell_wide(p)?.as_ptr()), None, &mut ptr, 0, None)?;
        }
        if ptr.is_null() {
            return Err(E_FAIL.into());
        }
        Ok(Self(ptr))
    }
    fn clone_parent(&self) -> Result<Self> {
        unsafe {
            let raw = ILClone(self.0);
            if raw.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            let parent = Self(raw);
            if !ILRemoveLastID(Some(parent.0)).as_bool() {
                return Err(E_INVALIDARG.into());
            }
            Ok(parent)
        }
    }
}
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe {
            ILFree(Some(self.0.cast_const()));
        }
    }
}

fn has_same_parent(abs_paths: &[PathBuf]) -> bool {
    let Some(first_parent) = abs_paths
        .first()
        .and_then(|p| p.parent())
        .map(crate::normalize_path_key)
    else {
        return false;
    };
    abs_paths.iter().all(|p| {
        p.parent().map(crate::normalize_path_key).as_deref() == Some(first_parent.as_str())
    })
}

fn data(paths: &[PathBuf]) -> Result<IDataObject> {
    if paths.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let abs_paths = paths
        .iter()
        .map(|p| std::path::absolute(p).map_err(|_| Error::from(E_INVALIDARG)))
        .collect::<Result<Vec<_>>>()?;
    let same_parent = has_same_parent(&abs_paths);
    unsafe {
        let obj: IDataObject = if same_parent {
            let ids = abs_paths
                .iter()
                .map(|p| Pidl::parse(p))
                .collect::<Result<Vec<_>>>()?;
            let parent = ids[0].clone_parent()?;
            let mut children = Vec::with_capacity(ids.len());
            for id in &ids {
                let child = ILFindLastID(id.0);
                if child.is_null() {
                    return Err(E_INVALIDARG.into());
                }
                children.push(child.cast_const());
            }
            SHCreateDataObject(Some(parent.0.cast_const()), Some(&children), None)?
        } else {
            SHCreateDataObject(None, None, None)?
        };
        let id = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        if id == 0 {
            return Err(Error::from_thread());
        }
        let header = DROPFILES {
            pFiles: std::mem::size_of::<DROPFILES>() as u32,
            fWide: true.into(),
            ..Default::default()
        };
        let mut drop = std::slice::from_raw_parts(
            (&header as *const DROPFILES).cast::<u8>(),
            std::mem::size_of::<DROPFILES>(),
        )
        .to_vec();
        for file in &abs_paths {
            for u in shell_wide(file)? {
                drop.extend_from_slice(&u.to_le_bytes());
            }
        }
        drop.extend_from_slice(&[0, 0]);
        set_bytes(&obj, CF_HDROP.0, &drop)?;
        set_bytes(&obj, id as u16, &DROPEFFECT_COPY.0.to_le_bytes())?;
        Ok(obj)
    }
}
fn set_bytes(obj: &IDataObject, id: u16, bytes: &[u8]) -> Result<()> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(mem);
        if p.is_null() {
            let e = Error::from_thread();
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast(), bytes.len());
        let _ = GlobalUnlock(mem);
        let fmt = FORMATETC {
            cfFormat: id,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: mem },
            ..Default::default()
        };
        if let Err(e) = obj.SetData(&fmt, &medium, true) {
            let _ = GlobalFree(Some(mem));
            return Err(e);
        }
        Ok(())
    }
}
fn sta_with<T: Send>(err_msg: &'static str, f: impl FnOnce() -> Result<T> + Send) -> AppResult<T> {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .spawn_scoped(s, || {
                let _ole = Ole::start()?;
                f()
            })
            .map_err(|e| {
                log::warn!("Shell thread: {e}");
                err_msg.to_owned()
            })?
            .join()
            .map_err(|_| err_msg.to_owned())
    })?
    .map_err(|e| {
        log::warn!("Shell: {e}");
        err_msg.into()
    })
}

fn sta<T: Send>(f: impl FnOnce() -> Result<T> + Send) -> AppResult<T> {
    sta_with("Windows 파일 작업 실패", f)
}
#[allow(dead_code)]
#[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
#[cfg_attr(not(target_arch = "x86"), repr(C))]
struct ShellExecuteInfoW {
    cb_size: u32,
    f_mask: u32,
    hwnd: HWND,
    lp_verb: PCWSTR,
    lp_file: PCWSTR,
    lp_parameters: PCWSTR,
    lp_directory: PCWSTR,
    n_show: i32,
    h_inst_app: HINSTANCE,
    lp_id_list: *mut std::ffi::c_void,
    lp_class: PCWSTR,
    hkey_class: *mut std::ffi::c_void,
    dw_hot_key: u32,
    h_icon_or_monitor: HANDLE,
    h_process: HANDLE,
}

fn shell_execute(explore: bool, path: &Path, err_msg: &'static str) -> AppResult<()> {
    windows_core::link!("shell32.dll" "system" fn ShellExecuteExW(pexecinfo: *mut std::ffi::c_void) -> BOOL);
    sta_with(err_msg, || {
        let file = shell_wide(path)?;
        let mut info = ShellExecuteInfoW {
            cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
            f_mask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            hwnd: HWND::default(),
            lp_verb: if explore { w!("explore") } else { w!("open") },
            lp_file: PCWSTR(file.as_ptr()),
            lp_parameters: PCWSTR::null(),
            lp_directory: PCWSTR::null(),
            n_show: SW_SHOWNORMAL.0,
            h_inst_app: HINSTANCE::default(),
            lp_id_list: ptr::null_mut(),
            lp_class: PCWSTR::null(),
            hkey_class: ptr::null_mut(),
            dw_hot_key: 0,
            h_icon_or_monitor: HANDLE::default(),
            h_process: HANDLE::default(),
        };
        unsafe { ShellExecuteExW((&mut info as *mut ShellExecuteInfoW).cast()).ok() }
    })
}

fn retry_clipboard(mut op: impl FnMut() -> Result<()>) -> Result<()> {
    const DELAYS_MS: [u64; 6] = [20, 30, 40, 50, 65, 80];
    let mut attempt = 0;
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) if attempt < DELAYS_MS.len() && e.code() == CLIPBRD_E_CANT_OPEN => {
                std::thread::sleep(std::time::Duration::from_millis(DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn copy_files(paths: &[PathBuf]) -> AppResult<()> {
    sta_with("파일을 복사할 수 없음", || {
        let obj = data(paths)?;
        retry_clipboard(|| unsafe { OleSetClipboard(&obj) })?;
        if let Err(e) = retry_clipboard(|| unsafe { OleFlushClipboard() }) {
            let _ = unsafe { OleSetClipboard(None) };
            return Err(e);
        }
        Ok(())
    })
}
pub fn reveal(path: &Path) -> AppResult<()> {
    sta(|| {
        let p = Pidl::parse(path)?;
        unsafe { SHOpenFolderAndSelectItems(p.0, None, 0) }
    })
}
pub fn open_default(path: &Path) -> AppResult<()> {
    shell_execute(false, path, "파일을 열 수 없음")
}
pub fn open_folder(dir: &Path) -> AppResult<()> {
    shell_execute(true, dir, "저장 폴더를 열 수 없음")
}

fn continue_drag(esc: bool, keys: MODIFIERKEYS_FLAGS, saw_button_down: &AtomicBool) -> HRESULT {
    if esc || (keys.0 & MK_RBUTTON.0) != 0 {
        DRAGDROP_S_CANCEL
    } else if (keys.0 & MK_LBUTTON.0) != 0 {
        saw_button_down.store(true, Ordering::Relaxed);
        S_OK
    } else if saw_button_down.load(Ordering::Relaxed) {
        DRAGDROP_S_DROP
    } else {
        DRAGDROP_S_CANCEL
    }
}

#[implement(IDropSource)]
struct Source {
    saw_button_down: AtomicBool,
}
impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, esc: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        continue_drag(esc.as_bool(), keys, &self.saw_button_down)
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

fn drag_image(obj: &IDataObject, poster: &Path) -> Option<()> {
    let mut r = png::Decoder::new(BufReader::new(File::open(poster).ok()?))
        .read_info()
        .ok()?;
    let len = r.output_buffer_size()?;
    if len > 640 * 640 * 4 {
        return None;
    }
    let mut pixels = vec![0; len];
    let info = r.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgb || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let w = info.width;
    let h = info.height;
    let scale = w.max(h).div_ceil(160).max(1);
    let (ow, oh) = ((w / scale).max(1), (h / scale).max(1));
    let mut bgra = Vec::with_capacity((ow * oh * 4) as usize);
    for y in 0..oh {
        for x in 0..ow {
            let i = ((y * scale * w + x * scale) * 3) as usize;
            bgra.extend_from_slice(&[pixels[i + 2], pixels[i + 1], pixels[i], 255]);
        }
    }
    unsafe {
        let helper: IDragSourceHelper =
            CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ow as i32,
                biHeight: -(oh as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(bmp.into());
            return None;
        }
        ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
        let image = SHDRAGIMAGE {
            sizeDragImage: SIZE {
                cx: ow as i32,
                cy: oh as i32,
            },
            ptOffset: POINT { x: 4, y: 4 },
            hbmpDragImage: bmp,
            crColorKey: COLORREF(0xffffffff),
        };
        if helper.InitializeFromBitmap(&image, obj).is_err() {
            let _ = DeleteObject(bmp.into());
            return None;
        }
    }
    Some(())
}
fn drag_failure(e: impl std::fmt::Display) -> String {
    log::warn!("Drag: {e}");
    "끌어 놓기 중단".into()
}

pub fn start_drag(path: &Path, poster: Option<&Path>) -> AppResult<bool> {
    let _ole = Ole::start().map_err(drag_failure)?;
    let obj = data(&[path.to_owned()]).map_err(drag_failure)?;
    if let Some(p) = poster {
        let _ = drag_image(&obj, p);
    }
    let primary_button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    if unsafe { GetAsyncKeyState(i32::from(primary_button.0)) } >= 0 {
        return Ok(false);
    }
    let src: IDropSource = Source {
        saw_button_down: AtomicBool::new(false),
    }
    .into();
    let mut effect = DROPEFFECT_NONE;
    let allowed = DROPEFFECT_COPY;
    let hr = unsafe { DoDragDrop(&obj, &src, allowed, &mut effect) };
    accepted(hr, effect).map_err(drag_failure)
}

fn accepted(hr: HRESULT, effect: DROPEFFECT) -> Result<bool> {
    hr.ok()?;
    Ok(hr == DRAGDROP_S_DROP && effect.0 & DROPEFFECT_COPY.0 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_must_accept_file() {
        assert!(accepted(DRAGDROP_S_DROP, DROPEFFECT_COPY).unwrap());
        assert!(!accepted(DRAGDROP_S_DROP, DROPEFFECT_MOVE).unwrap());
        assert!(!accepted(DRAGDROP_S_CANCEL, DROPEFFECT_COPY).unwrap());
        assert!(!accepted(DRAGDROP_S_DROP, DROPEFFECT_NONE).unwrap());
        assert!(!accepted(DRAGDROP_S_DROP, DROPEFFECT_LINK).unwrap());
    }

    #[test]
    fn shell_execute_info_layout_matches_windows_abi() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<ShellExecuteInfoW>(), 112);
        #[cfg(target_pointer_width = "32")]
        assert_eq!(std::mem::size_of::<ShellExecuteInfoW>(), 60);
    }

    #[test]
    fn query_continue_drag_cancels_on_escape_right_button_and_unseen_press() {
        // Button never observed as pressed -> must cancel instead of accidentally dropping.
        let never_down = AtomicBool::new(false);
        assert_eq!(
            continue_drag(false, MODIFIERKEYS_FLAGS(0), &never_down),
            DRAGDROP_S_CANCEL
        );

        let seen = AtomicBool::new(false);
        assert_eq!(continue_drag(false, MK_LBUTTON, &seen), S_OK);
        assert!(seen.load(Ordering::Relaxed));
        assert_eq!(continue_drag(true, MK_LBUTTON, &seen), DRAGDROP_S_CANCEL);
        assert_eq!(
            continue_drag(
                false,
                MODIFIERKEYS_FLAGS(MK_LBUTTON.0 | MK_RBUTTON.0),
                &seen
            ),
            DRAGDROP_S_CANCEL
        );
        assert_eq!(continue_drag(false, MK_RBUTTON, &seen), DRAGDROP_S_CANCEL);
        assert_eq!(
            continue_drag(false, MODIFIERKEYS_FLAGS(0), &seen),
            DRAGDROP_S_DROP
        );
    }

    #[test]
    fn retry_clipboard_retries_cant_open_and_stops_on_other_error() {
        let mut calls = 0;
        retry_clipboard(|| {
            calls += 1;
            if calls < 3 {
                Err(CLIPBRD_E_CANT_OPEN.into())
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert_eq!(calls, 3);

        let mut fail_calls = 0;
        let err = retry_clipboard(|| {
            fail_calls += 1;
            Err(CLIPBRD_E_CANT_OPEN.into())
        })
        .unwrap_err();
        assert_eq!(err.code(), CLIPBRD_E_CANT_OPEN);
        assert_eq!(fail_calls, 7);

        let mut non_retry_calls = 0;
        let err2 = retry_clipboard(|| {
            non_retry_calls += 1;
            Err(E_FAIL.into())
        })
        .unwrap_err();
        assert_eq!(err2.code(), E_FAIL);
        assert_eq!(non_retry_calls, 1);
    }

    #[test]
    fn copy_files_open_default_and_open_folder_return_dedicated_errors() {
        assert_eq!(copy_files(&[]).unwrap_err(), "파일을 복사할 수 없음");
        assert_eq!(
            open_default(Path::new("C:\\invalid\0clip.mp4")).unwrap_err(),
            "파일을 열 수 없음"
        );
        assert_eq!(
            open_folder(Path::new("C:\\invalid\0folder")).unwrap_err(),
            "저장 폴더를 열 수 없음"
        );
    }

    #[test]
    fn shell_wide_strips_verbatim_prefix_preserves_under_max_path_and_rejects_nul() {
        let decode = |w: Vec<u16>| {
            assert_eq!(w.last(), Some(&0));
            String::from_utf16(&w[..w.len() - 1]).unwrap()
        };

        assert_eq!(
            decode(shell_wide(Path::new(r"C:\Users\test\clip.mp4")).unwrap()),
            r"C:\Users\test\clip.mp4"
        );
        assert_eq!(
            decode(shell_wide(Path::new(r"\\?\C:\Users\test\clip.mp4")).unwrap()),
            r"C:\Users\test\clip.mp4"
        );
        assert_eq!(
            decode(shell_wide(Path::new(r"\\?\UNC\server\share\clip.mp4")).unwrap()),
            r"\\server\share\clip.mp4"
        );
        // 252-char path (within MAX_PATH=260) must keep its full filename without 8.3 shortening.
        let dir = tempfile::tempdir().unwrap();
        let base_len = dir.path().to_string_lossy().encode_utf16().count();
        let pad_len = 250usize.saturating_sub(base_len + r"\NoknokLongName.mp4".len());
        if pad_len > 0 {
            let sub = dir.path().join("a".repeat(pad_len));
            if std::fs::create_dir_all(&sub).is_ok() {
                let file = sub.join("NoknokLongName.mp4");
                if std::fs::write(&file, b"x").is_ok() {
                    let expected = file.to_string_lossy().into_owned();
                    let expected_plain = expected.strip_prefix(r"\\?\").unwrap_or(&expected);
                    assert!(expected_plain.encode_utf16().count() < 260);
                    assert_eq!(decode(shell_wide(&file).unwrap()), expected_plain);
                }
            }
        }
        assert!(shell_wide(Path::new("C:\\invalid\0folder")).is_err());
    }

    #[test]
    fn same_parent_normalizes_case_and_verbatim_prefix() {
        assert!(has_same_parent(&[
            PathBuf::from(r"\\?\C:\Users\Test\a.mp4"),
            PathBuf::from(r"c:\users\test\b.mp4"),
        ]));
        assert!(has_same_parent(&[
            PathBuf::from(r"\\?\UNC\Server\Share\Sub\a.mp4"),
            PathBuf::from(r"\\server\share\sub\b.mp4"),
        ]));
        assert!(!has_same_parent(&[
            PathBuf::from(r"C:\Users\Test\a.mp4"),
            PathBuf::from(r"C:\Users\Other\b.mp4"),
        ]));
    }
}

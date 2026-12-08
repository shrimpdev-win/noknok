use nk_types::{AppResult, Rect, WindowHit};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Default)]
pub struct PillFocusFlag {
    allow_activate: AtomicBool,
    prev_foreground: AtomicIsize,
}

impl PillFocusFlag {
    pub fn allow_activate(&self) -> bool {
        self.allow_activate.load(Ordering::Acquire)
    }
}

pub fn show_passive(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == "pill" {
        return crate::windows::show_pill(w);
    }
    set_overlay_visible(w, true)
}

pub fn hide_overlay(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == "pill" {
        return crate::windows::hide_pill(w);
    }
    set_overlay_visible(w, false)
}

pub fn client_animations() -> bool {
    let mut enabled = 1i32;
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    enabled != 0
}

pub fn set_overlay_visible(w: &WebviewWindow, visible: bool) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    unsafe {
        let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
    Ok(())
}

pub fn raise_passive(w: &WebviewWindow, always_on_top: bool) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        if !always_on_top {
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
        }
    }
    Ok(())
}

/// Must run on the GUI thread that owns `w`.
pub fn set_pill_activatable(w: &WebviewWindow, active: bool) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    let flag = w.state::<PillFocusFlag>();
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if active {
            let fg = GetForegroundWindow();
            if !fg.0.is_null() && fg != hwnd && GetAncestor(fg, GA_ROOT) != hwnd {
                flag.prev_foreground.store(fg.0 as isize, Ordering::Release);
            }
            flag.allow_activate.store(true, Ordering::Release);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_NOACTIVATE.0 as isize));
            let _ = SetForegroundWindow(hwnd);
        } else {
            flag.allow_activate.store(false, Ordering::Release);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | (WS_EX_NOACTIVATE.0 as isize));
            let prev = flag.prev_foreground.swap(0, Ordering::AcqRel);
            let fg = GetForegroundWindow();
            if (fg == hwnd || GetAncestor(fg, GA_ROOT) == hwnd) && prev != 0 {
                let prev_hwnd = HWND(prev as _);
                if IsWindow(Some(prev_hwnd)).as_bool() {
                    let _ = SetForegroundWindow(prev_hwnd);
                }
            }
        }
    }
    Ok(())
}

/// Resets `WS_EX_NOACTIVATE` without touching foreground focus (used when hiding the pill).
pub fn clear_pill_activatable(w: &WebviewWindow) {
    let Some(flag) = w.try_state::<PillFocusFlag>() else {
        return;
    };
    if !flag.allow_activate.swap(false, Ordering::AcqRel) {
        return;
    }
    flag.prev_foreground.store(0, Ordering::Release);
    if let Ok(raw) = w.hwnd() {
        let hwnd = HWND(raw.0);
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | (WS_EX_NOACTIVATE.0 as isize));
        }
    }
}

/// Must run on the GUI thread that owns `w`.
pub fn install_passive_subclass(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    unsafe {
        if !SetWindowSubclass(hwnd, Some(passive_proc), 2, 0).as_bool() {
            return Err("패시브 창 초기화 실패".into());
        }
    }
    Ok(())
}

unsafe extern "system" fn passive_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(hwnd, Some(passive_proc), id);
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

// Installed on the GUI thread. Box ownership transfers back on WM_NCDESTROY.
pub fn remember_drag(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    let ptr = Box::into_raw(Box::new(w.app_handle().clone()));
    unsafe {
        if !SetWindowSubclass(hwnd, Some(pill_proc), 1, ptr as usize).as_bool() {
            drop(Box::from_raw(ptr));
            return Err("알약 위치 저장 초기화 실패".into());
        }
    }
    Ok(())
}

static PILL_DRAGGING: AtomicBool = AtomicBool::new(false);
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn set_pill_hwnd(hwnd: isize) {
    PILL_HWND.store(hwnd, Ordering::Release);
}

pub fn clear_pill_hwnd() {
    PILL_HWND.store(0, Ordering::Release);
}

pub fn pill_dragging() -> bool {
    PILL_DRAGGING.load(Ordering::Acquire)
}

struct DisplayRelayoutGuard(AppHandle);

impl Drop for DisplayRelayoutGuard {
    fn drop(&mut self) {
        self.0
            .state::<crate::state::Shell>()
            .display_relayout
            .store(false, Ordering::Release);
    }
}

unsafe extern "system" fn pill_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        let app = &*(data as *const AppHandle);
        if !app
            .try_state::<PillFocusFlag>()
            .is_some_and(|f| f.allow_activate())
        {
            return LRESULT(MA_NOACTIVATE as isize);
        }
    }
    if msg == WM_ENTERSIZEMOVE {
        PILL_DRAGGING.store(true, Ordering::Release);
        let app = &*(data as *const AppHandle);
        let _ = tauri::Emitter::emit(app, "pill-drag", serde_json::json!({ "dragging": true }));
    } else if matches!(msg, WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED) {
        let app = &*(data as *const AppHandle);
        let shell = app.state::<crate::state::Shell>();
        shell.relayout_dirty.store(true, Ordering::Release);
        shell.monitors_dirty.store(true, Ordering::Release);
        if !PILL_DRAGGING.load(Ordering::Acquire)
            && !shell.display_relayout.swap(true, Ordering::AcqRel)
        {
            let guard = DisplayRelayoutGuard(app.clone());
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let _guard = guard;
                crate::windows::run_display_relayout(&handle);
            });
        }
    } else if msg == WM_EXITSIZEMOVE {
        let res = DefSubclassProc(hwnd, msg, wp, lp);
        PILL_DRAGGING.store(false, Ordering::Release);
        let app = &*(data as *const AppHandle);
        let _ = tauri::Emitter::emit(app, "pill-drag", serde_json::json!({ "dragging": false }));
        {
            let shell = app.state::<crate::state::Shell>();
            if shell.relayout_dirty.load(Ordering::Acquire)
                && !shell.display_relayout.swap(true, Ordering::AcqRel)
            {
                let _guard = DisplayRelayoutGuard(app.clone());
                crate::windows::run_display_relayout(app);
            }
        }
        if crate::windows::pill_awaiting_monitor(app) {
            return res;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() {
            let state = app.state::<crate::state::Shell>();
            let is_edge = state.session.lock().view.settings.hide_mode == nk_types::HideMode::Edge;
            let anchor = if is_edge {
                let current = Rect {
                    x: r.left,
                    y: r.top,
                    w: (r.right - r.left).max(1) as u32,
                    h: (r.bottom - r.top).max(1) as u32,
                };
                if let Some(snapped) = crate::windows::snap_edge_pill(app, current) {
                    if snapped != current {
                        let _ = place_hwnd(hwnd, snapped);
                    }
                    let mut final_r = RECT::default();
                    if GetWindowRect(hwnd, &mut final_r).is_ok() {
                        (final_r.right, final_r.bottom)
                    } else {
                        (snapped.x + snapped.w as i32, snapped.y + snapped.h as i32)
                    }
                } else {
                    (r.right, r.bottom)
                }
            } else {
                // Save bottom-right anchor so dragging while a panel is expanded keeps the pill anchored.
                (r.right, r.bottom)
            };
            let mut s = state.session.lock();
            s.view.settings.pill_pos = Some(anchor);
            let mut view = s.view.clone();
            drop(s);
            crate::state::sync_derived(&mut view);
            let _ = tauri::Emitter::emit(app, "state", view);
            let handle = app.clone();
            std::thread::spawn(move || {
                let shell = handle.state::<crate::state::Shell>();
                let _action_guard = shell.actions.lock();
                if let Err(e) = crate::settings_store::save_latest(|| {
                    shell.session.lock().view.settings.clone()
                }) {
                    log::warn!("{e}");
                }
            });
        }
        return res;
    } else if msg == WM_NCDESTROY {
        PILL_DRAGGING.store(false, Ordering::Release);
        clear_pill_hwnd();
        let _ = RemoveWindowSubclass(hwnd, Some(pill_proc), id);
        drop(Box::from_raw(data as *mut AppHandle));
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

pub fn cursor() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p).ok()?;
    }
    Some((p.x, p.y))
}

unsafe fn is_own_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let own = std::process::id();
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == own {
        return true;
    }
    let root = GetAncestor(hwnd, GA_ROOT);
    if !root.0.is_null() && root != hwnd {
        let mut root_pid = 0u32;
        GetWindowThreadProcessId(root, Some(&mut root_pid));
        if root_pid == own {
            return true;
        }
    }
    false
}

pub fn foreground_for_recording(app: &AppHandle) -> isize {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return 0;
        }
        let pill_raw = PILL_HWND.load(Ordering::Acquire);
        if pill_raw != 0 {
            let pill_hwnd = HWND(pill_raw as _);
            if fg == pill_hwnd || GetAncestor(fg, GA_ROOT) == pill_hwnd {
                let prev = app
                    .try_state::<PillFocusFlag>()
                    .map_or(0, |f| f.prev_foreground.load(Ordering::Acquire));
                if prev != 0 {
                    let prev_hwnd = HWND(prev as _);
                    if IsWindow(Some(prev_hwnd)).as_bool() && !is_own_window(prev_hwnd) {
                        return prev;
                    }
                }
                return 0;
            }
        }
        if is_own_window(fg) {
            return 0;
        }
        fg.0 as isize
    }
}
pub fn restore_focus(handle: isize) {
    if handle != 0 {
        unsafe {
            let hwnd = HWND(handle as _);
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

pub fn protect(w: &WebviewWindow, passive: bool) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    unsafe {
        if passive {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                style | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize,
            );
        }
        if let Err(primary_err) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
            log::warn!(
                "WDA_EXCLUDEFROMCAPTURE failed ({primary_err}); falling back to WDA_MONITOR"
            );
            SetWindowDisplayAffinity(hwnd, WDA_MONITOR)
                .map_err(|e| format!("창 캡처 제외 설정 실패 ({e})"))?;
        }
    }
    Ok(())
}

unsafe fn place_hwnd(hwnd: HWND, rect: Rect) -> AppResult<()> {
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    SetWindowPos(
        hwnd,
        None,
        rect.x,
        rect.y,
        rect.w as i32,
        rect.h as i32,
        flags,
    )
    .map_err(|e| e.to_string())?;
    // Moving across monitors with different DPI triggers WM_DPICHANGED synchronously
    // during SetWindowPos, where tao overwrites the window bounds with the suggested rect.
    let mut actual = RECT::default();
    if GetWindowRect(hwnd, &mut actual).is_ok()
        && (
            actual.left,
            actual.top,
            actual.right - actual.left,
            actual.bottom - actual.top,
        ) != (rect.x, rect.y, rect.w as i32, rect.h as i32)
    {
        SetWindowPos(
            hwnd,
            None,
            rect.x,
            rect.y,
            rect.w as i32,
            rect.h as i32,
            flags,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn place(w: &WebviewWindow, rect: Rect) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    unsafe { place_hwnd(hwnd, rect) }
}

pub fn window_hit(handle: i64) -> Option<WindowHit> {
    let hwnd = HWND(handle as _);
    let mut pid = 0;
    let mut bounds = RECT::default();
    let mut cloaked = 0u32;
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || GetAncestor(hwnd, GA_ROOT) != hwnd {
            return None;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if pid == std::process::id()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || style & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0) != 0
        {
            return None;
        }
        let mut class_buf = [0u16; 64];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(class_name.as_str(), "Progman" | "WorkerW") {
                return None;
            }
        }
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
        if cloaked != 0 {
            return None;
        }
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut bounds as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
        .ok()?;
        let w: u32 = (bounds.right - bounds.left).try_into().ok()?;
        let h: u32 = (bounds.bottom - bounds.top).try_into().ok()?;
        if w < 8 || h < 8 {
            return None;
        }
        let rect = Rect {
            x: bounds.left,
            y: bounds.top,
            w,
            h,
        };
        let mut title = [0u16; 512];
        let len = GetWindowTextW(hwnd, &mut title) as usize;
        Some(WindowHit {
            hwnd: handle,
            rect,
            title: String::from_utf16_lossy(&title[..len]),
        })
    }
}

pub fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x
        && y >= r.y
        && (x as i64) < r.x as i64 + r.w as i64
        && (y as i64) < r.y as i64 + r.h as i64
}

pub fn window_at_point(x: i32, y: i32) -> Option<WindowHit> {
    unsafe {
        let mut hwnd = GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT);
        // The visible selection overlay is normally the first hit. Walk behind it in Z order.
        while !hwnd.is_invalid() {
            if let Some(hit) = window_hit(hwnd.0 as i64) {
                if contains(hit.rect, x, y) {
                    return Some(hit);
                }
            }
            hwnd = GetWindow(hwnd, GW_HWNDNEXT).ok()?;
        }
    }
    None
}

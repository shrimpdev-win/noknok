use nk_types::{AppResult, Rect, WindowHit};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::core::PCWSTR;
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
        Gdi::{CreateRectRgn, DeleteObject, GetWindowRgnBox, SetWindowRgn, RGN_ERROR},
    },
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

/// Immediately hides the overlay window, verifies it is hidden, and flushes DWM
/// (with a 1-frame fallback if DWM composition is unavailable, e.g. RDP) so the very first
/// captured frame never includes a lingering bar.
pub fn hide_overlay_immediate(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    set_overlay_visible(w, false)?;
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            return Err("작업 처리 실패".into());
        }
        if let Err(e) = DwmFlush() {
            log::warn!("DwmFlush after pill hide failed ({e}); waiting one frame");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    Ok(())
}

/// Restricts the pill HWND's native hit-test & clip region to `local_rect` when folded so
/// the transparent left portion passes every click/touch cleanly to underlying windows
/// without adding `WS_EX_LAYERED` (preserving DirectComposition transparency) or calling Tao.
/// Pass `None` to restore the full window region. Returns `true` when verified applied.
pub fn set_pill_edge_region(w: &WebviewWindow, local_rect: Option<Rect>) -> AppResult<bool> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    Ok(unsafe { set_pill_edge_region_hwnd(hwnd, local_rect) })
}

pub(crate) unsafe fn set_pill_edge_region_hwnd(hwnd: HWND, local_rect: Option<Rect>) -> bool {
    if hwnd.0.is_null() || !IsWindow(Some(hwnd)).as_bool() {
        return false;
    }
    match local_rect {
        Some(r) => {
            let right = r.x.saturating_add(r.w as i32);
            let bottom = r.y.saturating_add(r.h as i32);
            let rgn = CreateRectRgn(r.x, r.y, right, bottom);
            if rgn.is_invalid() {
                return false;
            }
            if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
                let _ = DeleteObject(rgn.into());
                return false;
            }
            let mut box_r = RECT::default();
            let kind = GetWindowRgnBox(hwnd, &mut box_r);
            kind != RGN_ERROR
                && box_r.left == r.x
                && box_r.top == r.y
                && box_r.right == right
                && box_r.bottom == bottom
        }
        None => {
            if SetWindowRgn(hwnd, None, true) == 0 {
                return false;
            }
            let mut box_r = RECT::default();
            GetWindowRgnBox(hwnd, &mut box_r) == RGN_ERROR
        }
    }
}

pub fn is_window_visible(w: &WebviewWindow) -> bool {
    let Ok(raw) = w.hwnd() else {
        return false;
    };
    unsafe { IsWindowVisible(HWND(raw.0)).as_bool() }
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

/// Updates Z-order directly via Win32 without touching Tao's cached visibility flags.
pub fn set_always_on_top(w: &WebviewWindow, always_on_top: bool) -> AppResult<()> {
    let hwnd = HWND(w.hwnd().map_err(|e| e.to_string())?.0);
    let z = if always_on_top {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    unsafe {
        SetWindowPos(
            hwnd,
            Some(z),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .map_err(|e| e.to_string())?;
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
static EDGE_CATCH_HWND: AtomicIsize = AtomicIsize::new(0);
static EDGE_CATCH_REGISTERED: AtomicBool = AtomicBool::new(false);
static CAPTURE_EXCLUSION_SUPPORTED: AtomicBool = AtomicBool::new(true);

const EDGE_CATCH_TIMER_ID: usize = 1;
const WM_POINTERDOWN_MSG: u32 = 0x0246;

struct EdgeCatchState {
    app: AppHandle,
    generation: u64,
    scale: f64,
    hover_since: Option<std::time::Instant>,
}

fn edge_catch_class_name() -> Vec<u16> {
    "NoknokEdgeCatch\0".encode_utf16().collect()
}

unsafe fn open_from_edge_catch(hwnd: HWND, st: &mut EdgeCatchState) {
    let _ = KillTimer(Some(hwnd), EDGE_CATCH_TIMER_ID);
    st.hover_since = None;
    let gen = st.generation;
    // Restore pill region & clear folded state first; keep catch window visible only if recovery fails.
    if crate::windows::open_edge_from_catch_on_main(&st.app, gen) {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

unsafe extern "system" fn edge_catch_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if msg == WM_NCDESTROY {
        let _ = KillTimer(Some(hwnd), EDGE_CATCH_TIMER_ID);
        let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut EdgeCatchState;
        if !ptr.is_null() {
            drop(Box::from_raw(ptr));
        }
        EDGE_CATCH_HWND.store(0, Ordering::Release);
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EdgeCatchState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let st = &mut *ptr;
    match msg {
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_POINTERDOWN_MSG => {
            open_from_edge_catch(hwnd, st);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if st.hover_since.is_none() {
                st.hover_since = Some(std::time::Instant::now());
                let _ = SetTimer(Some(hwnd), EDGE_CATCH_TIMER_ID, 16, None);
                crate::windows::emit_edge_peek_on_main(&st.app, "peek", st.generation);
            }
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == EDGE_CATCH_TIMER_ID => {
            let mut r = RECT::default();
            let inside = GetWindowRect(hwnd, &mut r).is_ok()
                && cursor().is_some_and(|(cx, cy)| {
                    cx >= r.left && cx < r.right && cy >= r.top && cy < r.bottom
                });
            if !inside {
                let _ = KillTimer(Some(hwnd), EDGE_CATCH_TIMER_ID);
                if st.hover_since.take().is_some() {
                    crate::windows::emit_edge_peek_on_main(&st.app, "idle", st.generation);
                }
                return LRESULT(0);
            }
            if let Some(started) = st.hover_since {
                let s = if st.scale.is_finite() && st.scale > 0.0 {
                    st.scale
                } else {
                    1.0
                };
                let edge_w = (4.0 * s).round().max(3.0) as i32;
                let hard_edge =
                    cursor().is_some_and(|(cx, _)| cx >= r.right - edge_w && cx < r.right);
                let dwell = if hard_edge {
                    std::time::Duration::from_millis(35)
                } else {
                    std::time::Duration::from_millis(75)
                };
                if started.elapsed() >= dwell {
                    open_from_edge_catch(hwnd, st);
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Shows or updates the native 1/255-alpha Win32 hit-catch window directly over the slim
/// edge handle on the GUI thread, intercepting clicks/touches and hover without polling threads.
pub fn show_edge_catch_on_main(
    app: &AppHandle,
    rect: Rect,
    always_on_top: bool,
    pill_hwnd_raw: isize,
    generation: u64,
    scale: f64,
) -> bool {
    unsafe {
        let mut raw = EDGE_CATCH_HWND.load(Ordering::Acquire);
        if raw != 0 && !IsWindow(Some(HWND(raw as _))).as_bool() {
            EDGE_CATCH_HWND.store(0, Ordering::Release);
            raw = 0;
        }
        let hwnd = if raw != 0 {
            HWND(raw as _)
        } else {
            let class_name = edge_catch_class_name();
            if !EDGE_CATCH_REGISTERED.swap(true, Ordering::AcqRel) {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(edge_catch_proc),
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);
            }
            let ex_style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
            let Ok(created) = CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.w as i32,
                rect.h as i32,
                None,
                None,
                None,
                None,
            ) else {
                return false;
            };
            if created.0.is_null() {
                return false;
            }
            if SetLayeredWindowAttributes(created, COLORREF(0), 1, LWA_ALPHA).is_err() {
                let _ = DestroyWindow(created);
                return false;
            }
            let state_ptr = Box::into_raw(Box::new(EdgeCatchState {
                app: app.clone(),
                generation,
                scale,
                hover_since: None,
            }));
            SetWindowLongPtrW(created, GWLP_USERDATA, state_ptr as isize);
            EDGE_CATCH_HWND.store(created.0 as isize, Ordering::Release);
            created
        };

        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EdgeCatchState;
        if ptr.is_null() {
            return false;
        }
        let st = &mut *ptr;
        st.generation = generation;
        st.scale = scale;
        st.hover_since = None;
        let _ = KillTimer(Some(hwnd), EDGE_CATCH_TIMER_ID);

        let z_after = if always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let ok = SetWindowPos(
            hwnd,
            Some(z_after),
            rect.x,
            rect.y,
            rect.w as i32,
            rect.h as i32,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOCOPYBITS,
        )
        .is_ok();
        if !ok {
            return false;
        }
        if !always_on_top && pill_hwnd_raw != 0 {
            let pill_hwnd = HWND(pill_hwnd_raw as _);
            if IsWindow(Some(pill_hwnd)).as_bool() {
                // Keep the catch strip directly above the non-topmost pill without raising over other apps.
                let _ = SetWindowPos(
                    pill_hwnd,
                    Some(hwnd),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        IsWindowVisible(hwnd).as_bool()
    }
}

pub fn hide_edge_catch_on_main() {
    let raw = EDGE_CATCH_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            EDGE_CATCH_HWND.store(0, Ordering::Release);
            return;
        }
        let _ = KillTimer(Some(hwnd), EDGE_CATCH_TIMER_ID);
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EdgeCatchState;
        if !ptr.is_null() {
            (*ptr).hover_since = None;
        }
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

pub fn destroy_edge_catch_on_main() {
    let raw = EDGE_CATCH_HWND.swap(0, Ordering::AcqRel);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as _);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub fn capture_exclusion_supported() -> bool {
    CAPTURE_EXCLUSION_SUPPORTED.load(Ordering::Acquire)
}

pub fn set_pill_hwnd(hwnd: isize) {
    PILL_HWND.store(hwnd, Ordering::Release);
}

fn clear_pill_hwnd() {
    PILL_HWND.store(0, Ordering::Release);
}

pub fn pill_rect() -> Option<Rect> {
    let raw = PILL_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return None;
    }
    let hwnd = HWND(raw as _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        let w = (r.right - r.left).max(0) as u32;
        let h = (r.bottom - r.top).max(0) as u32;
        if w == 0 || h == 0 {
            return None;
        }
        Some(Rect {
            x: r.left,
            y: r.top,
            w,
            h,
        })
    }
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

pub fn protect(w: &WebviewWindow, passive: bool, exclude_capture: bool) -> AppResult<bool> {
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
        if !exclude_capture {
            return Ok(false);
        }
        if let Err(primary_err) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
            CAPTURE_EXCLUSION_SUPPORTED.store(false, Ordering::Release);
            log::warn!(
                "WDA_EXCLUDEFROMCAPTURE failed for '{}' ({primary_err}); continuing without capture exclusion",
                w.label()
            );
            return Ok(false);
        }
    }
    CAPTURE_EXCLUSION_SUPPORTED.store(true, Ordering::Release);
    Ok(true)
}

unsafe fn place_hwnd(hwnd: HWND, rect: Rect) -> AppResult<()> {
    // SWP_NOCOPYBITS prevents Win32 from blitting the previous client surface to the new
    // top-left corner when expanding a right-anchored transparent WebView2 window.
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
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
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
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

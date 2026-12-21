use nk_types::{AppResult, EdgeSide, Rect, WindowHit};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::{
    core::{BOOL, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Dwm::{
                DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAKED,
                DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            },
            Gdi::{
                BeginPaint, ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateRectRgn,
                DeleteDC, DeleteObject, EndPaint, GetDC, ReleaseDC, SelectObject, SetWindowRgn,
                AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
                DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, PAINTSTRUCT,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

const RELAYOUT_MSG: u32 = WM_APP + 1;
const TAB_TIMER_ID: usize = 1;
const WM_MOUSELEAVE_MSG: u32 = 0x02a3;
const EDGE_DWELL_MS: u32 = 200;

static PILL_DRAGGING: AtomicBool = AtomicBool::new(false);
static PILL_ALWAYS_ON_TOP: AtomicBool = AtomicBool::new(true);
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);
static POPOVER_HWND: AtomicIsize = AtomicIsize::new(0);
static POPOVER_ACTIVATABLE: AtomicBool = AtomicBool::new(false);
static SUPPRESS_POPOVER_BLUR: AtomicBool = AtomicBool::new(false);
static CAPTURE_EXCLUSION_SUPPORTED: AtomicBool = AtomicBool::new(true);
static EDGE_TAB_REGISTERED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragZOrder {
    Topmost,
    NotTopmostThenTop,
}

fn z_order_for_drag_start() -> DragZOrder {
    DragZOrder::Topmost
}

fn z_order_for_drag_end(always_on_top: bool) -> DragZOrder {
    if always_on_top {
        DragZOrder::Topmost
    } else {
        DragZOrder::NotTopmostThenTop
    }
}

fn enforce_drag_windowpos(dragging: bool, wp: &mut WINDOWPOS) {
    if dragging && (wp.flags.0 & SWP_HIDEWINDOW.0) == 0 {
        wp.hwndInsertAfter = HWND_TOPMOST;
        wp.flags &= !SWP_NOZORDER;
    }
}

unsafe fn apply_hwnd_z_order(hwnd: HWND, order: DragZOrder) -> AppResult<()> {
    match order {
        DragZOrder::Topmost => SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .map_err(|e| e.to_string()),
        DragZOrder::NotTopmostThenTop => {
            SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
            .map_err(|e| e.to_string())?;
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            Ok(())
        }
    }
}

pub fn pill_dragging() -> bool {
    PILL_DRAGGING.load(Ordering::Acquire)
}

pub fn pill_always_on_top() -> bool {
    PILL_ALWAYS_ON_TOP.load(Ordering::Acquire)
}

pub fn capture_exclusion_supported() -> bool {
    CAPTURE_EXCLUSION_SUPPORTED.load(Ordering::Acquire)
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

pub fn is_window_visible(w: &WebviewWindow) -> bool {
    let Ok(raw) = w.hwnd() else {
        return false;
    };
    unsafe { IsWindowVisible(HWND(raw.0)).as_bool() }
}

/// Disables Edge WebView2's native browser context menu, status bar, and zoom gestures on all
/// Noknok windows (and DevTools in release builds) so right-clicks can never inject browser
/// chrome or corrupt transparent surfaces.
pub fn harden_webview(w: &WebviewWindow) {
    let _ = w.with_webview(|wv| unsafe {
        if let Ok(core) = wv.controller().CoreWebView2() {
            if let Ok(settings) = core.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                #[cfg(not(debug_assertions))]
                {
                    let _ = settings.SetAreDevToolsEnabled(false);
                }
            }
        }
    });
}

fn hwnd_of(w: &WebviewWindow) -> AppResult<HWND> {
    Ok(HWND(w.hwnd().map_err(|e| e.to_string())?.0))
}

/// Updates Z-order directly via Win32 without mutating Tao's cached visibility flags.
pub fn set_always_on_top(w: &WebviewWindow, always_on_top: bool) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
    if w.label() == "pill" {
        PILL_ALWAYS_ON_TOP.store(always_on_top, Ordering::Release);
    }
    unsafe {
        apply_hwnd_z_order(
            hwnd,
            if always_on_top {
                DragZOrder::Topmost
            } else {
                DragZOrder::NotTopmostThenTop
            },
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShowStep {
    /// `HWND_NOTOPMOST`, without showing yet.
    DropTopmost,
    /// `HWND_TOPMOST` and `SWP_SHOWWINDOW`.
    ShowTopmost,
    /// `HWND_TOP` and `SWP_SHOWWINDOW`.
    ShowOnTop,
}

/// How a passive window is put on screen. One that is not kept on top first drops a topmost
/// flag it may still carry (set while it was hidden, or inherited from its owner): `HWND_TOP`
/// only raises a window inside its own band, so a topmost one would stay above every other app.
fn show_steps(always_on_top: bool) -> &'static [ShowStep] {
    if always_on_top {
        &[ShowStep::ShowTopmost]
    } else {
        &[ShowStep::DropTopmost, ShowStep::ShowOnTop]
    }
}

/// Shows a passive overlay window in place, without activating it. For `pill` and `popover` this
/// honors `PILL_ALWAYS_ON_TOP`; capture overlays (`select-*`, `frame-*`, `hud-*`) always stay
/// topmost. The WebView2 controller is left alone so the first visible frame never flashes.
pub fn show_passive(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
    let stay = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    let topmost = if matches!(w.label(), "pill" | "popover") {
        PILL_ALWAYS_ON_TOP.load(Ordering::Acquire)
    } else {
        true
    };
    for step in show_steps(topmost) {
        let (after, flags) = match step {
            ShowStep::DropTopmost => (HWND_NOTOPMOST, stay),
            ShowStep::ShowTopmost => (HWND_TOPMOST, stay | SWP_SHOWWINDOW),
            ShowStep::ShowOnTop => (HWND_TOP, stay | SWP_SHOWWINDOW),
        };
        let done = unsafe { SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, flags) };
        if *step != ShowStep::DropTopmost {
            done.map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn hide_window(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        if !IsWindow(Some(hwnd)).as_bool() || IsWindowVisible(hwnd).as_bool() {
            return Err("작업 처리 실패".into());
        }
    }
    Ok(())
}

pub fn flush_hidden() {
    if let Err(e) = unsafe { DwmFlush() } {
        log::warn!("DwmFlush after hide failed ({e})");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Limits what is drawn and what takes clicks to `region` (client coordinates). The popover
/// window keeps one fixed size; only this region follows its content, so a card that grows or
/// shrinks never moves or resizes a visible WebView2 window. `None` removes the limit.
pub fn set_window_region(w: &WebviewWindow, region: Option<Rect>) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
    unsafe {
        let Some(region) = region else {
            SetWindowRgn(hwnd, None, true);
            return Ok(());
        };
        let (dx, dy) = match (window_rect(hwnd), client_rect_screen(hwnd)) {
            (Some(outer), Some(client)) => (client.x - outer.x, client.y - outer.y),
            _ => (0, 0),
        };
        let left = region.x.saturating_add(dx);
        let top = region.y.saturating_add(dy);
        let handle = CreateRectRgn(
            left,
            top,
            left.saturating_add_unsigned(region.w),
            top.saturating_add_unsigned(region.h),
        );
        if handle.is_invalid() {
            return Err("작업 처리 실패".into());
        }
        // On success the system owns the region handle.
        if SetWindowRgn(hwnd, Some(handle), IsWindowVisible(hwnd).as_bool()) == 0 {
            let _ = DeleteObject(handle.into());
            return Err("작업 처리 실패".into());
        }
    }
    Ok(())
}

pub fn cursor() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p).ok()?;
    }
    Some((p.x, p.y))
}

pub fn cursor_in(rect: Rect) -> bool {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point).is_ok() && contains(rect, point.x, point.y) }
}

pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn is_foreground(w: &WebviewWindow) -> bool {
    hwnd_of(w).is_ok_and(|hwnd| unsafe { GetForegroundWindow() == hwnd })
}

/// Gives keyboard focus back to `previous` if `w` still owns it (after a native popup menu or a
/// focused popover closes), so a passive overlay never keeps the keyboard.
pub fn restore_foreground(w: &WebviewWindow, previous: isize) {
    let Ok(hwnd) = hwnd_of(w) else {
        return;
    };
    let previous = HWND(previous as _);
    unsafe {
        if GetForegroundWindow() == hwnd
            && previous != hwnd
            && !previous.is_invalid()
            && IsWindow(Some(previous)).as_bool()
            && IsWindowVisible(previous).as_bool()
        {
            let _ = SetForegroundWindow(previous);
        }
    }
}

/// The answer to asking for the foreground: the window to give it back to later (0 when the
/// popover already had it), or `None` when the popover is not the foreground window afterwards.
fn focus_outcome(foreground: isize, popover: isize, previous: isize) -> Option<isize> {
    (foreground == popover).then_some(if previous == popover { 0 } else { previous })
}

/// Lets the popover take keyboard focus (Esc, arrow keys, inputs, and closing on an outside
/// click). Returns the window that had focus before, or `None` when Windows refused.
pub fn focus_popover(w: &WebviewWindow) -> AppResult<Option<isize>> {
    let hwnd = hwnd_of(w)?;
    unsafe {
        let previous = GetForegroundWindow();
        POPOVER_ACTIVATABLE.store(true, Ordering::Release);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_NOACTIVATE.0 as isize));
        let _ = SetForegroundWindow(hwnd);
        let taken = focus_outcome(
            GetForegroundWindow().0 as isize,
            hwnd.0 as isize,
            previous.0 as isize,
        );
        if taken.is_none() {
            POPOVER_ACTIVATABLE.store(false, Ordering::Release);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
        }
        Ok(taken)
    }
}

/// While one of these is alive, the popover losing activation is our own doing (its window is
/// hidden to be shown somewhere else) and is not reported as the user leaving it.
pub struct OwnPopoverBlur {
    before: bool,
}

pub fn suppress_popover_blur() -> OwnPopoverBlur {
    OwnPopoverBlur {
        before: SUPPRESS_POPOVER_BLUR.swap(true, Ordering::AcqRel),
    }
}

impl Drop for OwnPopoverBlur {
    fn drop(&mut self) {
        SUPPRESS_POPOVER_BLUR.store(self.before, Ordering::Release);
    }
}

/// The popover was deactivated and the app has to hear about it.
fn reports_blur(msg: u32, wp: usize, suppressed: bool) -> bool {
    msg == WM_ACTIVATE && (wp & 0xffff) as u32 == WA_INACTIVE && !suppressed
}

/// Makes the popover passive again. With `previous`, focus returns there if the popover still
/// has it.
pub fn blur_popover(w: &WebviewWindow, previous: Option<isize>) {
    let Ok(hwnd) = hwnd_of(w) else {
        return;
    };
    POPOVER_ACTIVATABLE.store(false, Ordering::Release);
    if let Some(previous) = previous {
        restore_foreground(w, previous);
    }
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
    }
}

/// Applies Windows 11 DWM rounded corners and dark immersive frame attribute to frameless panels
/// (`settings` and `trim`; gracefully ignored on Windows 10 builds that lack the attribute).
pub fn style_settings_window(w: &WebviewWindow, dark: bool) {
    let Ok(raw) = w.hwnd() else {
        return;
    };
    let hwnd = HWND(raw.0);
    unsafe {
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corner).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        let dark_mode = BOOL::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            std::ptr::from_ref(&dark_mode).cast(),
            std::mem::size_of_val(&dark_mode) as u32,
        );
    }
}

unsafe fn make_passive(hwnd: HWND) {
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    SetWindowLongPtrW(
        hwnd,
        GWL_EXSTYLE,
        style | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize,
    );
    let _ = SetWindowPos(
        hwnd,
        None,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    );
}

pub fn protect(w: &WebviewWindow, passive: bool, exclude_capture: bool) -> AppResult<bool> {
    let hwnd = hwnd_of(w)?;
    unsafe {
        if passive {
            make_passive(hwnd);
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

/// Must run on the GUI thread that owns `w`.
pub fn install_passive_subclass(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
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
    let hwnd = hwnd_of(w)?;
    PILL_HWND.store(hwnd.0 as isize, Ordering::Release);
    let ptr = Box::into_raw(Box::new(w.app_handle().clone()));
    unsafe {
        make_passive(hwnd);
        if !SetWindowSubclass(hwnd, Some(pill_proc), 1, ptr as usize).as_bool() {
            drop(Box::from_raw(ptr));
            return Err("알약 위치 저장 초기화 실패".into());
        }
    }
    Ok(())
}

/// The popover is a passive tool window like the pill bar. It only takes focus between
/// `focus_popover` and `blur_popover`.
pub fn install_popover(w: &WebviewWindow) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
    POPOVER_HWND.store(hwnd.0 as isize, Ordering::Release);
    let ptr = Box::into_raw(Box::new(w.app_handle().clone()));
    unsafe {
        make_passive(hwnd);
        if !SetWindowSubclass(hwnd, Some(popover_proc), 1, ptr as usize).as_bool() {
            POPOVER_HWND.store(0, Ordering::Release);
            drop(Box::from_raw(ptr));
            return Err("패널 창 초기화 실패".into());
        }
    }
    Ok(())
}

unsafe extern "system" fn popover_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        let activate = POPOVER_ACTIVATABLE.load(Ordering::Acquire);
        return LRESULT(if activate { MA_ACTIVATE } else { MA_NOACTIVATE } as isize);
    }
    if matches!(msg, WM_CONTEXTMENU | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP) {
        return LRESULT(0);
    }
    if reports_blur(msg, wp.0, SUPPRESS_POPOVER_BLUR.load(Ordering::Acquire)) {
        let app = (&*(data as *const AppHandle)).clone();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || crate::windows::popover_blurred(&handle));
    } else if msg == WM_NCDESTROY {
        POPOVER_ACTIVATABLE.store(false, Ordering::Release);
        POPOVER_HWND.store(0, Ordering::Release);
        let _ = RemoveWindowSubclass(hwnd, Some(popover_proc), id);
        drop(Box::from_raw(data as *mut AppHandle));
    }
    DefSubclassProc(hwnd, msg, wp, lp)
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
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if matches!(msg, WM_CONTEXTMENU | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP) {
        return LRESULT(0);
    }
    if msg == WM_NCLBUTTONDOWN && wp.0 == HTCAPTION as usize {
        // Promote the passive pill strictly above every window BEFORE the modal move loop
        // starts so dragging never slides behind other applications.
        let _ = apply_hwnd_z_order(hwnd, z_order_for_drag_start());
        let result = DefSubclassProc(hwnd, msg, wp, lp);
        if !PILL_DRAGGING.load(Ordering::Acquire) && !PILL_ALWAYS_ON_TOP.load(Ordering::Acquire) {
            let _ = apply_hwnd_z_order(hwnd, DragZOrder::NotTopmostThenTop);
        }
        return result;
    }
    if msg == WM_WINDOWPOSCHANGING {
        if PILL_DRAGGING.load(Ordering::Acquire) {
            let wp_ptr = lp.0 as *mut WINDOWPOS;
            if !wp_ptr.is_null() {
                enforce_drag_windowpos(true, &mut *wp_ptr);
            }
        }
        return DefSubclassProc(hwnd, msg, wp, lp);
    }
    if msg == WM_ENTERSIZEMOVE {
        PILL_DRAGGING.store(true, Ordering::Release);
        let _ = apply_hwnd_z_order(hwnd, z_order_for_drag_start());
        let app = (&*(data as *const AppHandle)).clone();
        crate::windows::drag_started(&app);
    } else if matches!(
        msg,
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED | WM_THEMECHANGED
    ) {
        let app = (&*(data as *const AppHandle)).clone();
        let result = DefSubclassProc(hwnd, msg, wp, lp);
        let shell = app.state::<crate::state::Shell>();
        if matches!(msg, WM_DISPLAYCHANGE | WM_DPICHANGED) {
            let mut s = shell.session.lock();
            s.view.display_epoch = s.view.display_epoch.wrapping_add(1);
        }
        shell.relayout_dirty.store(true, Ordering::Release);
        shell.monitors_dirty.store(true, Ordering::Release);
        if !shell.display_relayout.swap(true, Ordering::AcqRel)
            && PostMessageW(Some(hwnd), RELAYOUT_MSG, WPARAM(0), LPARAM(0)).is_err()
        {
            shell.display_relayout.store(false, Ordering::Release);
        }
        return result;
    } else if msg == RELAYOUT_MSG {
        let app = (&*(data as *const AppHandle)).clone();
        app.state::<crate::state::Shell>()
            .display_relayout
            .store(false, Ordering::Release);
        if !pill_dragging() {
            crate::windows::run_display_relayout(&app);
        }
        return LRESULT(0);
    } else if msg == WM_EXITSIZEMOVE {
        let result = DefSubclassProc(hwnd, msg, wp, lp);
        PILL_DRAGGING.store(false, Ordering::Release);
        let _ = apply_hwnd_z_order(
            hwnd,
            z_order_for_drag_end(PILL_ALWAYS_ON_TOP.load(Ordering::Acquire)),
        );
        let app = (&*(data as *const AppHandle)).clone();
        crate::windows::drag_finished(&app);
        return result;
    } else if msg == WM_NCDESTROY {
        PILL_DRAGGING.store(false, Ordering::Release);
        PILL_HWND.store(0, Ordering::Release);
        destroy_edge_tab_on_main();
        let _ = RemoveWindowSubclass(hwnd, Some(pill_proc), id);
        drop(Box::from_raw(data as *mut AppHandle));
    }
    DefSubclassProc(hwnd, msg, wp, lp)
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
        let matches_raw = |raw: isize| {
            if raw == 0 {
                return false;
            }
            let h = HWND(raw as _);
            fg == h || GetAncestor(fg, GA_ROOT) == h
        };
        let pill_raw = PILL_HWND.load(Ordering::Acquire);
        let popover_raw = POPOVER_HWND.load(Ordering::Acquire);
        if matches_raw(pill_raw) || matches_raw(popover_raw) {
            let prev = crate::windows::popover_previous_foreground(app);
            if prev != 0 {
                let prev_hwnd = HWND(prev as _);
                if IsWindow(Some(prev_hwnd)).as_bool() && !is_own_window(prev_hwnd) {
                    return prev;
                }
            }
            return 0;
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

fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut r).ok()?;
    }
    Some(Rect {
        x: r.left,
        y: r.top,
        w: (r.right - r.left).max(0) as u32,
        h: (r.bottom - r.top).max(0) as u32,
    })
}

pub fn client_rect_screen(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let mut p = POINT::default();
    unsafe {
        GetClientRect(hwnd, &mut r).ok()?;
        if !ClientToScreen(hwnd, &mut p).as_bool() {
            return None;
        }
    }
    Some(Rect {
        x: p.x,
        y: p.y,
        w: (r.right - r.left).max(0) as u32,
        h: (r.bottom - r.top).max(0) as u32,
    })
}

fn corrected_outer(o: Rect, c: Rect, target: Rect) -> Rect {
    let pos = |v: i32, wanted: i32, actual: i32| {
        (i64::from(v) + i64::from(wanted) - i64::from(actual))
            .clamp(i32::MIN as i64, i32::MAX as i64) as i32
    };
    let dim = |v: u32, wanted: u32, actual: u32| {
        (i64::from(v) + i64::from(wanted) - i64::from(actual)).clamp(1, i32::MAX as i64) as u32
    };
    Rect {
        x: pos(o.x, target.x, c.x),
        y: pos(o.y, target.y, c.y),
        w: dim(o.w, target.w, c.w),
        h: dim(o.h, target.h, c.h),
    }
}

unsafe fn place_hwnd(hwnd: HWND, rect: Rect) -> AppResult<()> {
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    if let Some(old) = window_rect(hwnd) {
        if old == rect {
            return Ok(());
        }
        if (old.w, old.h) == (rect.w, rect.h) {
            flags |= SWP_NOSIZE;
        }
    }
    SetWindowPos(
        hwnd,
        None,
        rect.x,
        rect.y,
        rect.w as i32,
        rect.h as i32,
        flags,
    )
    .map_err(|e| e.to_string())
}

pub fn prepare_hidden_selection(w: &WebviewWindow) -> AppResult<()> {
    hide_window(w)?;
    let hwnd = w.hwnd().map_err(|e| e.to_string())?;
    // SW_RESTORE would expose a reused window before the layout is registered.
    if unsafe { IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() } {
        return Err("화면 구성이 바뀌어 다시 선택해 주세요".into());
    }
    Ok(())
}

/// Positions `hwnd` so its client area matches `target` to the physical pixel, compensating for
/// non-client frame offsets or mixed-DPI transitions without flashing a hidden window visible.
pub fn place_client_rect(hwnd: HWND, target: Rect) -> AppResult<()> {
    unsafe {
        if IsWindowVisible(hwnd).as_bool() && (IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool())
        {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if client_rect_screen(hwnd) == Some(target) {
            return Ok(());
        }
        place_hwnd(hwnd, target)?;
        for _ in 0..2 {
            let client = client_rect_screen(hwnd).ok_or("작업 처리 실패")?;
            if client == target {
                return Ok(());
            }
            let outer = window_rect(hwnd).ok_or("작업 처리 실패")?;
            place_hwnd(hwnd, corrected_outer(outer, client, target))?;
        }
    }
    if client_rect_screen(hwnd) != Some(target) {
        return Err("화면 구성이 바뀌어 다시 선택해 주세요".into());
    }
    Ok(())
}

pub fn place(w: &WebviewWindow, rect: Rect) -> AppResult<()> {
    let hwnd = hwnd_of(w)?;
    unsafe {
        place_hwnd(hwnd, rect)?;
        if window_rect(hwnd) != Some(rect) {
            place_hwnd(hwnd, rect)?;
        }
        Ok(())
    }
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

// ---------- Native Win32 Layered Edge Tab (NoknokEdgeTab) ----------

/// Where the edge tab stands. `wall` is the screen edge it is flush with: the x of the monitor's
/// left or right work-area edge, or the y of its top edge. `start` and `length` are its extent
/// along that edge (top and height of a side tab, left and width of a top tab). It reaches 10px
/// into the screen, 14px while hovered, and never further than `max_depth`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabGeometry {
    pub side: EdgeSide,
    pub wall: i32,
    pub start: i32,
    pub length: u32,
    pub max_depth: u32,
    pub scale: f64,
    pub dark: bool,
    pub hover_open: bool,
}

/// The tab's rectangle on screen. It never leaves its wall: hovering only makes it reach further
/// into the screen (left from the right edge, right from the left edge, down from the top edge).
fn tab_rect(g: &TabGeometry, hover: bool) -> Rect {
    let depth =
        (((if hover { 14. } else { 10. }) * g.scale).round() as u32).clamp(1, g.max_depth.max(1));
    let length = g.length.max(1);
    match g.side {
        EdgeSide::Right => Rect {
            x: g.wall.saturating_sub_unsigned(depth),
            y: g.start,
            w: depth,
            h: length,
        },
        EdgeSide::Left => Rect {
            x: g.wall,
            y: g.start,
            w: depth,
            h: length,
        },
        EdgeSide::Top => Rect {
            x: g.start,
            y: g.wall,
            w: length,
            h: depth,
        },
    }
}

#[derive(Clone)]
struct EdgeTab {
    hwnd: HWND,
    app: AppHandle,
    geometry: TabGeometry,
    hover: Option<(POINT, std::time::Instant)>,
}

// Only accessed on the GUI thread. Never call Win32 while borrowing this cell.
thread_local! {
    static TAB: std::cell::RefCell<Option<EdgeTab>> = const { std::cell::RefCell::new(None) };
}

fn tab_snapshot() -> Option<EdgeTab> {
    TAB.with(|t| t.borrow().clone())
}

#[derive(Default)]
struct TabDib {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}

impl Drop for TabDib {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_invalid() {
                let _ = SelectObject(self.memory, self.old);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            if !self.screen.is_invalid() {
                let _ = ReleaseDC(None, self.screen);
            }
        }
    }
}

// 4x4 supersampled premultiplied BGRA pixel of the edge tab in Noknok's warm-stone + vermilion
// palette. The side on the monitor bezel stays crisp and borderless; the two inward corners are
// rounded. Left mirrors Right; Top lies flat (rounded at the bottom with a horizontal grip).
fn tab_pixel(x: u32, y: u32, size: (u32, u32), g: &TabGeometry, hover: bool) -> u32 {
    let (scale, dark) = (g.scale, g.dark);
    let (width, height) = match g.side {
        EdgeSide::Top => (size.1 as f64 / scale, size.0 as f64 / scale),
        EdgeSide::Left | EdgeSide::Right => (size.0 as f64 / scale, size.1 as f64 / scale),
    };
    let radius = 10.0_f64.min(width).min(height * 0.5);
    let grip = match (dark, hover) {
        (true, true) => [255, 92, 82, 255],    // Noknok dark vermilion
        (false, true) => [201, 42, 42, 255],   // Noknok light vermilion
        (true, false) => [211, 206, 200, 255], // Noknok dark warm-stone muted
        (false, false) => [89, 84, 78, 255],   // Noknok light warm-stone muted
    };
    let mut sum = [0u32; 4];
    for sy in 0..4 {
        for sx in 0..4 {
            let sample_x = (x as f64 + (sx as f64 + 0.5) / 4.) / scale;
            let sample_y = (y as f64 + (sy as f64 + 0.5) / 4.) / scale;
            let (px, along) = match g.side {
                EdgeSide::Right => (sample_x, sample_y),
                EdgeSide::Left => (width - sample_x, sample_y),
                EdgeSide::Top => (width - sample_y, sample_x),
            };
            let py = (along - height / 2.).abs();
            let dy = (py - (height / 2. - radius)).max(0.);
            let depth = radius - (radius - px).max(0.).hypot(dy);
            if depth <= 0. {
                continue;
            }
            let half = if hover { 11.5 } else { 8.5 };
            let cx = width * 0.52;
            let [r, g, b, a] = if (px - cx).hypot((py - half + 1.35).max(0.)) <= 1.35 {
                grip
            } else if depth < 1. {
                if dark {
                    [102, 99, 94, 230]
                } else {
                    [164, 159, 152, 220]
                }
            } else if dark {
                if hover {
                    [52, 50, 48, 248]
                } else {
                    [41, 40, 39, 246]
                }
            } else if hover {
                [243, 240, 235, 248]
            } else {
                [251, 250, 248, 246]
            };
            sum[0] += b * a;
            sum[1] += g * a;
            sum[2] += r * a;
            sum[3] += a * 255;
        }
    }
    u32::from_le_bytes(sum.map(|v| ((v + 2040) / 4080) as u8))
}

unsafe fn draw_tab(tab: &EdgeTab) -> AppResult<()> {
    let g = tab.geometry;
    let hover = tab.hover.is_some();
    let rect = tab_rect(&g, hover);
    let (width, height) = (rect.w, rect.h);
    let mut dib = TabDib {
        screen: GetDC(None),
        ..Default::default()
    };
    if dib.screen.is_invalid() {
        return Err("작업 처리 실패".into());
    }
    dib.memory = CreateCompatibleDC(Some(dib.screen));
    if dib.memory.is_invalid() {
        return Err("작업 처리 실패".into());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    dib.bitmap = CreateDIBSection(Some(dib.screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        .map_err(|e| e.to_string())?;
    if bits.is_null() {
        return Err("작업 처리 실패".into());
    }
    dib.old = SelectObject(dib.memory, dib.bitmap.into());
    if dib.old.is_invalid() {
        return Err("작업 처리 실패".into());
    }
    let pixels =
        std::slice::from_raw_parts_mut(bits.cast::<u32>(), width as usize * height as usize);
    for y in 0..height {
        for x in 0..width {
            pixels[(y * width + x) as usize] = tab_pixel(x, y, (width, height), &g, hover);
        }
    }
    let dst = POINT {
        x: rect.x,
        y: rect.y,
    };
    let size = SIZE {
        cx: width as i32,
        cy: height as i32,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    UpdateLayeredWindow(
        tab.hwnd,
        Some(dib.screen),
        Some(&dst),
        Some(&size),
        Some(dib.memory),
        Some(&POINT::default()),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    )
    .map_err(|e| e.to_string())
}

fn moved_far(origin: POINT, p: POINT, scale: f64) -> bool {
    (p.x as f64 - origin.x as f64).hypot(p.y as f64 - origin.y as f64) > 4. * scale.max(1.0)
}

unsafe fn tab_hover(tab: &mut EdgeTab, point: Option<POINT>) {
    let changed = tab.hover.is_some() != point.is_some();
    tab.hover = point.map(|p| (p, std::time::Instant::now()));
    TAB.with(|cell| {
        if let Some(current) = cell.borrow_mut().as_mut() {
            current.hover = tab.hover;
        }
    });
    let _ = KillTimer(Some(tab.hwnd), TAB_TIMER_ID);
    if point.is_some() {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: tab.hwnd,
            dwHoverTime: 0,
        };
        if TrackMouseEvent(&mut track).is_ok() && tab.geometry.hover_open {
            let _ = SetTimer(Some(tab.hwnd), TAB_TIMER_ID, EDGE_DWELL_MS, None);
        }
    }
    if changed {
        if let Err(e) = draw_tab(tab) {
            log::warn!("edge tab paint: {e}");
            crate::windows::open_edge_tab(&tab.app);
        }
    }
}

unsafe extern "system" fn edge_tab_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if matches!(msg, WM_CONTEXTMENU | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP) {
        return LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        let _ = KillTimer(Some(hwnd), TAB_TIMER_ID);
        TAB.with(|t| {
            t.borrow_mut().take();
        });
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    if msg == WM_PAINT {
        let mut paint = PAINTSTRUCT::default();
        let _ = BeginPaint(hwnd, &mut paint);
        let _ = EndPaint(hwnd, &paint);
        return LRESULT(0);
    }
    let Some(mut tab) = tab_snapshot().filter(|t| t.hwnd == hwnd) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_POINTERDOWN => {
            let _ = KillTimer(Some(hwnd), TAB_TIMER_ID);
            crate::windows::open_edge_tab(&tab.app);
        }
        WM_MOUSEMOVE | WM_TIMER if msg == WM_MOUSEMOVE || wp.0 == TAB_TIMER_ID => {
            let mut point = POINT::default();
            if !IsWindowVisible(hwnd).as_bool() {
                return LRESULT(0);
            }
            if GetCursorPos(&mut point).is_err() || WindowFromPoint(point) != hwnd {
                tab_hover(&mut tab, None);
            } else if let Some((origin, start)) = tab.hover {
                if moved_far(origin, point, tab.geometry.scale) {
                    tab_hover(&mut tab, Some(point));
                } else if msg == WM_TIMER
                    && tab.geometry.hover_open
                    && start.elapsed() >= std::time::Duration::from_millis(u64::from(EDGE_DWELL_MS))
                {
                    let _ = KillTimer(Some(hwnd), TAB_TIMER_ID);
                    crate::windows::open_edge_tab(&tab.app);
                }
            } else if msg == WM_MOUSEMOVE {
                tab_hover(&mut tab, Some(point));
            }
        }
        WM_MOUSELEAVE_MSG if IsWindowVisible(hwnd).as_bool() => tab_hover(&mut tab, None),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

pub fn show_edge_tab_on_main(app: &AppHandle, geometry: TabGeometry, top: bool) -> AppResult<()> {
    // Never leave a partially drawn native window behind on failure.
    prepare_edge_tab(app, geometry, top).inspect_err(|_| destroy_edge_tab_on_main())
}

fn prepare_edge_tab(app: &AppHandle, geometry: TabGeometry, top: bool) -> AppResult<()> {
    unsafe {
        let hwnd = if let Some(tab) = tab_snapshot() {
            tab.hwnd
        } else {
            let name = windows::core::w!("NoknokEdgeTab");
            let at = tab_rect(&geometry, false);
            let pill = HWND(PILL_HWND.load(Ordering::Acquire) as _);
            let instance = HINSTANCE(GetWindowLongPtrW(pill, GWLP_HINSTANCE) as _);
            if !EDGE_TAB_REGISTERED.load(Ordering::Acquire) {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(edge_tab_proc),
                    hInstance: instance,
                    lpszClassName: name,
                    hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                    ..Default::default()
                };
                if RegisterClassW(&wc) == 0 {
                    return Err(windows::core::Error::from_thread().to_string());
                }
                EDGE_TAB_REGISTERED.store(true, Ordering::Release);
            }
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                name,
                PCWSTR::null(),
                WS_POPUP,
                at.x,
                at.y,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(|e| e.to_string())?
        };
        let _ = KillTimer(Some(hwnd), TAB_TIMER_ID);
        let tab = EdgeTab {
            app: app.clone(),
            hwnd,
            geometry,
            hover: None,
        };
        TAB.with(|cell| *cell.borrow_mut() = Some(tab.clone()));
        draw_tab(&tab)?;
        let z = if top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        SetWindowPos(
            hwnd,
            Some(z),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        )
        .map_err(|e| e.to_string())?;
        if !top {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return Err("작업 처리 실패".into());
        }
        Ok(())
    }
}

pub fn hide_edge_tab_on_main() -> AppResult<()> {
    if let Some(tab) = tab_snapshot() {
        unsafe {
            let _ = KillTimer(Some(tab.hwnd), TAB_TIMER_ID);
            let _ = ShowWindow(tab.hwnd, SW_HIDE);
            if IsWindowVisible(tab.hwnd).as_bool() {
                return Err("작업 처리 실패".into());
            }
        }
    }
    Ok(())
}

pub fn destroy_edge_tab_on_main() {
    if let Some(tab) = tab_snapshot() {
        unsafe {
            let _ = KillTimer(Some(tab.hwnd), TAB_TIMER_ID);
            let _ = DestroyWindow(tab.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compensate_non_client_offset_and_mixed_dpi_resize() {
        let target = Rect {
            x: -1920,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let outer = Rect {
            x: -1928,
            y: -8,
            w: 1936,
            h: 1096,
        };
        assert_eq!(corrected_outer(outer, target, target), outer);
        let client = Rect {
            x: -1912,
            y: 8,
            w: 1904,
            h: 1064,
        };
        assert_eq!(corrected_outer(target, client, target), outer);
    }

    fn tab(side: EdgeSide, wall: i32, start: i32, length: u32) -> TabGeometry {
        TabGeometry {
            side,
            wall,
            start,
            length,
            max_depth: 1920,
            scale: 1.0,
            dark: false,
            hover_open: true,
        }
    }

    #[test]
    fn tab_uses_premultiplied_alpha_for_dark_light_and_hover_on_all_sides() {
        for dark in [true, false] {
            for hover in [true, false] {
                let g = TabGeometry {
                    dark,
                    ..tab(EdgeSide::Right, 1920, 0, 46)
                };
                assert_eq!(tab_pixel(0, 0, (10, 46), &g, hover), 0);
                let [b, gr, r, a] = tab_pixel(9, 23, (10, 46), &g, hover).to_le_bytes();
                assert!(a >= 240);
                assert!(r <= a && gr <= a && b <= a);
                for side in [EdgeSide::Right, EdgeSide::Left, EdgeSide::Top] {
                    let g = TabGeometry { side, ..g };
                    let size = if side == EdgeSide::Top {
                        (46, 10)
                    } else {
                        (10, 46)
                    };
                    for y in 0..size.1 {
                        for x in 0..size.0 {
                            let [b, gr, r, a] = tab_pixel(x, y, size, &g, hover).to_le_bytes();
                            assert!(r <= a && gr <= a && b <= a);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn tab_stays_on_its_wall_on_all_three_sides_and_only_grows_into_the_screen() {
        let right = tab(EdgeSide::Right, 1920, 900, 42);
        assert_eq!(
            tab_rect(&right, false),
            Rect {
                x: 1910,
                y: 900,
                w: 10,
                h: 42
            }
        );
        assert_eq!(
            tab_rect(&right, true),
            Rect {
                x: 1906,
                y: 900,
                w: 14,
                h: 42
            }
        );

        let left = tab(EdgeSide::Left, -1920, 300, 42);
        assert_eq!(
            tab_rect(&left, false),
            Rect {
                x: -1920,
                y: 300,
                w: 10,
                h: 42
            }
        );
        assert_eq!(
            tab_rect(&left, true),
            Rect {
                x: -1920,
                y: 300,
                w: 14,
                h: 42
            }
        );

        let top = tab(EdgeSide::Top, 0, 800, 48);
        assert_eq!(
            tab_rect(&top, false),
            Rect {
                x: 800,
                y: 0,
                w: 48,
                h: 10
            }
        );
        assert_eq!(
            tab_rect(&top, true),
            Rect {
                x: 800,
                y: 0,
                w: 48,
                h: 14
            }
        );

        for side in [EdgeSide::Left, EdgeSide::Right, EdgeSide::Top] {
            let g = TabGeometry {
                scale: 1.5,
                ..tab(side, 0, 0, 63)
            };
            let (rest, hover) = (tab_rect(&g, false), tab_rect(&g, true));
            let depth = |r: Rect| if side == EdgeSide::Top { r.h } else { r.w };
            let along = |r: Rect| if side == EdgeSide::Top { r.w } else { r.h };
            assert_eq!((depth(rest), depth(hover)), (15, 21));
            assert_eq!((along(rest), along(hover)), (63, 63));
        }

        let thin = TabGeometry {
            max_depth: 6,
            length: 0,
            ..right
        };
        assert_eq!((tab_rect(&thin, true).w, tab_rect(&thin, true).h), (6, 1));
    }

    #[test]
    fn tab_is_rounded_towards_the_screen_and_crisp_on_its_wall_on_every_side() {
        let alpha = |g: &TabGeometry, x: u32, y: u32, size: (u32, u32)| {
            tab_pixel(x, y, size, g, false).to_le_bytes()[3]
        };
        let right = tab(EdgeSide::Right, 1920, 0, 46);
        assert_eq!(alpha(&right, 0, 0, (10, 46)), 0);
        assert_eq!(alpha(&right, 0, 45, (10, 46)), 0);
        assert!(alpha(&right, 9, 0, (10, 46)) > 0);
        assert!(alpha(&right, 9, 23, (10, 46)) >= 240);

        let left = tab(EdgeSide::Left, 0, 0, 46);
        assert_eq!(alpha(&left, 9, 0, (10, 46)), 0);
        assert_eq!(alpha(&left, 9, 45, (10, 46)), 0);
        assert!(alpha(&left, 0, 0, (10, 46)) > 0);
        assert!(alpha(&left, 0, 23, (10, 46)) >= 240);
        for y in 0..46 {
            for x in 0..10 {
                let (l, r) = (
                    alpha(&left, x, y, (10, 46)),
                    alpha(&right, 9 - x, y, (10, 46)),
                );
                assert!(l.abs_diff(r) <= 16, "({x}, {y}): left {l}, right {r}");
            }
        }

        let top = tab(EdgeSide::Top, 0, 0, 48);
        assert_eq!(alpha(&top, 0, 9, (48, 10)), 0);
        assert_eq!(alpha(&top, 47, 9, (48, 10)), 0);
        assert!(alpha(&top, 0, 0, (48, 10)) > 0);
        assert!(alpha(&top, 47, 0, (48, 10)) > 0);
        assert!(alpha(&top, 24, 0, (48, 10)) >= 240);
        assert!(alpha(&top, 24, 9, (48, 10)) > 0);

        let grip = |g: &TabGeometry, x: u32, y: u32, size: (u32, u32)| {
            let [b, gr, r, _] = tab_pixel(x, y, size, g, false).to_le_bytes();
            r < 160 && gr < 160 && b < 160
        };
        assert!(grip(&right, 5, 23, (10, 46)) && grip(&right, 5, 16, (10, 46)));
        assert!(!grip(&right, 2, 23, (10, 46)) && !grip(&right, 5, 6, (10, 46)));
        assert!(grip(&left, 4, 23, (10, 46)) && grip(&left, 4, 30, (10, 46)));
        assert!(
            grip(&top, 24, 4, (48, 10))
                && grip(&top, 17, 4, (48, 10))
                && grip(&top, 30, 4, (48, 10))
        );
        assert!(!grip(&top, 24, 8, (48, 10)) && !grip(&top, 6, 4, (48, 10)));
    }

    #[test]
    fn tab_moved_far_scales_threshold_by_dpi() {
        let origin = POINT { x: -15, y: 50 };
        assert!(!moved_far(origin, POINT { x: -10, y: 50 }, 1.25));
        assert!(moved_far(origin, POINT { x: -9, y: 50 }, 1.25));
        assert!(!moved_far(origin, POINT { x: -11, y: 50 }, 0.5));
        assert!(moved_far(origin, POINT { x: -10, y: 50 }, 0.5));
    }

    #[test]
    fn a_window_that_is_not_kept_on_top_drops_a_stale_topmost_flag_before_it_is_shown() {
        assert_eq!(show_steps(true), [ShowStep::ShowTopmost]);
        assert_eq!(
            show_steps(false),
            [ShowStep::DropTopmost, ShowStep::ShowOnTop]
        );
        for always_on_top in [true, false] {
            let steps = show_steps(always_on_top);
            assert_ne!(steps.last(), Some(&ShowStep::DropTopmost));
            assert_eq!(
                steps
                    .iter()
                    .filter(|step| **step != ShowStep::DropTopmost)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn the_popover_counts_as_focused_only_when_it_really_is_the_foreground_window() {
        assert_eq!(focus_outcome(10, 10, 77), Some(77));
        assert_eq!(focus_outcome(10, 10, 10), Some(0));
        assert_eq!(focus_outcome(77, 10, 77), None);
        assert_eq!(focus_outcome(0, 10, 77), None);
    }

    #[test]
    fn a_deactivation_we_cause_ourselves_is_not_reported_as_a_blur() {
        let inactive = WA_INACTIVE as usize;
        assert!(reports_blur(WM_ACTIVATE, inactive, false));
        assert!(!reports_blur(WM_ACTIVATE, inactive, true));
        assert!(reports_blur(WM_ACTIVATE, inactive | (1 << 16), false));
        assert!(!reports_blur(WM_ACTIVATE, WA_ACTIVE as usize, false));
        assert!(!reports_blur(WM_ACTIVATE, WA_CLICKACTIVE as usize, false));
        assert!(!reports_blur(WM_KILLFOCUS, inactive, false));

        assert!(!SUPPRESS_POPOVER_BLUR.load(Ordering::Acquire));
        {
            let _outer = suppress_popover_blur();
            assert!(SUPPRESS_POPOVER_BLUR.load(Ordering::Acquire));
            {
                let _inner = suppress_popover_blur();
                assert!(SUPPRESS_POPOVER_BLUR.load(Ordering::Acquire));
            }
            assert!(SUPPRESS_POPOVER_BLUR.load(Ordering::Acquire));
        }
        assert!(!SUPPRESS_POPOVER_BLUR.load(Ordering::Acquire));
    }

    #[test]
    fn drag_z_order_promotes_topmost_and_restores_by_setting() {
        assert_eq!(z_order_for_drag_start(), DragZOrder::Topmost);
        assert_eq!(z_order_for_drag_end(true), DragZOrder::Topmost);
        assert_eq!(z_order_for_drag_end(false), DragZOrder::NotTopmostThenTop);
    }

    #[test]
    fn enforce_drag_windowpos_forces_topmost_only_while_dragging_and_not_hiding() {
        let mut wp = WINDOWPOS {
            hwndInsertAfter: HWND_BOTTOM,
            flags: SWP_NOZORDER | SWP_NOSIZE,
            ..Default::default()
        };
        enforce_drag_windowpos(false, &mut wp);
        assert_eq!(wp.hwndInsertAfter, HWND_BOTTOM);
        assert_ne!(wp.flags.0 & SWP_NOZORDER.0, 0);

        enforce_drag_windowpos(true, &mut wp);
        assert_eq!(wp.hwndInsertAfter, HWND_TOPMOST);
        assert_eq!(wp.flags.0 & SWP_NOZORDER.0, 0);
        assert_ne!(wp.flags.0 & SWP_NOSIZE.0, 0);

        let mut hiding = WINDOWPOS {
            hwndInsertAfter: HWND_NOTOPMOST,
            flags: SWP_NOZORDER | SWP_HIDEWINDOW,
            ..Default::default()
        };
        enforce_drag_windowpos(true, &mut hiding);
        assert_eq!(hiding.hwndInsertAfter, HWND_NOTOPMOST);
        assert_ne!(hiding.flags.0 & SWP_NOZORDER.0, 0);
    }
}

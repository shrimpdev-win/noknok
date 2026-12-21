use crate::{
    i18n::Language,
    native,
    state::{snapshot, Shell},
};
use nk_types::*;
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::{atomic::Ordering, OnceLock};
use std::thread::ThreadId;
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

// Logical (CSS) pixels. The bar window hugs `#dock` in pill.css: the 42px bar plus transparent
// padding for its shadow (12px above and beside it, 14px below). The width is a first guess that
// the page replaces with its own measurement. On screen each dimension is multiplied by the
// monitor's scale and the bar's own zoom (`PillWindow::zoom`).
const DEFAULT_PILL_LOGICAL: (f64, f64) = (260., 68.);
const DEFAULT_MARGIN_LOGICAL: f64 = 24.0;
const PILL_BAR_HEIGHT_LOGICAL: f64 = 42.0;
const PILL_TOP_PAD_LOGICAL: f64 = 12.0;
const PILL_BOTTOM_PAD_LOGICAL: f64 = 14.0;
const PILL_SIDE_PAD_LOGICAL: f64 = 12.0;
/// Edge mode: how near a screen edge the bar window has to be dropped to dock there, in logical
/// pixels of that monitor. Smaller than `DEFAULT_MARGIN_LOGICAL`, so a bar at its default place,
/// or anywhere inside the screen, is not docked and never hides by itself.
const EDGE_DOCK_THRESHOLD_LOGICAL: f64 = 18.0;
/// Width of the edge tab under the top edge of the screen, at 100% pill size.
const EDGE_TOP_TAB_WIDTH_LOGICAL: f64 = 48.0;
/// Sizes offered by the bar's right-click menu, in percent, with their (Korean) i18n keys.
const PILL_SCALE_PRESETS: [(u32, &str); 4] =
    [(70, "초소형"), (85, "작게"), (100, "보통"), (115, "크게")];
/// Fixed canvas of the popover window: a 308px card plus 12px shadow padding on each side, and a
/// hard 440px ceiling. Taller content scrolls inside its card.
const POPOVER_LOGICAL: (f64, f64) = (332., 440.);

/// Same for every window (WebView2 shares one environment). Keeps Tauri's default out-of-process
/// GPU/renderer isolation so transparent overlays and panels composite reliably.
const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-background-networking";

static MAIN_THREAD_ID: OnceLock<ThreadId> = OnceLock::new();

pub fn mark_main_thread() {
    let _ = MAIN_THREAD_ID.set(std::thread::current().id());
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// Called from blocking workers (including OLE drag's modal STA loop) or directly on the GUI thread.
pub fn on_gui<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce(&AppHandle) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    if MAIN_THREAD_ID
        .get()
        .is_some_and(|&id| id == std::thread::current().id())
    {
        return f(app);
    }
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(f(&handle));
    })
    .map_err(err)?;
    recv.recv().map_err(|_| "작업 처리 실패".to_string())?
}

fn allowed_navigation(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "tauri")
        && matches!(url.host_str(), Some("tauri.localhost") | None)
        && url.port().is_none()
}

fn effective_dark(w: &WebviewWindow, theme: &str) -> bool {
    match theme {
        "dark" => true,
        "light" => false,
        _ => matches!(w.theme(), Ok(tauri::Theme::Dark)),
    }
}

fn sync_panel_window_themes(app: &AppHandle, theme: &str) {
    for label in ["settings", "trim"] {
        if let Some(w) = app.get_webview_window(label) {
            native::style_settings_window(&w, effective_dark(&w, theme));
        }
    }
}

/// Ensures a window rectangle stays comfortably visible inside one of the active monitors'
/// work areas (e.g., after an external monitor is unplugged while settings/trim was hidden).
fn clamp_settings_rect(rect: Rect, monitors: &[MonitorInfo]) -> Option<Rect> {
    if monitors.is_empty() {
        return None;
    }
    let visible_on = monitors.iter().find(|m| {
        let w = m.work;
        let x1 = rect.x.max(w.x);
        let y1 = rect.y.max(w.y);
        let x2 = rect
            .x
            .saturating_add_unsigned(rect.w)
            .min(w.x.saturating_add_unsigned(w.w));
        let y2 = rect
            .y
            .saturating_add_unsigned(rect.h)
            .min(w.y.saturating_add_unsigned(w.h));
        let overlap_w = (x2 - x1).max(0) as u32;
        let overlap_h = (y2 - y1).max(0) as u32;
        overlap_w >= rect.w.min(120) && overlap_h >= rect.h.min(80)
    });
    if let Some(m) = visible_on {
        let w = m.work;
        let clamped_w = rect.w.clamp(1, w.w.max(1));
        let clamped_h = rect.h.clamp(1, w.h.max(1));
        let max_x = w.x.saturating_add_unsigned(w.w.saturating_sub(clamped_w));
        let max_y = w.y.saturating_add_unsigned(w.h.saturating_sub(clamped_h));
        let next = Rect {
            x: rect.x.clamp(w.x, max_x),
            y: rect.y.clamp(w.y, max_y),
            w: clamped_w,
            h: clamped_h,
        };
        return (next != rect).then_some(next);
    }
    let primary = monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| monitors.first())?;
    let w = primary.work;
    let clamped_w = rect.w.clamp(1, w.w.max(1));
    let clamped_h = rect.h.clamp(1, w.h.max(1));
    let x =
        w.x.saturating_add_unsigned(w.w.saturating_sub(clamped_w) / 2);
    let y =
        w.y.saturating_add_unsigned(w.h.saturating_sub(clamped_h) / 2);
    Some(Rect {
        x,
        y,
        w: clamped_w,
        h: clamped_h,
    })
}

fn show_framed_panel(app: &AppHandle, w: &WebviewWindow, theme: &str) -> AppResult<()> {
    native::style_settings_window(w, effective_dark(w, theme));
    if let (Ok(pos), Ok(size), Ok(mons)) = (w.outer_position(), w.outer_size(), monitors(app)) {
        let current = Rect {
            x: pos.x,
            y: pos.y,
            w: size.width,
            h: size.height,
        };
        if let Some(clamped) = clamp_settings_rect(current, &mons) {
            let _ = native::place(w, clamped);
        }
    }
    w.unminimize().map_err(err)?;
    w.show().map_err(err)?;
    w.set_focus().map_err(err)
}

pub fn open_settings(app: &AppHandle) -> AppResult<()> {
    on_gui(app, |app| {
        let view = snapshot(app);
        let w = match app.get_webview_window("settings") {
            Some(window) => window,
            None => {
                let title = Language::resolve(&view.settings.language).title("settings");
                let mut builder = WebviewWindowBuilder::new(
                    app,
                    "settings",
                    WebviewUrl::App("settings.html".into()),
                )
                .title(title)
                .inner_size(440., 560.)
                .min_inner_size(380., 400.)
                .center()
                .decorations(false)
                .shadow(true)
                .visible(false)
                .resizable(true)
                .disable_drag_drop_handler()
                .on_navigation(allowed_navigation)
                .additional_browser_args(BROWSER_ARGS);
                if let Some(icon) = app.default_window_icon() {
                    builder = builder.icon(icon.clone()).map_err(err)?;
                }
                let w = builder.build().map_err(err)?;
                native::harden_webview(&w);
                let reused = w.clone();
                let handle = app.clone();
                w.on_window_event(move |event| {
                    let resume_hotkeys = match event {
                        tauri::WindowEvent::CloseRequested { api, .. } => {
                            api.prevent_close();
                            let _ = reused.hide();
                            true
                        }
                        tauri::WindowEvent::Destroyed | tauri::WindowEvent::Focused(false) => true,
                        _ => false,
                    };
                    if resume_hotkeys && handle.state::<Shell>().session.lock().hotkeys_paused {
                        let app = handle.clone();
                        std::thread::spawn(move || {
                            let shell = app.state::<Shell>();
                            let _guard = shell.actions.lock();
                            if shell.session.lock().hotkeys_paused {
                                if let Err(e) = crate::hotkeys::pause(&app, false) {
                                    crate::state::error(&app, "hotkey", e);
                                }
                            }
                        });
                    }
                });
                w
            }
        };
        show_framed_panel(app, &w, &view.settings.theme)
    })
}

pub fn open_trim(app: &AppHandle) -> AppResult<()> {
    on_gui(app, |app| {
        let view = snapshot(app);
        let w = match app.get_webview_window("trim") {
            Some(window) => window,
            None => {
                let title = Language::resolve(&view.settings.language).title("trim");
                let mut builder =
                    WebviewWindowBuilder::new(app, "trim", WebviewUrl::App("trim.html".into()))
                        .title(title)
                        .inner_size(650., 490.)
                        .min_inner_size(520., 400.)
                        .center()
                        .decorations(false)
                        .shadow(true)
                        .visible(false)
                        .resizable(true)
                        .disable_drag_drop_handler()
                        .on_navigation(allowed_navigation)
                        .additional_browser_args(BROWSER_ARGS);
                if let Some(icon) = app.default_window_icon() {
                    builder = builder.icon(icon.clone()).map_err(err)?;
                }
                let w = builder.build().map_err(err)?;
                native::harden_webview(&w);
                let reused = w.clone();
                let handle = app.clone();
                w.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        crate::commands::cancel_trim_export(&handle);
                        let _ = reused.emit_to("trim", "trim-reset", ());
                        let _ = reused.hide();
                    }
                });
                w
            }
        };
        show_framed_panel(app, &w, &view.settings.theme)
    })
}

pub fn monitors(app: &AppHandle) -> AppResult<Vec<MonitorInfo>> {
    let primary = app.primary_monitor().ok().flatten();
    Ok(app
        .available_monitors()
        .map_err(err)?
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let p = m.position();
            let z = m.size();
            let a = m.work_area();
            let m_name = m.name().filter(|n| !n.is_empty());
            let id = m_name.cloned().unwrap_or_else(|| format!("monitor-{i}"));
            MonitorInfo {
                id,
                rect: Rect {
                    x: p.x,
                    y: p.y,
                    w: z.width,
                    h: z.height,
                },
                work: Rect {
                    x: a.position.x,
                    y: a.position.y,
                    w: a.size.width,
                    h: a.size.height,
                },
                scale: m.scale_factor(),
                primary: primary.as_ref().is_some_and(|v| {
                    match (v.name().filter(|n| !n.is_empty()), m_name) {
                        (Some(vn), Some(mn)) => vn == mn,
                        _ => v.position() == p,
                    }
                }),
            }
        })
        .collect())
}

pub fn pill(app: &AppHandle) -> AppResult<WebviewWindow> {
    app.get_webview_window("pill")
        .ok_or_else(|| "알약 창을 찾을 수 없음".into())
}

fn popover(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("popover")
}

fn selecting(phase: Phase) -> bool {
    matches!(phase, Phase::Selecting | Phase::Countdown)
}

fn recording_active(phase: Phase) -> bool {
    matches!(phase, Phase::Recording | Phase::Paused)
}

fn pill_blocked(phase: Phase, capture_blocked: bool) -> bool {
    capture_blocked || selecting(phase) || recording_active(phase)
}

fn blocked(app: &AppHandle) -> bool {
    let shell = app.state::<Shell>();
    let s = shell.session.lock();
    pill_blocked(s.view.phase, s.capture_blocked)
}

/// Where the pill bar is: on screen, folded into the edge tab, or hidden (tray / capturing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presence {
    #[default]
    Hidden,
    Shown,
    Folded,
}

/// Every way the bar's presence can change. All of them go through `update_pill`, one at a time
/// on the GUI thread, so two requests can never interleave their window calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillAction {
    /// Tray "show", second launch: always bring the bar back (manual intent in tray mode).
    ShowManual,
    /// Notice / clip-ready / startup recovery: show (auto intent in tray mode) or unfold.
    ShowAuto,
    /// Tray icon left-click in tray mode.
    Toggle,
    /// Explicit hide (capture start, close-requested in tray mode).
    Hide,
    /// Tray auto-close after notice/result closes; carries the optional reason token.
    TrayHide(Option<u64>),
    /// The bar asks to fold into the edge tab (`true`) or come back (`false`).
    Fold(bool),
    /// The edge tab was hovered or clicked.
    TabOpen,
    /// Hide mode changed or returning to idle: settle to the mode's resting state.
    Mode,
    /// Re-apply position, Z-order and theme without changing where the bar is.
    Sync,
}

#[derive(Clone, Copy, Debug)]
struct PillContext {
    mode: HideMode,
    phase: Phase,
    /// Capture lifecycle (`Selecting | Countdown | Recording | Paused`) or `capture_blocked`.
    blocked: bool,
    dragging: bool,
    hovered: bool,
    /// The popover has a panel or a notice up.
    busy: bool,
    awaiting_monitor: bool,
    tab_failed: bool,
    /// The bar rests against a screen edge (edge mode only). A bar that floats never folds.
    docked: bool,
    /// Tray pill was opened manually before displays disappeared.
    restore_manual: bool,
    /// Auto-shown token currently active in tray mode (`None` when manual or hidden).
    tray_auto: Option<u64>,
}

fn allow_tray_hide(tray_auto: Option<u64>, token: Option<u64>) -> bool {
    match token {
        Some(t) => tray_auto == Some(t),
        None => true,
    }
}

fn next_presence(current: Presence, action: PillAction, ctx: PillContext) -> Presence {
    if ctx.blocked || ctx.awaiting_monitor {
        return Presence::Hidden;
    }
    let next = match action {
        PillAction::ShowManual | PillAction::ShowAuto => Presence::Shown,
        PillAction::Toggle if current == Presence::Hidden && !ctx.restore_manual => Presence::Shown,
        PillAction::Toggle => Presence::Hidden,
        PillAction::Hide => Presence::Hidden,
        PillAction::TrayHide(token) => {
            if ctx.mode == HideMode::Tray
                && ctx.phase == Phase::Idle
                && !ctx.busy
                && allow_tray_hide(ctx.tray_auto, token)
            {
                Presence::Hidden
            } else {
                current
            }
        }
        PillAction::Fold(true) => {
            let idle = ctx.phase == Phase::Idle && !ctx.dragging && !ctx.hovered && !ctx.busy;
            let at_edge = ctx.mode == HideMode::Edge && ctx.docked;
            if current == Presence::Shown && at_edge && idle && !ctx.tab_failed {
                Presence::Folded
            } else {
                current
            }
        }
        PillAction::Fold(false) | PillAction::TabOpen => {
            if current == Presence::Folded {
                Presence::Shown
            } else {
                current
            }
        }
        PillAction::Mode if ctx.mode == HideMode::Tray => {
            if ctx.restore_manual {
                Presence::Shown
            } else {
                Presence::Hidden
            }
        }
        PillAction::Mode => Presence::Shown,
        PillAction::Sync => current,
    };
    // The edge tab only exists in edge mode, for a bar that is docked to an edge.
    if next == Presence::Folded && (ctx.mode != HideMode::Edge || !ctx.docked) {
        Presence::Shown
    } else {
        next
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    None,
    Prefs,
    Mini,
    Result,
    Recovery,
}

impl Panel {
    fn parse(name: &str) -> AppResult<Self> {
        Ok(match name {
            "" => Self::None,
            "prefs" => Self::Prefs,
            "mini" => Self::Mini,
            "result" => Self::Result,
            "recovery" => Self::Recovery,
            _ => return Err("작업 처리 실패".into()),
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Prefs => "prefs",
            Self::Mini => "mini",
            Self::Result => "result",
            Self::Recovery => "recovery",
        }
    }

    /// Prefs and mini are opened by hand. They take keyboard focus and close again on Esc,
    /// on a click elsewhere and when the bar is dragged.
    fn transient(self) -> bool {
        matches!(self, Self::Prefs | Self::Mini)
    }
}

/// Where the popover window sits. `window` never changes size (one fixed canvas per monitor);
/// only `region`, the part that is drawn and takes clicks, follows the content.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PopoverPlacement {
    bar: Rect,
    window: Rect,
    /// Relative to the window's client area.
    region: Rect,
    below: bool,
    align_left: bool,
    /// Physical pixels the content may take on the chosen side of the bar.
    max_height: u32,
    scale: f64,
}

/// What both pages need to know about the popover. Sent as `popover-view`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopoverView {
    pub gen: u64,
    pub panel: &'static str,
    pub notice: bool,
    pub visible: bool,
    pub below: bool,
    pub align_left: bool,
    /// CSS pixels between the content's anchored corner and the matching window corner.
    pub inset_x: f64,
    pub inset_y: f64,
    /// CSS pixels the content may be tall.
    pub max_height: f64,
    pub focused: bool,
    pub animations: bool,
}

#[derive(Default)]
struct Popover {
    /// The panel the app wants open. The popover page renders it and reports its size.
    panel: Panel,
    /// Logical size of what the popover page has rendered right now (panel and notice).
    content: Option<(f64, f64)>,
    notice: bool,
    /// Set while the window is on screen.
    placement: Option<PopoverPlacement>,
    wants_focus: bool,
    focused: bool,
    previous_foreground: isize,
    published: Option<PopoverView>,
    gen: u64,
}

impl Popover {
    fn settle_focus(&mut self, focused: bool, previous_foreground: isize, refused: bool) {
        self.focused = focused;
        self.previous_foreground = previous_foreground;
        if refused {
            self.wants_focus = false;
        }
    }
}

/// What happens to the keyboard when the window of a focused popover has to be hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handover {
    Keep,
    Return,
    Carry,
}

fn focus_handover(focused: bool, wants_focus: bool, hides: bool, shows_again: bool) -> Handover {
    if !focused || !hides {
        Handover::Keep
    } else if shows_again && wants_focus {
        Handover::Carry
    } else {
        Handover::Return
    }
}

#[derive(Default)]
struct PillWindow {
    /// Bottom-right corner of the bar window in physical pixels: the single source of truth for
    /// where the bar rests. Never re-derived from a clamped live window rectangle.
    rest_anchor: Option<(i32, i32)>,
    /// Edge mode: the screen edge the bar is docked to. Only a docked bar folds into the edge
    /// tab; `None` floats and never auto-hides. Modified ONLY in `redock`, `drag_finished`, and
    /// `reset_anchor`.
    docked_edge: Option<EdgeSide>,
    /// What the page measured, in its own CSS pixels (invariant across zoom).
    logical_size: Option<(f64, f64)>,
    /// The zoom the bar's WebView currently has.
    zoom: Option<f64>,
    presence: Presence,
    /// Tray mode: `Some(token)` while shown automatically for a notice/clip; `None` when manual or hidden.
    tray_auto: Option<u64>,
    reason_token: u64,
    restore_manual_after_monitors: bool,
    tab_failed_epoch: Option<u64>,
    display_epoch: u64,
    gen: u64,
    awaiting_monitor: bool,
    popover: Popover,
}

impl PillWindow {
    fn zoom(&self) -> f64 {
        self.zoom.unwrap_or(PILL_SCALE_DEFAULT)
    }

    fn logical(&self) -> (f64, f64) {
        zoomed(
            self.logical_size.unwrap_or(DEFAULT_PILL_LOGICAL),
            self.zoom(),
        )
    }

    fn monitor_lost(&mut self, mode: HideMode) {
        self.awaiting_monitor = true;
        let was_manual_tray =
            mode == HideMode::Tray && self.presence == Presence::Shown && self.tray_auto.is_none();
        self.restore_manual_after_monitors =
            mode == HideMode::Tray && (self.restore_manual_after_monitors || was_manual_tray);
        self.tray_auto = None;
    }

    fn update_restore_intent(&mut self, mode: HideMode, action: PillAction) {
        if mode != HideMode::Tray
            || matches!(
                action,
                PillAction::Hide | PillAction::TrayHide(None) | PillAction::Toggle
            )
        {
            self.restore_manual_after_monitors = false;
        }
    }
}

/// A page size at a zoom. Snapped to thousandths so 260 * 0.65 is exact 169 without binary drift.
fn zoomed(logical: (f64, f64), zoom: f64) -> (f64, f64) {
    let at = |v: f64| (v * zoom * 1000.0).round() / 1000.0;
    (at(logical.0), at(logical.1))
}

pub fn pill_awaiting_monitor(app: &AppHandle) -> bool {
    app.state::<Mutex<PillWindow>>().lock().awaiting_monitor
}

pub fn popover_previous_foreground(app: &AppHandle) -> isize {
    app.try_state::<Mutex<PillWindow>>()
        .map_or(0, |s| s.lock().popover.previous_foreground)
}

fn scale_of(monitor: &MonitorInfo) -> f64 {
    if monitor.scale.is_finite() && monitor.scale > 0.0 {
        monitor.scale
    } else {
        1.0
    }
}

fn right_of(r: Rect) -> i32 {
    r.x.saturating_add_unsigned(r.w)
}

fn bottom_of(r: Rect) -> i32 {
    r.y.saturating_add_unsigned(r.h)
}

fn find_monitor_for_anchor(monitors: &[MonitorInfo], (rx, ry): (i32, i32)) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|m| native::contains(m.work, rx.saturating_sub(1), ry.saturating_sub(1)))
        .or_else(|| monitors.iter().find(|m| native::contains(m.work, rx, ry)))
}

fn home_monitor(monitors: &[MonitorInfo], pill_pos: Option<(i32, i32)>) -> AppResult<&MonitorInfo> {
    pill_pos
        .and_then(|anchor| find_monitor_for_anchor(monitors, anchor))
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())
        .ok_or_else(|| "모니터 없음".into())
}

fn distance_to(r: Rect, (x, y): (i32, i32)) -> i64 {
    let axis = |v: i32, start: i32, len: u32| {
        let (v, start) = (i64::from(v), i64::from(start));
        (start - v).max(v - (start + i64::from(len) - 1)).max(0)
    };
    let (dx, dy) = (axis(x, r.x, r.w), axis(y, r.y, r.h));
    dx * dx + dy * dy
}

fn monitor_for_anchor(monitors: &[MonitorInfo], (rx, ry): (i32, i32)) -> Option<&MonitorInfo> {
    let point = (rx.saturating_sub(1), ry.saturating_sub(1));
    monitors
        .iter()
        .find(|m| native::contains(m.work, point.0, point.1))
        .or_else(|| monitors.iter().min_by_key(|m| distance_to(m.rect, point)))
}

fn drop_anchor(dropped: Rect, monitors: &[MonitorInfo]) -> (i32, i32) {
    let corner = (right_of(dropped), bottom_of(dropped));
    let shared = |m: &MonitorInfo| {
        let span = |a: i32, a_len: u32, b: i32, b_len: u32| {
            let end = (i64::from(a) + i64::from(a_len)).min(i64::from(b) + i64::from(b_len));
            (end - i64::from(a.max(b))).max(0)
        };
        span(m.rect.x, m.rect.w, dropped.x, dropped.w)
            * span(m.rect.y, m.rect.h, dropped.y, dropped.h)
    };
    let mut home: Option<(&MonitorInfo, i64)> = None;
    for monitor in monitors {
        let area = shared(monitor);
        if area > home.map_or(0, |(_, best)| best) {
            home = Some((monitor, area));
        }
    }
    home.and_then(|(m, _)| anchored(m.work, corner.0, corner.1, dropped.w, dropped.h).ok())
        .map_or(corner, |inside| (right_of(inside), bottom_of(inside)))
}

fn rest_rect(
    anchor: (i32, i32),
    logical: (f64, f64),
    monitor: &MonitorInfo,
    dock: Option<EdgeSide>,
) -> AppResult<Rect> {
    let scale = scale_of(monitor);
    let work = monitor.work;
    let width = (logical.0 * scale).ceil().max(1.0) as u32;
    let height = (logical.1 * scale).ceil().max(1.0) as u32;
    let (right, bottom) = match dock {
        Some(EdgeSide::Right) => (right_of(work), anchor.1),
        Some(EdgeSide::Left) => (work.x.saturating_add_unsigned(width.min(work.w)), anchor.1),
        Some(EdgeSide::Top) => (anchor.0, work.y.saturating_add_unsigned(height.min(work.h))),
        None => anchor,
    };
    anchored(work, right, bottom, width, height)
}

fn detect_edge(bar: Rect, work: Rect, scale: f64) -> Option<EdgeSide> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let threshold = (EDGE_DOCK_THRESHOLD_LOGICAL * scale).round() as i64;
    let distances = [
        (
            i64::from(right_of(work)) - i64::from(right_of(bar)),
            EdgeSide::Right,
        ),
        (i64::from(bar.x) - i64::from(work.x), EdgeSide::Left),
        (i64::from(bar.y) - i64::from(work.y), EdgeSide::Top),
    ];
    distances
        .into_iter()
        .filter(|&(distance, _)| distance <= threshold)
        .min_by_key(|&(distance, _)| distance)
        .map(|(_, side)| side)
}

fn dock_for(
    mode: HideMode,
    anchor: (i32, i32),
    logical: (f64, f64),
    monitor: &MonitorInfo,
) -> Option<EdgeSide> {
    if mode != HideMode::Edge {
        return None;
    }
    let floating = rest_rect(anchor, logical, monitor, None).ok()?;
    detect_edge(floating, monitor.work, scale_of(monitor))
}

fn client_rect(w: &WebviewWindow) -> AppResult<Rect> {
    let hwnd = w.hwnd().map_err(err)?;
    if let Some(r) = native::client_rect_screen(hwnd) {
        return Ok(r);
    }
    let pos = w.outer_position().map_err(err)?;
    let size = w.outer_size().map_err(err)?;
    Ok(Rect {
        x: pos.x,
        y: pos.y,
        w: size.width,
        h: size.height,
    })
}

struct PillTarget {
    rect: Rect,
    monitor: MonitorInfo,
}

fn next_anchor(
    anchor: (i32, i32),
    applied: (i32, i32),
    settle: bool,
    dock: Option<EdgeSide>,
    on_monitor: bool,
) -> (i32, i32) {
    if settle {
        return applied;
    }
    match dock.filter(|_| on_monitor) {
        Some(EdgeSide::Left | EdgeSide::Right) => (applied.0, anchor.1),
        Some(EdgeSide::Top) => (anchor.0, applied.1),
        None => anchor,
    }
}

fn pill_target(app: &AppHandle, settle: bool) -> AppResult<Option<PillTarget>> {
    let view = snapshot(app);
    let state = app.state::<Mutex<PillWindow>>();
    let mut p = state.lock();
    if p.awaiting_monitor {
        return Ok(None);
    }
    let Some(anchor) = p.rest_anchor else {
        return Ok(None);
    };
    let Some(monitor) = monitor_for_anchor(&view.monitors, anchor) else {
        return Ok(None);
    };
    let dock = p
        .docked_edge
        .filter(|_| view.settings.hide_mode == HideMode::Edge);
    let rect = rest_rect(anchor, p.logical(), monitor, dock)?;
    let applied = (right_of(rect), bottom_of(rect));
    let m = monitor.rect;
    let on_monitor =
        anchor.0 > m.x && anchor.0 <= right_of(m) && anchor.1 > m.y && anchor.1 <= bottom_of(m);
    p.rest_anchor = Some(next_anchor(anchor, applied, settle, dock, on_monitor));
    Ok(Some(PillTarget {
        rect,
        monitor: monitor.clone(),
    }))
}

fn apply_pill_layout(
    app: &AppHandle,
    w: &WebviewWindow,
    settle: bool,
) -> AppResult<Option<PillTarget>> {
    if native::pill_dragging() {
        return Ok(None);
    }
    let Some(target) = pill_target(app, settle)? else {
        return Ok(None);
    };
    native::place_client_rect(w.hwnd().map_err(err)?, target.rect)?;
    Ok(Some(target))
}

fn saved_dock(settings: &Settings) -> Option<EdgeSide> {
    settings
        .pill_dock
        .filter(|_| settings.hide_mode == HideMode::Edge)
}

fn reset_anchor(app: &AppHandle) -> AppResult<bool> {
    let view = snapshot(app);
    let Ok(monitor) = home_monitor(&view.monitors, view.settings.pill_pos) else {
        return Ok(false);
    };
    let state = app.state::<Mutex<PillWindow>>();
    let logical = state.lock().logical();
    let scale = scale_of(monitor);
    let floating = floating_bounds(
        monitor.work,
        scale,
        view.settings.pill_pos,
        (logical.0 * scale).ceil() as u32,
        (logical.1 * scale).ceil() as u32,
    )?;
    let dock = saved_dock(&view.settings);
    let mut p = state.lock();
    p.rest_anchor = Some((right_of(floating), bottom_of(floating)));
    p.awaiting_monitor = false;
    if dock != p.docked_edge {
        p.tab_failed_epoch = None;
    }
    p.docked_edge = dock;
    Ok(true)
}

fn redock(app: &AppHandle) {
    let view = snapshot(app);
    let state = app.state::<Mutex<PillWindow>>();
    let mut p = state.lock();
    let logical = p.logical();
    let dock = p.rest_anchor.and_then(|anchor| {
        let monitor = monitor_for_anchor(&view.monitors, anchor)?;
        dock_for(view.settings.hide_mode, anchor, logical, monitor)
    });
    if dock != p.docked_edge {
        p.tab_failed_epoch = None;
    }
    p.docked_edge = dock;
}

fn emit_state_on_main(app: &AppHandle, mut view: AppSnapshot) {
    crate::state::sync_derived(&mut view);
    let _ = app.emit("state", view);
}

fn save_anchor(app: &AppHandle) {
    let (anchor, dock) = {
        let state = app.state::<Mutex<PillWindow>>();
        let p = state.lock();
        (p.rest_anchor, p.docked_edge)
    };
    let shell = app.state::<Shell>();
    let view = {
        let mut session = shell.session.lock();
        session.view.settings.pill_pos = anchor;
        session.view.settings.pill_dock = dock;
        session.view.clone()
    };
    emit_state_on_main(app, view);
    let handle = app.clone();
    std::thread::spawn(move || {
        let shell = handle.state::<Shell>();
        let _action_guard = shell.actions.lock();
        if let Err(e) =
            crate::settings_store::save_latest(|| shell.session.lock().view.settings.clone())
        {
            log::warn!("pill position save failed: {e}");
        }
    });
}

fn save_dock(app: &AppHandle) {
    let (anchor, dock) = {
        let state = app.state::<Mutex<PillWindow>>();
        let p = state.lock();
        if p.awaiting_monitor {
            return;
        }
        (p.rest_anchor, p.docked_edge)
    };
    if native::pill_dragging() || anchor.is_none() {
        return;
    }
    let saved = snapshot(app).settings;
    if dock != saved_dock(&saved) || (dock.is_some() && anchor != saved.pill_pos) {
        save_anchor(app);
    }
}

fn publish_pill(app: &AppHandle) -> u64 {
    let target = pill_target(app, false).ok().flatten();
    let is_blocked = blocked(app);
    let (gen, presence, zoom, dock, tray_auto, reason_token) = {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        p.gen = p.gen.wrapping_add(1);
        (
            p.gen,
            p.presence,
            p.zoom(),
            p.docked_edge,
            p.tray_auto,
            p.reason_token,
        )
    };
    let (work, scale) = target
        .map(|t| (t.monitor.work, scale_of(&t.monitor)))
        .unwrap_or_default();
    let (reason, token) = match tray_auto {
        Some(t) => ("auto", t),
        None => ("manual", reason_token),
    };
    if let Err(e) = app.emit_to(
        "pill",
        "pill-view",
        serde_json::json!({
            "gen": gen,
            "visible": presence == Presence::Shown && !is_blocked,
            "folded": presence == Presence::Folded && !is_blocked,
            "animations": native::client_animations(),
            "workWidth": work.w,
            "workHeight": work.h,
            "scale": scale,
            "pillScale": zoom,
            "edgeDocked": dock.is_some(),
            "edgeSide": dock,
            "reason": reason,
            "reasonToken": token,
        }),
    ) {
        log::warn!("pill-view emit failed: {e}");
    }
    gen
}

pub fn init_pill(app: &AppHandle) -> AppResult<()> {
    let v = snapshot(app);
    let lang = Language::resolve(&v.settings.language);
    let mut builder = WebviewWindowBuilder::new(app, "pill", WebviewUrl::App("pill.html".into()))
        .title(lang.title("pill"))
        .inner_size(DEFAULT_PILL_LOGICAL.0, DEFAULT_PILL_LOGICAL.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        .visible(false)
        .resizable(false)
        .always_on_top(v.settings.always_on_top)
        .disable_drag_drop_handler()
        .on_navigation(allowed_navigation)
        .additional_browser_args(BROWSER_ARGS);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone()).map_err(err)?;
    }
    let w = builder.build().map_err(err)?;
    // User pill size is applied ONLY to the `pill` WebView; popover and settings stay at 100%.
    let wanted = normalize_pill_scale(v.settings.pill_scale);
    let zoom = match w.set_zoom(wanted) {
        Ok(()) => wanted,
        Err(e) => {
            log::warn!("pill zoom {wanted} failed: {e}");
            PILL_SCALE_DEFAULT
        }
    };
    app.manage(Mutex::new(PillWindow {
        logical_size: Some(DEFAULT_PILL_LOGICAL),
        zoom: Some(zoom),
        ..Default::default()
    }));
    native::harden_webview(&w);
    native::remember_drag(&w)?;
    native::set_always_on_top(&w, v.settings.always_on_top)?;
    let handle = app.clone();
    w.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            if snapshot(&handle).settings.hide_mode == HideMode::Tray {
                let _ = update_pill(&handle, PillAction::Hide);
            }
        }
    });
    init_popover(app, &w, v.settings.always_on_top, lang.title("popover"))?;
    if reset_anchor(app)? {
        apply_pill_layout(app, &w, false)?;
        update_pill(app, PillAction::Mode)?;
    } else {
        app.state::<Mutex<PillWindow>>().lock().awaiting_monitor = true;
        let shell = app.state::<Shell>();
        shell.relayout_dirty.store(true, Ordering::Release);
        shell.monitors_dirty.store(true, Ordering::Release);
        log::warn!("no monitors available at startup; keeping pill hidden until display change");
    }
    Ok(())
}

fn init_popover(
    app: &AppHandle,
    owner: &WebviewWindow,
    always_on_top: bool,
    title: &str,
) -> AppResult<()> {
    let mut builder =
        WebviewWindowBuilder::new(app, "popover", WebviewUrl::App("popover.html".into()))
            .title(title)
            .inner_size(POPOVER_LOGICAL.0, POPOVER_LOGICAL.1)
            .owner(owner)
            .map_err(err)?
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .skip_taskbar(true)
            .focusable(false)
            .focused(false)
            .visible(false)
            .resizable(false)
            .always_on_top(always_on_top)
            .disable_drag_drop_handler()
            .on_navigation(allowed_navigation)
            .additional_browser_args(BROWSER_ARGS);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone()).map_err(err)?;
    }
    let w = builder.build().map_err(err)?;
    native::harden_webview(&w);
    native::install_popover(&w)?;
    let handle = app.clone();
    w.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = set_popover_panel(&handle, "", false, false);
        }
    });
    Ok(())
}

pub fn sync_pill_view(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        publish_pill(&handle);
    });
}

fn outside_edge(
    m: &MonitorInfo,
    all: &[MonitorInfo],
    side: EdgeSide,
    start: i32,
    len: u32,
) -> bool {
    let end = start.saturating_add_unsigned(len);
    let overlaps = |from: i32, size: u32| from < end && start < from.saturating_add_unsigned(size);
    let holds = |value: i32, from: i32, size: u32| {
        from <= value && value < from.saturating_add_unsigned(size)
    };
    match side {
        EdgeSide::Right => {
            let beyond = right_of(m.rect);
            right_of(m.work) == beyond
                && !all
                    .iter()
                    .any(|o| holds(beyond, o.rect.x, o.rect.w) && overlaps(o.rect.y, o.rect.h))
        }
        EdgeSide::Left => {
            let beyond = m.rect.x.saturating_sub(1);
            m.work.x == m.rect.x
                && !all
                    .iter()
                    .any(|o| holds(beyond, o.rect.x, o.rect.w) && overlaps(o.rect.y, o.rect.h))
        }
        EdgeSide::Top => {
            let beyond = m.rect.y.saturating_sub(1);
            m.work.y == m.rect.y
                && !all
                    .iter()
                    .any(|o| holds(beyond, o.rect.y, o.rect.h) && overlaps(o.rect.x, o.rect.w))
        }
    }
}

fn compute_edge_tab_geometry(
    pill_client: Rect,
    monitor: &MonitorInfo,
    zoom: f64,
    side: EdgeSide,
    all: &[MonitorInfo],
    dark: bool,
) -> native::TabGeometry {
    let scale = scale_of(monitor);
    let work = monitor.work;
    let (wall, start, length, max_depth) = match side {
        EdgeSide::Left | EdgeSide::Right => {
            let height =
                ((PILL_BAR_HEIGHT_LOGICAL * scale * zoom).round() as u32).clamp(1, work.h.max(1));
            let bottom_pad = (PILL_BOTTOM_PAD_LOGICAL * scale * zoom).round() as i32;
            let raw_top = bottom_of(pill_client)
                .saturating_sub(bottom_pad)
                .saturating_sub(height as i32);
            let max_top = work
                .y
                .saturating_add_unsigned(work.h.saturating_sub(height));
            let wall = if side == EdgeSide::Right {
                right_of(work)
            } else {
                work.x
            };
            (wall, raw_top.clamp(work.y, max_top), height, work.w.max(1))
        }
        EdgeSide::Top => {
            let width = ((EDGE_TOP_TAB_WIDTH_LOGICAL * zoom * scale).round() as u32)
                .clamp(1, work.w.max(1));
            let centre = i64::from(pill_client.x) + i64::from(pill_client.w) / 2;
            let raw_left = (centre - i64::from(width) / 2)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            let max_left = work.x.saturating_add_unsigned(work.w.saturating_sub(width));
            (
                work.y,
                raw_left.clamp(work.x, max_left),
                width,
                work.h.max(1),
            )
        }
    };
    native::TabGeometry {
        side,
        wall,
        start,
        length,
        max_depth,
        scale,
        dark,
        hover_open: outside_edge(monitor, all, side, start, length),
    }
}

fn show_tab(app: &AppHandle, w: &WebviewWindow) -> AppResult<()> {
    let view = snapshot(app);
    let target = pill_target(app, false)?.ok_or("모니터 없음")?;
    let (zoom, dock) = {
        let p = app.state::<Mutex<PillWindow>>();
        let p = p.lock();
        (p.zoom(), p.docked_edge)
    };
    let side = dock.ok_or("작업 처리 실패")?;
    let geometry = compute_edge_tab_geometry(
        target.rect,
        &target.monitor,
        zoom,
        side,
        &view.monitors,
        effective_dark(w, &view.settings.theme),
    );
    native::show_edge_tab_on_main(app, geometry, view.settings.always_on_top)
}

/// The single serial transition for showing, hiding, or folding the bar (GUI thread).
pub fn update_pill(app: &AppHandle, action: PillAction) -> AppResult<EdgeFoldResult> {
    let w = pill(app)?;
    let view = snapshot(app);
    let is_blocked = blocked(app);
    let top = view.settings.always_on_top;
    let state = app.state::<Mutex<PillWindow>>();
    let hovered = action == PillAction::Fold(true)
        && pill_target(app, false)
            .ok()
            .flatten()
            .is_some_and(|t| native::cursor_in(t.rect));
    let (current, ctx) = {
        let mut p = state.lock();
        p.update_restore_intent(view.settings.hide_mode, action);
        let ctx = PillContext {
            mode: view.settings.hide_mode,
            phase: view.phase,
            blocked: is_blocked,
            dragging: native::pill_dragging(),
            hovered,
            busy: p.popover.panel != Panel::None || p.popover.content.is_some(),
            awaiting_monitor: p.awaiting_monitor,
            tab_failed: p.tab_failed_epoch == Some(p.display_epoch),
            docked: p.docked_edge.is_some(),
            restore_manual: p.restore_manual_after_monitors,
            tray_auto: p.tray_auto,
        };
        (p.presence, ctx)
    };
    let mut next = next_presence(current, action, ctx);
    if native::pill_always_on_top() != top {
        native::set_always_on_top(&w, top)?;
        // Always sync popover Z-order even while hidden so it never retains stale WS_EX_TOPMOST.
        if let Some(pop) = popover(app) {
            let _ = native::set_always_on_top(&pop, top);
        }
    }
    if next != Presence::Shown {
        state.lock().presence = next;
        sync_popover(app);
    }
    let refresh = matches!(
        action,
        PillAction::ShowManual | PillAction::ShowAuto | PillAction::Mode | PillAction::Sync
    );
    if next != current || refresh {
        match next {
            Presence::Shown => {
                apply_pill_layout(app, &w, false)?;
                let _ = native::hide_edge_tab_on_main();
                if matches!(action, PillAction::ShowManual | PillAction::ShowAuto)
                    || !native::is_window_visible(&w)
                {
                    native::show_passive(&w)?;
                }
            }
            Presence::Folded => {
                if let Err(e) = show_tab(app, &w) {
                    log::warn!("edge tab unavailable, keeping the pill: {e}");
                    native::destroy_edge_tab_on_main();
                    {
                        let mut p = state.lock();
                        p.tab_failed_epoch = Some(p.display_epoch);
                    }
                    next = Presence::Shown;
                    let _ = apply_pill_layout(app, &w, false);
                    let _ = native::show_passive(&w);
                } else {
                    native::hide_window(&w)?;
                }
            }
            Presence::Hidden => {
                let _ = native::hide_edge_tab_on_main();
                native::hide_window(&w)?;
            }
        }
    }
    {
        let mut p = state.lock();
        p.presence = next;
        if next != Presence::Shown || view.settings.hide_mode != HideMode::Tray {
            p.tray_auto = None;
        } else {
            match action {
                PillAction::ShowManual => {
                    p.reason_token = p.reason_token.wrapping_add(1);
                    p.tray_auto = None;
                    p.restore_manual_after_monitors = false;
                }
                PillAction::Toggle if current == Presence::Hidden => {
                    p.reason_token = p.reason_token.wrapping_add(1);
                    p.tray_auto = None;
                    p.restore_manual_after_monitors = false;
                }
                PillAction::Mode if ctx.restore_manual => {
                    p.reason_token = p.reason_token.wrapping_add(1);
                    p.tray_auto = None;
                    p.restore_manual_after_monitors = false;
                }
                // Never downgrade a manually shown tray pill to auto-hide.
                PillAction::ShowAuto if current != Presence::Shown || p.tray_auto.is_some() => {
                    p.reason_token = p.reason_token.wrapping_add(1);
                    p.tray_auto = Some(p.reason_token);
                }
                _ => {}
            }
        }
    }
    sync_popover(app);
    let gen = publish_pill(app);
    save_dock(app);
    Ok(EdgeFoldResult {
        folded: next == Presence::Folded,
        gen,
    })
}

pub fn open_edge_tab(app: &AppHandle) {
    if let Err(e) = update_pill(app, PillAction::TabOpen) {
        log::warn!("open_edge_tab failed: {e}");
    }
}

pub fn set_edge_folded(app: &AppHandle, folded: bool) -> AppResult<EdgeFoldResult> {
    on_gui(app, move |app| update_pill(app, PillAction::Fold(folded)))
}

pub fn tray_hide_pill(app: &AppHandle, token: Option<u64>) -> AppResult<()> {
    on_gui(app, move |app| {
        update_pill(app, PillAction::TrayHide(token)).map(|_| ())
    })
}

pub fn toggle_pill(app: &AppHandle) -> AppResult<()> {
    on_gui(app, |app| {
        if pill_awaiting_monitor(app) {
            refresh_displays(app);
            if pill_awaiting_monitor(app) {
                return Ok(());
            }
        }
        update_pill(app, PillAction::Toggle).map(|_| ())
    })
}

pub fn bring_pill_front(app: &AppHandle) -> AppResult<()> {
    on_gui(app, |app| {
        if pill_awaiting_monitor(app) {
            if snapshot(app).settings.hide_mode == HideMode::Tray {
                app.state::<Mutex<PillWindow>>()
                    .lock()
                    .restore_manual_after_monitors = true;
            }
            refresh_displays(app);
            if pill_awaiting_monitor(app) {
                return Ok(());
            }
        }
        update_pill(app, PillAction::ShowManual).map(|_| ())
    })
}

pub fn show_pill_auto(app: &AppHandle) -> AppResult<()> {
    on_gui(app, |app| {
        if pill_awaiting_monitor(app) {
            refresh_displays(app);
            if pill_awaiting_monitor(app) {
                return Ok(());
            }
        }
        update_pill(app, PillAction::ShowAuto).map(|_| ())
    })
}

pub fn pill_visibility(app: &AppHandle) -> AppResult<()> {
    on_gui(app, |app| update_pill(app, PillAction::Mode).map(|_| ()))
}

/// Immediately hides popover (restoring foreground & stopping popover mic meter), native edge tab,
/// and pill bar, then flushes DWM so capture frames never contain overlay pixels.
pub fn hide_pill_immediate(app: &AppHandle) -> AppResult<bool> {
    app.state::<Shell>().session.lock().capture_blocked = true;
    let w = pill(app)?;
    on_gui(app, move |app| {
        let was_visible = native::is_window_visible(&w);
        {
            let state = app.state::<Mutex<PillWindow>>();
            let mut p = state.lock();
            p.presence = Presence::Hidden;
            p.tray_auto = None;
            if p.popover.panel.transient() {
                p.popover.panel = Panel::None;
            }
            p.popover.wants_focus = false;
        }
        // 1. Popover hides first (restores previous foreground + stops popover mic meter).
        sync_popover(app);
        if let Some(pop) = popover(app) {
            if native::is_window_visible(&pop) {
                let _ = native::hide_window(&pop);
            }
        }
        // 2. Native edge tab hides.
        let tab = native::hide_edge_tab_on_main();
        // 3. Pill bar hides.
        let win = native::hide_window(&w);
        publish_pill(app);
        tab.and(win)?;
        // 4. Flush DWM compositor before capture starts.
        native::flush_hidden();
        Ok(was_visible)
    })
}

/// Applies a settings change that touches the overlay windows (GUI thread).
pub fn settings_changed(app: &AppHandle, old: &Settings, new: &Settings) -> AppResult<()> {
    if old.theme != new.theme {
        sync_panel_window_themes(app, &new.theme);
    }
    let mode_changed = old.hide_mode != new.hide_mode;
    if old.pill_pos != new.pill_pos || (old.pill_dock != new.pill_dock && !mode_changed) {
        reset_anchor(app)?;
    }
    if mode_changed {
        app.state::<Mutex<PillWindow>>().lock().tab_failed_epoch = None;
        redock(app);
    }
    if (old.pill_scale - new.pill_scale).abs() > f64::EPSILON {
        let (logical, presence) = {
            let state = app.state::<Mutex<PillWindow>>();
            let p = state.lock();
            (p.logical_size.unwrap_or(DEFAULT_PILL_LOGICAL), p.presence)
        };
        // When hidden or folded, update zoom & edge tab right away without waiting for hidden DOM.
        if presence != Presence::Shown {
            let _ = layout(app, logical.0, logical.1);
        }
    }
    let action = if mode_changed {
        PillAction::Mode
    } else {
        PillAction::Sync
    };
    update_pill(app, action).map(|_| ())
}

pub fn restore_position(app: &AppHandle) -> AppResult<()> {
    reset_anchor(app)?;
    update_pill(app, PillAction::Sync).map(|_| ())
}

/// The bar reports its size once, and again when language, DPI, or pill size changes it.
/// This is also where a new `pillScale` takes effect atomically on the GUI thread.
pub fn layout(app: &AppHandle, width: f64, height: f64) -> AppResult<LayoutFeedback> {
    valid_size(width, height)?;
    let w = pill(app)?;
    let wanted = normalize_pill_scale(snapshot(app).settings.pill_scale);
    let state = app.state::<Mutex<PillWindow>>();
    let (rezoom, resized, folded) = {
        let mut p = state.lock();
        let resized = p.logical_size != Some((width, height));
        p.logical_size = Some((width, height));
        let rezoom = p.zoom() != wanted && !native::pill_dragging();
        (rezoom, resized, p.presence == Presence::Folded)
    };
    if rezoom {
        w.set_zoom(wanted).map_err(err)?;
        state.lock().zoom = Some(wanted);
    }
    let target = apply_pill_layout(app, &w, false)?;
    if folded && (rezoom || resized) {
        if let Err(e) = show_tab(app, &w) {
            log::warn!("edge tab resize failed: {e}");
        }
    }
    sync_popover(app);
    save_dock(app);
    let zoom = state.lock().zoom();
    Ok(
        target.map_or_else(LayoutFeedback::default, |t| LayoutFeedback {
            width: t.rect.w,
            height: t.rect.h,
            scale: scale_of(&t.monitor),
            pill_scale: zoom,
            work_width: t.monitor.work.w,
            work_height: t.monitor.work.h,
            applied: true,
        }),
    )
}

// ---------- Popover window ----------

fn popover_anchor(bar: Rect, scale: f64, zoom: f64) -> Rect {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let inset =
        |logical: f64| (logical * scale * zoom).round() as i32 - (logical * scale).round() as i32;
    let (side, top, bottom) = (
        inset(PILL_SIDE_PAD_LOGICAL),
        inset(PILL_TOP_PAD_LOGICAL),
        inset(PILL_BOTTOM_PAD_LOGICAL),
    );
    let grow = |len: u32, by: i32| i64::from(len).saturating_sub(i64::from(by)).max(1) as u32;
    Rect {
        x: bar.x.saturating_add(side),
        y: bar.y.saturating_add(top),
        w: grow(bar.w, side.saturating_mul(2)),
        h: grow(bar.h, top.saturating_add(bottom)),
    }
}

fn place_popover(
    bar: Rect,
    work: Rect,
    scale: f64,
    content: (f64, f64),
) -> AppResult<PopoverPlacement> {
    if work.w == 0 || work.h == 0 {
        return Err("모니터 없음".into());
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let px = |logical: f64| (logical * scale).round() as i32;
    let band_w = ((POPOVER_LOGICAL.0 * scale).ceil() as u32).clamp(1, work.w);
    let band_h = ((POPOVER_LOGICAL.1 * scale).ceil() as u32).clamp(1, work.h);
    let (work_right, work_bottom) = (right_of(work), bottom_of(work));
    let above_edge = bar.y.saturating_add(px(PILL_TOP_PAD_LOGICAL));
    let below_edge = bottom_of(bar).saturating_sub(px(PILL_BOTTOM_PAD_LOGICAL));
    let room_above = above_edge.saturating_sub(work.y).clamp(0, band_h as i32) as u32;
    let room_below = work_bottom
        .saturating_sub(below_edge)
        .clamp(0, band_h as i32) as u32;
    let wanted_h = (content.1 * scale).ceil().max(1.0) as u32;
    let below = wanted_h > room_above && room_below > room_above;
    let max_height = if below { room_below } else { room_above }.max(1);
    let h = wanted_h.min(max_height);
    let w = ((content.0 * scale).ceil().max(1.0) as u32).min(band_w);
    let align_left = right_of(bar).saturating_sub_unsigned(band_w) < work.x;
    let x = if align_left {
        bar.x
    } else {
        right_of(bar).saturating_sub_unsigned(w)
    }
    .clamp(work.x, work_right.saturating_sub_unsigned(w));
    let y = if below {
        below_edge
    } else {
        above_edge.saturating_sub_unsigned(h)
    }
    .clamp(work.y, work_bottom.saturating_sub_unsigned(h));
    let window_x = if align_left {
        x
    } else {
        x.saturating_add_unsigned(w).saturating_sub_unsigned(band_w)
    }
    .clamp(work.x, work_right.saturating_sub_unsigned(band_w));
    let window_y = if below {
        y
    } else {
        y.saturating_add_unsigned(h).saturating_sub_unsigned(band_h)
    }
    .clamp(work.y, work_bottom.saturating_sub_unsigned(band_h));
    Ok(PopoverPlacement {
        bar,
        window: Rect {
            x: window_x,
            y: window_y,
            w: band_w,
            h: band_h,
        },
        region: Rect {
            x: x - window_x,
            y: y - window_y,
            w,
            h,
        },
        below,
        align_left,
        max_height,
        scale,
    })
}

fn resize_region(placement: &PopoverPlacement, content: (f64, f64)) -> Rect {
    let (window, old) = (placement.window, placement.region);
    let w = ((content.0 * placement.scale).ceil().max(1.0) as u32).min(window.w);
    let h = ((content.1 * placement.scale).ceil().max(1.0) as u32)
        .min(placement.max_height)
        .min(window.h);
    let x = if placement.align_left {
        old.x
    } else {
        right_of(old).saturating_sub_unsigned(w)
    };
    let y = if placement.below {
        old.y
    } else {
        bottom_of(old).saturating_sub_unsigned(h)
    };
    Rect {
        x: x.clamp(0, (window.w - w) as i32),
        y: y.clamp(0, (window.h - h) as i32),
        w,
        h,
    }
}

fn next_placement(
    previous: Option<PopoverPlacement>,
    bar: Rect,
    work: Rect,
    scale: f64,
    size: (f64, f64),
) -> Option<PopoverPlacement> {
    let fits = |placed: &PopoverPlacement| {
        (size.1 * placed.scale).ceil().max(1.0) as u32 <= placed.max_height
    };
    match previous.filter(|placed| placed.bar == bar && fits(placed)) {
        Some(placed) => Some(PopoverPlacement {
            region: resize_region(&placed, size),
            ..placed
        }),
        None => place_popover(bar, work, scale, size).ok(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shift {
    Stay,
    Slide,
    Replace,
}

fn popover_shift(old: &PopoverPlacement, new: &PopoverPlacement) -> Shift {
    let same_shape = old.below == new.below
        && old.align_left == new.align_left
        && (old.window.w, old.window.h) == (new.window.w, new.window.h)
        && old.scale == new.scale;
    if !same_shape {
        Shift::Replace
    } else if (old.window.x, old.window.y) != (new.window.x, new.window.y) {
        Shift::Slide
    } else {
        Shift::Stay
    }
}

fn popover_view(p: &Popover, animations: bool) -> PopoverView {
    let mut view = PopoverView {
        panel: p.panel.name(),
        notice: p.notice && p.content.is_some(),
        focused: p.focused,
        animations,
        ..Default::default()
    };
    if let Some(placement) = p.placement {
        let (window, region, scale) = (placement.window, placement.region, placement.scale);
        view.visible = true;
        view.below = placement.below;
        view.align_left = placement.align_left;
        view.inset_x = if placement.align_left {
            f64::from(region.x)
        } else {
            f64::from(window.w as i32 - right_of(region))
        } / scale;
        view.inset_y = if placement.below {
            f64::from(region.y)
        } else {
            f64::from(window.h as i32 - bottom_of(region))
        } / scale;
        view.max_height = f64::from(placement.max_height) / scale;
    }
    view
}

fn hide_popover(
    app: &AppHandle,
    pop: &WebviewWindow,
    handover: Handover,
    previous_foreground: isize,
    focused: &mut bool,
) {
    match handover {
        Handover::Return => {
            native::blur_popover(pop, Some(previous_foreground));
            *focused = false;
        }
        Handover::Carry => *focused = false,
        Handover::Keep => {}
    }
    let _ = native::hide_window(pop);
    let _ = crate::recording::meter(app, "popover", false);
}

fn sync_popover(app: &AppHandle) -> PopoverView {
    let Some(pop) = popover(app) else {
        return PopoverView::default();
    };
    let view = snapshot(app);
    let is_blocked = blocked(app);
    let dragging = native::pill_dragging();
    let bar = pill_target(app, false).ok().flatten();
    let state = app.state::<Mutex<PillWindow>>();
    let (content, previous, wants_focus, mut focused, mut previous_foreground, zoom) = {
        let mut p = state.lock();
        let on_screen =
            p.presence == Presence::Shown && !is_blocked && !p.awaiting_monitor && !dragging;
        let zoom = p.zoom();
        let pv = &mut p.popover;
        let allowed = match pv.panel {
            Panel::None => true,
            Panel::Prefs | Panel::Mini => view.phase == Phase::Idle,
            Panel::Result => view.phase == Phase::Idle && view.last_clip.is_some(),
            Panel::Recovery => view.phase == Phase::Idle && view.recovery.is_some(),
        };
        if !allowed {
            pv.panel = Panel::None;
        }
        if pv.panel == Panel::None {
            pv.wants_focus = false;
        }
        (
            pv.content.filter(|_| on_screen),
            pv.placement,
            pv.wants_focus,
            pv.focused,
            pv.previous_foreground,
            zoom,
        )
    };
    let placement = content.zip(bar).and_then(|(size, bar)| {
        let scale = scale_of(&bar.monitor);
        next_placement(
            previous,
            popover_anchor(bar.rect, scale, zoom),
            bar.monitor.work,
            scale,
            size,
        )
    });
    let shift = previous
        .zip(placement)
        .map(|(old, new)| popover_shift(&old, &new));
    let replaced = shift == Some(Shift::Replace);
    let hides = previous.is_some() && (placement.is_none() || replaced);
    let handover = focus_handover(focused, wants_focus, hides, placement.is_some());
    let own_blur = (handover == Handover::Carry).then(native::suppress_popover_blur);
    let mut refused = false;
    if hides {
        if placement.is_none() {
            hide_popover(app, &pop, handover, previous_foreground, &mut focused);
        } else {
            match handover {
                Handover::Return => {
                    native::blur_popover(&pop, Some(previous_foreground));
                    focused = false;
                }
                Handover::Carry => focused = false,
                Handover::Keep => {}
            }
            let _ = native::hide_window(&pop);
        }
    }
    if let Some(next) = placement {
        if previous.is_none() || replaced {
            if let Ok(hwnd) = pop.hwnd() {
                let _ = native::place_client_rect(hwnd, next.window);
            }
            let _ = native::set_window_region(&pop, Some(next.region));
            let _ = native::show_passive(&pop);
        } else {
            if shift == Some(Shift::Slide) {
                if let Ok(hwnd) = pop.hwnd() {
                    let _ = native::place_client_rect(hwnd, next.window);
                }
            }
            if previous.map(|placed| placed.region) != Some(next.region) {
                let _ = native::set_window_region(&pop, Some(next.region));
            }
        }
        if wants_focus && !focused {
            match native::focus_popover(&pop) {
                Ok(Some(before)) => {
                    focused = true;
                    if handover != Handover::Carry {
                        previous_foreground = before;
                    }
                }
                Ok(None) => refused = true,
                Err(_) => {}
            }
        } else if !wants_focus && focused {
            native::blur_popover(&pop, Some(previous_foreground));
            focused = false;
        }
    }
    drop(own_blur);
    let animations = native::client_animations();
    let (out, changed) = {
        let mut p = state.lock();
        let pv = &mut p.popover;
        pv.placement = placement;
        pv.settle_focus(focused, previous_foreground, refused);
        let mut next = popover_view(pv, animations);
        let changed = pv.published.as_ref() != Some(&next);
        if changed {
            pv.gen = pv.gen.wrapping_add(1);
            pv.published = Some(next.clone());
        }
        next.gen = pv.gen;
        (next, changed)
    };
    if changed {
        for label in ["pill", "popover"] {
            if let Err(e) = app.emit_to(label, "popover-view", &out) {
                log::warn!("popover-view emit failed: {e}");
            }
        }
    }
    out
}

fn popover_hovered(app: &AppHandle) -> bool {
    if native::pill_dragging() {
        return true;
    }
    let placement = app.state::<Mutex<PillWindow>>().lock().popover.placement;
    let over_bar = pill_target(app, false)
        .ok()
        .flatten()
        .is_some_and(|t| native::cursor_in(t.rect));
    over_bar
        || placement.is_some_and(|p| {
            native::cursor_in(Rect {
                x: p.window.x.saturating_add(p.region.x),
                y: p.window.y.saturating_add(p.region.y),
                ..p.region
            })
        })
}

pub fn set_popover_panel(
    app: &AppHandle,
    name: &str,
    focus: bool,
    auto: bool,
) -> AppResult<PopoverView> {
    let panel = Panel::parse(name)?;
    if !(auto && panel == Panel::None && popover_hovered(app)) {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        p.popover.panel = panel;
        p.popover.wants_focus = focus && panel.transient();
    }
    Ok(sync_popover(app))
}

pub fn popover_layout(
    app: &AppHandle,
    width: f64,
    height: f64,
    notice: bool,
) -> AppResult<PopoverView> {
    if !width.is_finite() || !height.is_finite() || width < 0. || height < 0. {
        return Err("창 크기 오류".into());
    }
    {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        p.popover.content = (width > 0. && height > 0.).then_some((width, height));
        p.popover.notice = notice;
    }
    Ok(sync_popover(app))
}

pub fn popover_input_focus(app: &AppHandle, active: bool) -> AppResult<PopoverView> {
    {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        p.popover.wants_focus = active && p.popover.placement.is_some();
    }
    Ok(sync_popover(app))
}

pub fn popover_loaded(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        {
            let state = handle.state::<Mutex<PillWindow>>();
            let mut p = state.lock();
            p.popover.content = None;
            p.popover.notice = false;
            p.popover.published = None;
        }
        sync_popover(&handle);
    });
}

pub fn popover_blurred(app: &AppHandle) {
    let Some(pop) = popover(app) else {
        return;
    };
    if native::is_foreground(&pop) {
        return;
    }
    {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        if !p.popover.focused {
            return;
        }
        p.popover.focused = false;
        p.popover.wants_focus = false;
        if p.popover.panel.transient() {
            p.popover.panel = Panel::None;
        }
    }
    native::blur_popover(&pop, None);
    sync_popover(app);
}

/// Called after every state broadcast (GUI thread): a panel may no longer apply.
pub fn state_changed(app: &AppHandle) {
    if app.try_state::<Mutex<PillWindow>>().is_some() {
        sync_popover(app);
    }
}

/// Native right-click menu of the bar. Items reuse tray menu ids so `commands::dispatch` runs them.
pub fn pill_menu(app: &AppHandle) -> AppResult<()> {
    let w = pill(app)?;
    if native::pill_dragging() {
        return Ok(());
    }
    {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        if p.popover.panel.transient() {
            p.popover.panel = Panel::None;
        }
        p.popover.wants_focus = false;
    }
    sync_popover(app);
    let view = snapshot(app);
    let lang = Language::resolve(&view.settings.language);
    let idle = view.phase == Phase::Idle;
    let menu = Menu::new(app).map_err(err)?;
    let current = normalize_pill_scale(view.settings.pill_scale);
    let sizes =
        Submenu::with_id(app, "pill-scale", pill_scale_title(lang, current), true).map_err(err)?;
    for entry in pill_scale_entries(lang, current) {
        match entry {
            ScaleEntry::Preset { id, label, checked } => sizes
                .append(
                    &CheckMenuItem::with_id(app, id, label, true, checked, None::<&str>)
                        .map_err(err)?,
                )
                .map_err(err)?,
            ScaleEntry::Step { id, label, enabled } => sizes
                .append(&MenuItem::with_id(app, id, label, enabled, None::<&str>).map_err(err)?)
                .map_err(err)?,
            ScaleEntry::Separator => sizes
                .append(&PredefinedMenuItem::separator(app).map_err(err)?)
                .map_err(err)?,
        }
    }
    menu.append(&sizes).map_err(err)?;
    menu.append(&PredefinedMenuItem::separator(app).map_err(err)?)
        .map_err(err)?;
    for (id, label, enabled) in [
        ("settings", lang.text("설정…"), true),
        ("quit", lang.text("끝내기"), idle),
    ] {
        let item = MenuItem::with_id(app, id, label, enabled, None::<&str>).map_err(err)?;
        menu.append(&item).map_err(err)?;
    }
    let previous = native::foreground_window();
    let result = w.popup_menu(&menu).map_err(err);
    native::restore_foreground(&w, previous);
    result
}

#[derive(Debug, PartialEq)]
enum ScaleEntry {
    Preset {
        id: String,
        label: String,
        checked: bool,
    },
    Step {
        id: &'static str,
        label: String,
        enabled: bool,
    },
    Separator,
}

fn percent_of(scale: f64) -> u32 {
    (normalize_pill_scale(scale) * 100.0).round() as u32
}

fn pill_scale_title(lang: Language, current: f64) -> String {
    format!("{} ({}%)", lang.text("알약 크기"), percent_of(current))
}

fn pill_scale_entries(lang: Language, current: f64) -> Vec<ScaleEntry> {
    let now = percent_of(current);
    let step = (PILL_SCALE_STEP * 100.0).round() as u32;
    let mut entries: Vec<ScaleEntry> = PILL_SCALE_PRESETS
        .iter()
        .map(|&(percent, name)| ScaleEntry::Preset {
            id: format!("pill-scale-{percent}"),
            label: format!("{} ({percent}%)", lang.text(name)),
            checked: percent == now,
        })
        .collect();
    entries.push(ScaleEntry::Separator);
    entries.push(ScaleEntry::Step {
        id: "pill-scale-down",
        label: format!("{} (-{step}%)", lang.text("더 작게")),
        enabled: now > percent_of(PILL_SCALE_MIN),
    });
    entries.push(ScaleEntry::Step {
        id: "pill-scale-up",
        label: format!("{} (+{step}%)", lang.text("더 크게")),
        enabled: now < percent_of(PILL_SCALE_MAX),
    });
    entries
}

pub fn pill_scale_for_menu(id: &str, current: f64) -> Option<f64> {
    match id.strip_prefix("pill-scale-")? {
        "down" => Some(step_pill_scale(current, -1)),
        "up" => Some(step_pill_scale(current, 1)),
        preset => PILL_SCALE_PRESETS
            .iter()
            .find(|(percent, _)| percent.to_string() == preset)
            .map(|&(percent, _)| normalize_pill_scale(f64::from(percent) / 100.0)),
    }
}

// ---------- Dragging ----------

pub fn drag_started(app: &AppHandle) {
    let _ = app.emit_to("pill", "pill-drag", serde_json::json!({ "dragging": true }));
    {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        if p.popover.panel.transient() {
            p.popover.panel = Panel::None;
        }
    }
    sync_popover(app);
}

pub fn drag_finished(app: &AppHandle) {
    let finish = || {
        let _ = app.emit_to(
            "pill",
            "pill-drag",
            serde_json::json!({ "dragging": false }),
        );
    };
    let Ok(w) = pill(app) else {
        return finish();
    };
    let shell = app.state::<Shell>();
    let state = app.state::<Mutex<PillWindow>>();
    let dropped = client_rect(&w).ok();
    if let Some(dropped) = dropped {
        let mut p = state.lock();
        p.rest_anchor = Some((right_of(dropped), bottom_of(dropped)));
        p.docked_edge = None;
    }
    if shell.relayout_dirty.load(Ordering::Acquire) {
        refresh_displays(app);
    }
    if let Some(dropped) = dropped {
        let anchor = drop_anchor(dropped, &snapshot(app).monitors);
        state.lock().rest_anchor = Some(anchor);
    }
    redock(app);
    if let Err(e) = apply_pill_layout(app, &w, true) {
        log::warn!("pill drag settle failed: {e}");
    }
    if pill_awaiting_monitor(app) {
        return finish();
    }
    save_anchor(app);
    finish();
    if let Err(e) = update_pill(app, PillAction::Sync) {
        log::warn!("pill drag sync failed: {e}");
    }
}

// ---------- Display changes ----------

pub fn run_display_relayout(app: &AppHandle) {
    refresh_displays(app);
    emit_state_on_main(app, snapshot(app));
}

fn refresh_displays(app: &AppHandle) {
    const MAX_PASSES: usize = 8;
    for _ in 0..MAX_PASSES {
        if native::pill_dragging() {
            break;
        }
        if let Err(e) = refresh_display(app) {
            log::warn!("display relayout failed: {e}");
            break;
        }
        if pill_awaiting_monitor(app) {
            break;
        }
        if !app.state::<Shell>().relayout_dirty.load(Ordering::Acquire) {
            break;
        }
    }
}

fn refresh_display(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    shell.relayout_dirty.swap(false, Ordering::AcqRel);
    let current_monitors =
        monitors(app).inspect_err(|_| shell.relayout_dirty.store(true, Ordering::Release))?;
    let (view, changed) = {
        let mut s = shell.session.lock();
        let changed = !crate::recording::monitors_equal(&s.view.monitors, &current_monitors);
        if changed {
            s.view.display_epoch = s.view.display_epoch.wrapping_add(1);
            s.view.monitors.clone_from(&current_monitors);
        }
        (s.view.clone(), changed)
    };
    if changed && view.phase == Phase::Selecting {
        crate::recording::schedule_selection_refresh(app);
    }
    let was_awaiting = {
        let state = app.state::<Mutex<PillWindow>>();
        let mut p = state.lock();
        if changed {
            p.display_epoch = p.display_epoch.wrapping_add(1);
            p.tab_failed_epoch = None;
        }
        let was_awaiting = p.awaiting_monitor;
        if current_monitors.is_empty() {
            p.monitor_lost(view.settings.hide_mode);
        }
        was_awaiting
    };
    if current_monitors.is_empty() {
        shell.relayout_dirty.store(true, Ordering::Release);
        update_pill(app, PillAction::Sync)?;
        return Ok(());
    }
    if was_awaiting {
        if reset_anchor(app)? {
            update_pill(app, PillAction::Mode)?;
        }
        return Ok(());
    }
    sync_panel_window_themes(app, &view.settings.theme);
    update_pill(app, PillAction::Sync)?;
    Ok(())
}

fn anchored(work: Rect, right: i32, bottom: i32, width: u32, height: u32) -> AppResult<Rect> {
    if work.w == 0 || work.h == 0 {
        return Err("모니터 없음".into());
    }
    let width = width.clamp(1, work.w);
    let height = height.clamp(1, work.h);
    Ok(Rect {
        x: right
            .saturating_sub_unsigned(width)
            .clamp(work.x, work.x.saturating_add_unsigned(work.w - width)),
        y: bottom
            .saturating_sub_unsigned(height)
            .clamp(work.y, work.y.saturating_add_unsigned(work.h - height)),
        w: width,
        h: height,
    })
}

fn floating_bounds(
    work: Rect,
    scale: f64,
    position: Option<(i32, i32)>,
    width: u32,
    height: u32,
) -> AppResult<Rect> {
    let margin = (DEFAULT_MARGIN_LOGICAL * scale.max(1.0)).round() as i32;
    let (right, bottom) = position
        .filter(|&(rx, ry)| {
            native::contains(work, rx.saturating_sub(1), ry.saturating_sub(1))
                || native::contains(work, rx, ry)
        })
        .unwrap_or((
            work.x
                .saturating_add_unsigned(work.w)
                .saturating_sub(margin),
            work.y
                .saturating_add_unsigned(work.h)
                .saturating_sub(margin),
        ));
    anchored(work, right, bottom, width, height)
}

pub fn cleanup_for_exit(app: &AppHandle) {
    let _ = on_gui(app, |_| {
        native::destroy_edge_tab_on_main();
        Ok(())
    });
}

pub fn close_all_for_exit(app: &AppHandle) {
    let handle = app.clone();
    let _ = on_gui(app, move |_| {
        native::destroy_edge_tab_on_main();
        for (_, w) in handle.webview_windows() {
            let _ = w.destroy();
        }
        Ok(())
    });
}

// ---------- Capture & recording overlays (select-*, frame-*, hud-*) ----------

fn ensure_overlay(
    app: &AppHandle,
    label: &str,
    url: String,
    size: (f64, f64),
) -> AppResult<WebviewWindow> {
    if let Some(w) = app.get_webview_window(label) {
        return Ok(w);
    }
    let is_frame = label.starts_with("frame-");
    let is_hud = label.starts_with("hud-");
    let passive = is_frame || is_hud;
    let exclude_capture = is_frame || is_hud;
    let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(Language::resolve(&snapshot(app).settings.language).title(label))
        .inner_size(size.0, size.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(!passive)
        .visible(false)
        .resizable(false)
        .disable_drag_drop_handler()
        .on_navigation(allowed_navigation)
        .additional_browser_args(BROWSER_ARGS)
        .build()
        .map_err(err)?;
    native::harden_webview(&w);
    if let Err(e) = native::protect(&w, passive, exclude_capture) {
        let _ = w.destroy();
        return Err(e);
    }
    if is_frame {
        w.set_ignore_cursor_events(true).map_err(err)?;
    }
    if is_hud {
        let hud_win = w.clone();
        if let Err(e) = on_gui(app, move |_| native::install_passive_subclass(&hud_win)) {
            let _ = w.destroy();
            return Err(e);
        }
    }
    if label.starts_with("select-") {
        let handle = app.clone();
        w.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                crate::commands::dispatch(&handle, "cancel-select");
            }
        });
    }
    Ok(w)
}

fn valid_size(width: f64, height: f64) -> AppResult<()> {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("창 크기 오류".into());
    }
    Ok(())
}

fn current_monitor(w: &WebviewWindow) -> AppResult<tauri::Monitor> {
    w.current_monitor()
        .map_err(err)?
        .or(w.primary_monitor().map_err(err)?)
        .ok_or_else(|| "모니터 없음".into())
}

fn work_rect(m: &tauri::Monitor) -> Rect {
    let a = m.work_area();
    Rect {
        x: a.position.x,
        y: a.position.y,
        w: a.size.width,
        h: a.size.height,
    }
}

fn hud_feedback(w: &WebviewWindow, applied: bool) -> LayoutFeedback {
    let rect = w
        .hwnd()
        .ok()
        .and_then(native::client_rect_screen)
        .unwrap_or_default();
    let m = current_monitor(w).ok();
    let work = m.as_ref().map(work_rect).unwrap_or_default();
    LayoutFeedback {
        width: rect.w,
        height: rect.h,
        scale: m.as_ref().map_or(1., |m| m.scale_factor()),
        pill_scale: PILL_SCALE_DEFAULT,
        work_width: work.w,
        work_height: work.h,
        applied: applied && rect.w > 0 && rect.h > 0 && m.is_some(),
    }
}

/// Pure HUD layout clamp: anchors to the right edge and grows away from the capture target
/// (upward when placed above, downward when placed below), clamped cleanly inside `work`.
fn hud_rect(r: Rect, work: Rect, scale: f64, size: (f64, f64), above: bool) -> Rect {
    let (target_w, target_h) = if scale.is_finite() && scale > 0.0 {
        (
            ((size.0 * scale).ceil() as u32).clamp(1, work.w.max(1)),
            ((size.1 * scale).ceil() as u32).clamp(1, work.h.max(1)),
        )
    } else {
        (r.w.clamp(1, work.w.max(1)), r.h.clamp(1, work.h.max(1)))
    };
    let max_x = work.x + work.w.saturating_sub(target_w) as i32;
    let max_y = work.y + work.h.saturating_sub(target_h) as i32;
    let x =
        r.x.saturating_add(r.w as i32)
            .saturating_sub(target_w as i32)
            .clamp(work.x, max_x);
    let y = if above {
        r.y.saturating_add(r.h as i32)
            .saturating_sub(target_h as i32)
            .clamp(work.y, max_y)
    } else {
        r.y.clamp(work.y, max_y)
    };
    Rect {
        x,
        y,
        w: target_w,
        h: target_h,
    }
}

pub fn hud_layout(
    app: &AppHandle,
    window: WebviewWindow,
    width: f64,
    height: f64,
) -> AppResult<LayoutFeedback> {
    valid_size(width, height)?;
    on_gui(app, move |_| {
        let shell = window.state::<Shell>();
        let (active, above) = {
            let s = shell.session.lock();
            (
                s.hud_label.as_deref() == Some(window.label()),
                s.hud_above_target,
            )
        };
        if !active {
            return Ok(hud_feedback(&window, false));
        }
        let m = current_monitor(&window)?;
        let current = native::client_rect_screen(window.hwnd().map_err(err)?)
            .ok_or_else(|| "작업 처리 실패".to_string())?;
        let target = hud_rect(
            current,
            work_rect(&m),
            m.scale_factor(),
            (width, height),
            above,
        );
        native::place_client_rect(window.hwnd().map_err(err)?, target)?;
        Ok(hud_feedback(&window, true))
    })
}

pub fn hide_selection(app: &AppHandle) {
    for (id, w) in app.webview_windows() {
        if id.starts_with("select-") {
            let _ = native::hide_window(&w);
        }
    }
}

/// Hide, then destroy the HUD and frame: they are only needed while recording.
pub fn hide_recording(app: &AppHandle) {
    let shell = app.state::<Shell>();
    let (hud, frame) = {
        let mut s = shell.session.lock();
        (s.hud_label.take(), s.frame_label.take())
    };
    for id in hud.into_iter().chain(frame) {
        if let Some(w) = app.get_webview_window(&id) {
            let _ = native::hide_window(&w);
            let _ = w.destroy();
        }
    }
    for (id, w) in app.webview_windows() {
        if id.starts_with("hud-") || id.starts_with("frame-") {
            let _ = native::hide_window(&w);
            let _ = w.destroy();
        }
    }
}

pub fn cached_monitors(app: &AppHandle) -> AppResult<Vec<MonitorInfo>> {
    let shell = app.state::<Shell>();
    let empty = shell.session.lock().view.monitors.is_empty();
    if shell.monitors_dirty.swap(false, Ordering::AcqRel) || empty {
        return monitors(app).inspect_err(|_| shell.monitors_dirty.store(true, Ordering::Release));
    }
    let session = shell.session.lock();
    Ok(session.view.monitors.clone())
}

const DISPLAY_CHANGED: &str = "화면 구성이 바뀌어 다시 선택해 주세요";

fn verify_select(w: &WebviewWindow, target: Rect, scale: f64) -> AppResult<()> {
    let hwnd = w.hwnd().map_err(err)?;
    native::place_client_rect(hwnd, target)?;
    if (w.scale_factor().map_err(err)? - scale).abs() > 0.001 {
        return Err(DISPLAY_CHANGED.into());
    }
    Ok(())
}

pub fn select_surface(app: &AppHandle, window: WebviewWindow) -> AppResult<SelectSurface> {
    on_gui(app, move |_| {
        let shell = window.state::<Shell>();
        let (m, epoch) = {
            let s = shell.session.lock();
            let (_, id, _) = s
                .selection_layout
                .iter()
                .find(|(label, _, _)| label == window.label())
                .ok_or(DISPLAY_CHANGED)?;
            let m = s
                .view
                .monitors
                .iter()
                .find(|m| m.id == *id)
                .ok_or(DISPLAY_CHANGED)?;
            (m.clone(), s.view.display_epoch)
        };
        verify_select(&window, m.rect, m.scale)?;
        let client_rect = native::client_rect_screen(window.hwnd().map_err(err)?)
            .ok_or_else(|| "작업 처리 실패".to_string())?;
        if client_rect != m.rect || shell.session.lock().view.display_epoch != epoch {
            return Err(DISPLAY_CHANGED.into());
        }
        Ok(SelectSurface {
            monitor_id: m.id,
            epoch,
            client_rect,
            monitor_rect: m.rect,
            scale: m.scale,
        })
    })
}

pub fn selection(app: &AppHandle, monitors: &[MonitorInfo]) -> AppResult<()> {
    prepare_selection(app, monitors).inspect_err(|_| {
        app.state::<Shell>().session.lock().selection_layout.clear();
        destroy_selection(app);
    })
}

fn destroy_selection(app: &AppHandle) {
    for (id, w) in app.webview_windows() {
        if id.starts_with("select-") {
            let _ = native::hide_window(&w);
            let _ = w.destroy();
        }
    }
}

fn prepare_selection(app: &AppHandle, monitors: &[MonitorInfo]) -> AppResult<()> {
    let point = native::cursor();
    let mut focused = None;
    let shell = app.state::<Shell>();
    let previous = std::mem::take(&mut shell.session.lock().selection_layout);
    let can_reuse = previous.len() == monitors.len()
        && previous.iter().zip(monitors).all(|((label, id, _), m)| {
            id == &m.id
                && app
                    .get_webview_window(label)
                    .is_some_and(|w| w.scale_factor().is_ok_and(|s| (s - m.scale).abs() < 0.001))
        });
    if !can_reuse {
        destroy_selection(app);
    }
    let generation = {
        let mut s = shell.session.lock();
        s.window_gen += 1;
        s.window_gen
    };
    let mut layout = Vec::with_capacity(monitors.len());
    let mut prepared = Vec::with_capacity(monitors.len());
    for (i, m) in monitors.iter().enumerate() {
        let mut url = tauri::Url::parse("http://localhost/select.html").map_err(err)?;
        url.query_pairs_mut().append_pair("m", &m.id);
        let page = format!("select.html?{}", url.query().unwrap_or(""));
        let mut label = if can_reuse {
            previous[i].0.clone()
        } else {
            format!("select-{generation}-{i}")
        };
        let mut w = ensure_overlay(app, &label, page.clone(), (400., 300.))?;
        for attempt in 0..=1 {
            let win = w.clone();
            let (rect, scale) = (m.rect, m.scale);
            let placed = on_gui(app, move |_| {
                native::prepare_hidden_selection(&win)?;
                verify_select(&win, rect, scale)
            });
            match placed {
                Ok(()) => break,
                Err(e) if attempt == 1 => return Err(e),
                Err(_) => {
                    let _ = native::hide_window(&w);
                    let _ = w.destroy();
                    label = format!("select-{generation}-{i}-retry");
                    w = ensure_overlay(app, &label, page.clone(), (400., 300.))?;
                }
            }
        }
        if focused.is_none() || point.is_some_and(|(x, y)| native::contains(m.rect, x, y)) {
            focused = Some(w.clone());
        }
        prepared.push((w, m.rect, m.scale));
        layout.push((label, m.id.clone(), m.rect));
    }
    let focused = focused.ok_or("모니터 없음")?;
    let expected = monitors.to_vec();
    on_gui(app, move |_| {
        let phase = {
            let shell = focused.state::<Shell>();
            let mut s = shell.session.lock();
            if !selecting(s.view.phase)
                || !crate::recording::monitors_equal(&s.view.monitors, &expected)
            {
                return Err(DISPLAY_CHANGED.into());
            }
            s.selection_layout = layout;
            s.view.phase
        };
        for (win, rect, scale) in prepared {
            native::show_passive(&win)?;
            verify_select(&win, rect, scale)?;
        }
        if phase != Phase::Countdown {
            focused.set_focus().map_err(err)?;
        }
        Ok(())
    })
}

pub fn target_rect(t: &Target) -> Rect {
    match t {
        Target::Region { rect, .. }
        | Target::Window { rect, .. }
        | Target::Monitor { rect, .. } => *rect,
    }
}

pub fn recording(app: &AppHandle, target: &Target, hint: bool) -> AppResult<()> {
    let v = snapshot(app);
    let r = target_rect(target);
    let m = v
        .monitors
        .iter()
        .max_by_key(|m| {
            let a = m.rect;
            let width = (i64::from(r.x) + i64::from(r.w)).min(i64::from(a.x) + i64::from(a.w))
                - i64::from(r.x.max(a.x));
            let height = (i64::from(r.y) + i64::from(r.h)).min(i64::from(a.y) + i64::from(a.h))
                - i64::from(r.y.max(a.y));
            width.max(0) * height.max(0)
        })
        .ok_or("모니터 없음")?;
    let a = m.work;
    let logical_h = if hint { 104. } else { 76. };
    let width = ((480. * m.scale).ceil() as u32).clamp(1, a.w.max(1));
    let height = ((logical_h * m.scale).ceil() as u32).clamp(1, a.h.max(1));
    let max_x = a.x + a.w.saturating_sub(width) as i32;
    let bottom = a.y + a.h as i32;
    let max_y = a.y + a.h.saturating_sub(height) as i32;
    let target_bottom = r.y + r.h as i32;
    let x = (r.x + r.w as i32 - width as i32).clamp(a.x, max_x);
    let mut above = false;
    let y = if matches!(target, Target::Monitor { .. }) {
        bottom - height as i32 - 8
    } else if target_bottom + 6 + height as i32 <= bottom {
        target_bottom + 6
    } else if r.y - 6 - height as i32 >= a.y {
        above = true;
        r.y - 6 - height as i32
    } else {
        target_bottom - height as i32 - 6
    };
    let win_gen = {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        s.window_gen += 1;
        s.window_gen
    };
    if matches!(target, Target::Region { .. }) && native::capture_exclusion_supported() {
        let frame_label = format!("frame-{win_gen}");
        let w = ensure_overlay(app, &frame_label, "frame.html".into(), (32., 32.))?;
        if native::capture_exclusion_supported() {
            app.state::<Shell>().session.lock().frame_label = Some(frame_label);
            let border = (2.0 * m.scale).ceil().max(1.0) as i32;
            let frame = Rect {
                x: r.x - border,
                y: r.y - border,
                w: r.w + (border as u32) * 2,
                h: r.h + (border as u32) * 2,
            };
            on_gui(app, move |_| {
                let hwnd = w.hwnd().map_err(err)?;
                native::place_client_rect(hwnd, frame)?;
                native::show_passive(&w)?;
                native::place_client_rect(hwnd, frame)
            })?;
        } else {
            let _ = w.destroy();
        }
    }
    let hud_label = format!("hud-{win_gen}");
    let w = ensure_overlay(app, &hud_label, "hud.html".into(), (480., logical_h))?;
    on_gui(app, move |_| {
        {
            let shell = w.state::<Shell>();
            let mut s = shell.session.lock();
            s.hud_label = Some(hud_label);
            s.hud_above_target = above;
        }
        native::place_client_rect(
            w.hwnd().map_err(err)?,
            Rect {
                x,
                y: y.clamp(a.y, max_y),
                w: width,
                h: height,
            },
        )?;
        native::show_passive(&w)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: i32, y: i32, w: u32, h: u32, taskbar: u32, scale: f64) -> MonitorInfo {
        MonitorInfo {
            id: format!("display@{x},{y}"),
            rect: Rect { x, y, w, h },
            work: Rect {
                x,
                y,
                w,
                h: h - taskbar,
            },
            scale,
            primary: x == 0 && y == 0,
        }
    }

    fn ctx(mode: HideMode) -> PillContext {
        PillContext {
            mode,
            phase: Phase::Idle,
            blocked: false,
            dragging: false,
            hovered: false,
            busy: false,
            awaiting_monitor: false,
            tab_failed: false,
            docked: mode == HideMode::Edge,
            restore_manual: false,
            tray_auto: None,
        }
    }

    fn screen_region(p: &PopoverPlacement) -> Rect {
        Rect {
            x: p.window.x + p.region.x,
            y: p.window.y + p.region.y,
            ..p.region
        }
    }

    fn inside(outer: Rect, inner: Rect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && right_of(inner) <= right_of(outer)
            && bottom_of(inner) <= bottom_of(outer)
    }

    const WORK: Rect = Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1040,
    };
    const BAR: Rect = Rect {
        x: 1635,
        y: 948,
        w: 261,
        h: 68,
    };

    fn px(logical: f64, scale: f64, zoom: f64) -> i32 {
        (logical * scale * zoom).round() as i32
    }

    fn at(x: i32, y: i32) -> Rect {
        Rect {
            x,
            y,
            w: 260,
            h: 68,
        }
    }

    #[test]
    fn anchors_to_right_and_bottom_on_negative_coordinate_monitor() {
        let work = Rect {
            x: -1920,
            y: -40,
            w: 1920,
            h: 1040,
        };
        assert_eq!(
            anchored(work, 0, 960, 280, 60).unwrap(),
            Rect {
                x: -280,
                y: 900,
                w: 280,
                h: 60
            }
        );
        assert_eq!(
            anchored(work, -2200, 1500, 80, 40).unwrap(),
            Rect {
                x: -1920,
                y: 960,
                w: 80,
                h: 40
            }
        );
        assert_eq!(anchored(work, 120, 120, u32::MAX, u32::MAX).unwrap(), work);
        assert!(anchored(Rect::default(), 0, 0, 1, 1).is_err());
    }

    #[test]
    fn floating_bounds_scales_default_margin_by_dpi_and_uses_bottom_right_anchor() {
        let work = Rect {
            x: 0,
            y: 0,
            w: 3840,
            h: 2100,
        };
        let default_2x = floating_bounds(work, 2.0, None, 560, 148).unwrap();
        assert_eq!(default_2x.x + default_2x.w as i32, 3840 - 48);
        assert_eq!(default_2x.y + default_2x.h as i32, 2100 - 48);

        let expanded = floating_bounds(work, 1.0, Some((1200, 900)), 280, 420).unwrap();
        let collapsed = floating_bounds(work, 1.0, Some((1200, 900)), 280, 74).unwrap();
        assert_eq!(expanded.x + expanded.w as i32, 1200);
        assert_eq!(expanded.y + expanded.h as i32, 900);
        assert_eq!(collapsed.x + collapsed.w as i32, 1200);
        assert_eq!(collapsed.y + collapsed.h as i32, 900);
    }

    #[test]
    fn clamp_settings_rect_recovers_offscreen_window_after_monitor_disconnect() {
        let primary = display(0, 0, 1920, 1080, 40, 1.0);
        let offscreen = Rect {
            x: 2400,
            y: 200,
            w: 440,
            h: 560,
        };
        let recovered = clamp_settings_rect(offscreen, std::slice::from_ref(&primary)).unwrap();
        assert_eq!(recovered.x, (1920 - 440) / 2);
        assert_eq!(recovered.y, (1040 - 560) / 2);

        let visible = Rect {
            x: 400,
            y: 200,
            w: 440,
            h: 560,
        };
        assert_eq!(
            clamp_settings_rect(visible, std::slice::from_ref(&primary)),
            None
        );
    }

    #[test]
    fn anchor_survives_clamps_and_a_monitor_that_goes_away_for_a_moment() {
        let primary = display(0, 0, 1920, 1080, 48, 1.0);
        let second = display(1920, 0, 1920, 1080, 48, 1.0);
        let anchor = (1896, 72);
        let size = (408.0, 72.0);
        let corner = |r: Rect| (right_of(r), bottom_of(r));

        let both = [primary.clone(), second.clone()];
        let home = rest_rect(
            anchor,
            size,
            monitor_for_anchor(&both, anchor).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!((home.x, home.y), (1488, 0));
        assert_eq!(next_anchor(anchor, corner(home), false, None, true), anchor);

        let only_second = [second.clone()];
        let away_monitor = monitor_for_anchor(&only_second, anchor).unwrap();
        let away = rest_rect(anchor, size, away_monitor, None).unwrap();
        assert_eq!((away.x, away.y), (1920, 0));
        assert_eq!(
            next_anchor(anchor, corner(away), false, None, false),
            anchor
        );

        let back = rest_rect(
            anchor,
            size,
            monitor_for_anchor(&both, anchor).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(back, home);

        assert_eq!(
            next_anchor(anchor, (2328, 142), true, None, true),
            (2328, 142)
        );
        assert_eq!(
            next_anchor((1700, 500), (1920, 500), false, Some(EdgeSide::Right), true),
            (1920, 500)
        );
        assert_eq!(
            next_anchor(
                (1920, 500),
                (3840, 500),
                false,
                Some(EdgeSide::Right),
                false
            ),
            (1920, 500)
        );
    }

    #[test]
    fn rest_rect_never_drifts_when_clamped_near_top_or_left() {
        let m = display(0, 0, 1920, 1080, 40, 1.0);
        let top_anchor = (700, 40);
        let first = rest_rect(top_anchor, (260.0, 68.0), &m, None).unwrap();
        assert_eq!(
            first,
            Rect {
                x: 440,
                y: 0,
                w: 260,
                h: 68
            }
        );
        for _ in 0..8 {
            assert_eq!(
                rest_rect(top_anchor, (260.0, 68.0), &m, None).unwrap(),
                first
            );
        }
    }

    #[test]
    fn monitor_for_anchor_prefers_the_work_area_then_the_nearest_display() {
        let left = display(0, 0, 1920, 1080, 40, 1.0);
        let right = display(1920, 0, 2560, 1440, 48, 1.25);
        let all = [left.clone(), right.clone()];
        assert_eq!(monitor_for_anchor(&all, (1896, 1016)).unwrap().id, left.id);
        assert_eq!(monitor_for_anchor(&all, (1920, 1040)).unwrap().id, left.id);
        assert_eq!(monitor_for_anchor(&all, (4480, 1392)).unwrap().id, right.id);
        assert_eq!(monitor_for_anchor(&all, (900, 1075)).unwrap().id, left.id);
        assert_eq!(monitor_for_anchor(&all, (9000, 700)).unwrap().id, right.id);
        assert!(monitor_for_anchor(&[], (10, 10)).is_none());
    }

    #[test]
    fn update_pill_transitions_follow_mode_phase_blocked_tray_auto_and_dock_guards() {
        use PillAction::*;
        use Presence::*;
        let (floating, tray, edge) = (
            ctx(HideMode::None),
            ctx(HideMode::Tray),
            ctx(HideMode::Edge),
        );

        for from in [Hidden, Shown, Folded] {
            assert_eq!(next_presence(from, ShowManual, tray), Shown);
            assert_eq!(next_presence(from, ShowAuto, tray), Shown);
        }
        assert_eq!(next_presence(Hidden, Toggle, tray), Shown);
        assert_eq!(next_presence(Shown, Toggle, tray), Hidden);
        assert_eq!(next_presence(Folded, Toggle, edge), Hidden);

        assert_eq!(next_presence(Shown, Mode, tray), Hidden);
        assert_eq!(
            next_presence(
                Hidden,
                Mode,
                PillContext {
                    restore_manual: true,
                    ..tray
                }
            ),
            Shown
        );
        assert_eq!(next_presence(Hidden, Mode, floating), Shown);
        assert_eq!(next_presence(Hidden, Mode, edge), Shown);
        assert_eq!(next_presence(Folded, Mode, floating), Shown);

        // Capture blocked forces Hidden for EVERY action.
        let cap_blocked = PillContext {
            blocked: true,
            ..floating
        };
        for action in [
            ShowManual,
            ShowAuto,
            Toggle,
            Fold(false),
            TabOpen,
            Mode,
            Sync,
        ] {
            assert_eq!(next_presence(Shown, action, cap_blocked), Hidden);
        }

        // Tray auto-close token check: stale token or manual pill never hides.
        let auto_tray = PillContext {
            tray_auto: Some(2),
            ..tray
        };
        assert_eq!(next_presence(Shown, TrayHide(Some(2)), auto_tray), Hidden);
        assert_eq!(next_presence(Shown, TrayHide(Some(1)), auto_tray), Shown);
        assert_eq!(next_presence(Shown, TrayHide(Some(2)), tray), Shown);
        assert_eq!(next_presence(Shown, TrayHide(None), tray), Hidden);
        assert_eq!(
            next_presence(
                Shown,
                TrayHide(Some(2)),
                PillContext {
                    busy: true,
                    ..auto_tray
                }
            ),
            Shown
        );

        // Folding needs edge mode + docked + idle + unblocked.
        assert_eq!(next_presence(Shown, Fold(true), edge), Folded);
        assert_eq!(next_presence(Shown, Fold(true), floating), Shown);
        assert_eq!(next_presence(Hidden, Fold(true), edge), Hidden);
        assert_eq!(
            next_presence(
                Shown,
                Fold(true),
                PillContext {
                    phase: Phase::Saving,
                    ..edge
                }
            ),
            Shown
        );
        let inside = PillContext {
            docked: false,
            ..edge
        };
        assert_eq!(next_presence(Shown, Fold(true), inside), Shown);
        for action in [Sync, Fold(true), Mode] {
            assert_eq!(next_presence(Folded, action, inside), Shown);
        }

        // Unfold requests only act on Folded; Tray hidden stays hidden.
        for action in [Fold(false), TabOpen] {
            assert_eq!(next_presence(Folded, action, edge), Shown);
            assert_eq!(next_presence(Hidden, action, tray), Hidden);
        }

        // Pill blocked helper checks all Noknok capture phases.
        assert!(pill_blocked(Phase::Selecting, false));
        assert!(pill_blocked(Phase::Countdown, false));
        assert!(pill_blocked(Phase::Recording, false));
        assert!(pill_blocked(Phase::Paused, false));
        assert!(pill_blocked(Phase::Saving, true));
        assert!(!pill_blocked(Phase::Saving, false));
        assert!(!pill_blocked(Phase::Idle, false));
    }

    #[test]
    fn bar_and_popover_sizes_are_the_compact_ones() {
        assert_eq!(
            DEFAULT_PILL_LOGICAL.1,
            PILL_BAR_HEIGHT_LOGICAL + PILL_TOP_PAD_LOGICAL + PILL_BOTTOM_PAD_LOGICAL
        );
        assert_eq!(PILL_BAR_HEIGHT_LOGICAL, 42.0);
        assert!(DEFAULT_PILL_LOGICAL.0 <= 265.0 + 24.0);
        assert_eq!(POPOVER_LOGICAL, (332., 440.));
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let work = Rect {
                w: 3840,
                h: 2100,
                ..WORK
            };
            for y in [0, 300, 1000, 2032] {
                let bar = Rect { x: 3000, y, ..BAR };
                let placed = place_popover(bar, work, scale, (5000.0, 5000.0)).unwrap();
                let (max_w, max_h) = ((332.0 * scale).ceil() as u32, (440.0 * scale).ceil() as u32);
                assert!(placed.region.w <= max_w && placed.region.h <= max_h);
                assert_eq!((placed.window.w, placed.window.h), (max_w, max_h));
                assert!(placed.max_height <= max_h);
                let grown = resize_region(&placed, (9000.0, 9000.0));
                assert!(grown.w <= max_w && grown.h <= max_h);
            }
        }
    }

    #[test]
    fn popover_flips_above_below_and_aligns_left_right_with_carry_handover() {
        let above = place_popover(BAR, WORK, 1.0, (332.0, 300.0)).unwrap();
        assert!(!above.below && !above.align_left);
        assert_eq!(right_of(screen_region(&above)), right_of(BAR));
        assert_eq!(bottom_of(screen_region(&above)), BAR.y + 12);
        assert!(inside(WORK, above.window) && inside(above.window, screen_region(&above)));

        let top_bar = Rect { y: 6, ..BAR };
        let below = place_popover(top_bar, WORK, 1.0, (332.0, 300.0)).unwrap();
        assert!(below.below && !below.align_left);
        assert_eq!(screen_region(&below).y, bottom_of(top_bar) - 14);

        let left_bar = Rect { x: 0, y: 0, ..BAR };
        let corner = place_popover(left_bar, WORK, 1.0, (332.0, 300.0)).unwrap();
        assert!(corner.align_left && corner.below);
        assert_eq!(screen_region(&corner).x, left_bar.x);

        assert_eq!(focus_handover(true, true, true, true), Handover::Carry);
        assert_eq!(focus_handover(true, true, true, false), Handover::Return);
        assert_eq!(focus_handover(true, false, true, true), Handover::Return);
        assert_eq!(focus_handover(true, true, false, true), Handover::Keep);
        assert_eq!(focus_handover(false, true, true, true), Handover::Keep);
    }

    #[test]
    fn popover_stays_flush_and_slides_at_every_pill_size() {
        let page = (260.0, 68.0);
        for scale in [1.0, 1.5] {
            let m = display(0, 0, 2560, 1440, 40, scale);
            let work = m.work;
            let pad = px(12.0, scale, 1.0);
            for zoom in [0.65, 0.7, 0.85, 1.0, 1.15, 1.25] {
                let bar = rest_rect((2400, 1300), zoomed(page, zoom), &m, None).unwrap();
                let anchor = popover_anchor(bar, scale, zoom);
                if zoom == 1.0 {
                    assert_eq!(anchor, bar);
                }
                let body_right = right_of(bar) - px(PILL_SIDE_PAD_LOGICAL, scale, zoom);
                let body_top = bar.y + px(PILL_TOP_PAD_LOGICAL, scale, zoom);
                let above = place_popover(anchor, work, scale, (332.0, 300.0)).unwrap();
                let region = screen_region(&above);
                assert_eq!(right_of(region) - pad, body_right);
                assert_eq!(bottom_of(region), body_top);
                if zoom != 1.0 {
                    let full = rest_rect((2400, 1300), page, &m, None).unwrap();
                    let before = next_placement(None, full, work, scale, (332.0, 300.0)).unwrap();
                    let after =
                        next_placement(Some(before), anchor, work, scale, (332.0, 300.0)).unwrap();
                    assert_eq!(popover_shift(&before, &after), Shift::Slide);
                }
            }
        }
    }

    #[test]
    fn detect_edge_drop_anchor_and_three_side_edge_tab_geometry() {
        use EdgeSide::*;
        let m = display(0, 0, 1920, 1080, 40, 1.0);
        let work = m.work;
        assert_eq!(detect_edge(at(830, 500), work, 1.0), None);
        let default = floating_bounds(work, 1.0, None, 260, 68).unwrap();
        assert_eq!(detect_edge(default, work, 1.0), None);

        assert_eq!(
            detect_edge(at(1920 - 260 - 18, 500), work, 1.0),
            Some(Right)
        );
        assert_eq!(detect_edge(at(1920 - 260 - 19, 500), work, 1.0), None);
        assert_eq!(detect_edge(at(18, 500), work, 1.0), Some(Left));
        assert_eq!(detect_edge(at(19, 500), work, 1.0), None);
        assert_eq!(detect_edge(at(830, 18), work, 1.0), Some(Top));
        assert_eq!(detect_edge(at(830, 19), work, 1.0), None);
        // Corner ties favor side over top.
        assert_eq!(detect_edge(at(0, 0), work, 1.0), Some(Left));
        assert_eq!(detect_edge(at(1920 - 260, 0), work, 1.0), Some(Right));
        assert_eq!(detect_edge(at(12, 3), work, 1.0), Some(Top));

        // Multi-monitor drop_anchor picks the monitor holding most of the bar.
        let b = display(1920, 0, 1920, 1080, 40, 1.0);
        let both = [m.clone(), b.clone()];
        assert_eq!(drop_anchor(at(1920 - 260 + 12, 500), &both), (1920, 568));
        assert_eq!(
            drop_anchor(at(1920 - 260 + 131, 500), &both),
            (1920 + 260, 568)
        );

        // Top tab width is 48px * pillScale centered on bar.
        let top_bar = rest_rect((1000, 90), zoomed((260.0, 68.0), 1.25), &m, Some(Top)).unwrap();
        let top_tab =
            compute_edge_tab_geometry(top_bar, &m, 1.25, Top, std::slice::from_ref(&m), true);
        assert_eq!((top_tab.side, top_tab.wall, top_tab.length), (Top, 0, 60));
        assert!(top_tab.hover_open);

        // Outer edge check blocks hover_open on shared monitor borders.
        let all = [m.clone(), b.clone()];
        assert!(!outside_edge(&m, &all, Right, 500, 42));
        assert!(outside_edge(&m, &all, Left, 500, 42));
        assert!(outside_edge(&m, &all, Top, 500, 48));
        assert!(outside_edge(&b, &all, Right, 500, 42));
        assert!(!outside_edge(&b, &all, Left, 500, 42));
    }

    #[test]
    fn pill_size_menu_has_presets_and_steps_in_four_languages() {
        use ScaleEntry::*;
        assert_eq!(pill_scale_title(Language::Ko, 0.82), "알약 크기 (82%)");
        assert_eq!(pill_scale_title(Language::En, 0.82), "Pill size (82%)");
        assert_eq!(pill_scale_title(Language::Ja, 0.82), "ピルのサイズ (82%)");
        assert_eq!(pill_scale_title(Language::Zh, 0.82), "悬浮条大小 (82%)");

        let entries = pill_scale_entries(Language::En, 1.0);
        assert_eq!(
            entries[2],
            Preset {
                id: "pill-scale-100".into(),
                label: "Normal (100%)".into(),
                checked: true,
            }
        );
        assert_eq!(pill_scale_for_menu("pill-scale-70", 1.0), Some(0.7));
        assert_eq!(pill_scale_for_menu("pill-scale-85", 1.0), Some(0.85));
        assert_eq!(pill_scale_for_menu("pill-scale-100", 0.65), Some(1.0));
        assert_eq!(pill_scale_for_menu("pill-scale-115", 1.0), Some(1.15));
        assert_eq!(pill_scale_for_menu("pill-scale-down", 1.0), Some(0.95));
        assert_eq!(pill_scale_for_menu("pill-scale-up", 1.0), Some(1.05));
        assert_eq!(pill_scale_for_menu("settings", 1.0), None);
    }

    #[test]
    fn panel_names_round_trip_and_only_hand_opened_panels_are_transient() {
        for name in ["", "prefs", "mini", "result", "recovery"] {
            assert_eq!(Panel::parse(name).unwrap().name(), name);
        }
        assert!(Panel::parse("menu").is_err());
        assert!(Panel::parse("sources").is_err());
        assert!(Panel::Prefs.transient() && Panel::Mini.transient());
        assert!(!Panel::Result.transient() && !Panel::Recovery.transient());
        assert!(!Panel::None.transient());
    }

    #[test]
    fn hud_grows_away_from_target() {
        let r = Rect {
            x: -600,
            y: 220,
            w: 480,
            h: 76,
        };
        let work = Rect {
            x: -1920,
            y: 0,
            w: 1920,
            h: 1040,
        };
        let above = hud_rect(r, work, 1.25, (470., 100.), true);
        let below = hud_rect(r, work, 1.25, (470., 100.), false);
        assert_eq!(above.y + above.h as i32, 296);
        assert_eq!(below.y, 220);
        assert_eq!(above.x + above.w as i32, -120);
    }
}

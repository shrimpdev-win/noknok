use crate::{commands, state};
use nk_types::{AppSnapshot, HideMode, Phase};
use std::sync::OnceLock;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

type Entries = Vec<(&'static str, String, bool)>;

const BASE_ICON_PNG: &[u8] = include_bytes!("../icons/32x32.png");
const RECORDING_BADGE_RGB: [u8; 3] = [0xe0, 0x31, 0x31];
const PAUSED_BADGE_RGB: [u8; 3] = [0xf5, 0x9e, 0x0b];
const WHITE_RGB: [u8; 3] = [0xff, 0xff, 0xff];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayIconState {
    Default,
    Recording,
    Paused,
}

#[derive(Debug, PartialEq, Eq)]
struct InstalledTrayState {
    entries: Entries,
    tooltip: String,
    icon_state: TrayIconState,
}

struct InstalledMenu(parking_lot::Mutex<InstalledTrayState>);

struct TrayIcons {
    width: u32,
    height: u32,
    default: Vec<u8>,
    recording: Vec<u8>,
    paused: Vec<u8>,
}

impl TrayIcons {
    fn image(&'static self, state: TrayIconState) -> Image<'static> {
        let rgba = match state {
            TrayIconState::Default => &self.default,
            TrayIconState::Recording => &self.recording,
            TrayIconState::Paused => &self.paused,
        };
        Image::new(rgba, self.width, self.height)
    }
}

static TRAY_ICONS: OnceLock<TrayIcons> = OnceLock::new();

fn icon_state_for_phase(phase: Phase) -> TrayIconState {
    match phase {
        Phase::Recording => TrayIconState::Recording,
        Phase::Paused => TrayIconState::Paused,
        Phase::Idle | Phase::Selecting | Phase::Countdown | Phase::Saving => TrayIconState::Default,
    }
}

fn blend_over(dst: [u8; 4], src_rgb: [u8; 3], src_alpha: f32) -> [u8; 4] {
    let sa = src_alpha.clamp(0.0, 1.0);
    if sa <= 0.0 {
        return dst;
    }
    if sa >= 1.0 {
        return [src_rgb[0], src_rgb[1], src_rgb[2], 255];
    }
    let da = f32::from(dst[3]) / 255.0;
    let inv_sa = 1.0 - sa;
    let out_a = sa + da * inv_sa;
    if out_a <= 0.0 {
        return [0, 0, 0, 0];
    }
    let mix = |s: u8, d: u8| -> u8 {
        let num = f32::from(s) * sa + f32::from(d) * da * inv_sa;
        (num / out_a).round().clamp(0.0, 255.0) as u8
    };
    [
        mix(src_rgb[0], dst[0]),
        mix(src_rgb[1], dst[1]),
        mix(src_rgb[2], dst[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) * (1.0 - t) + f32::from(y) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn paint_badge_rgba(base_rgba: &[u8], width: u32, height: u32, badge_rgb: [u8; 3]) -> Vec<u8> {
    let mut out = base_rgba.to_vec();
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || out.len() < expected {
        return out;
    }
    let scale = (width.min(height) as f32) / 32.0;
    let inner_r = 4.4 * scale;
    let outer_r = 6.0 * scale;
    let margin = 1.5 * scale;
    let cx = width as f32 - outer_r - margin;
    let cy = height as f32 - outer_r - margin;
    let aa = 0.5_f32;
    let min_x = (cx - outer_r - aa).floor().max(0.0) as u32;
    let max_x = ((cx + outer_r + aa).ceil() as u32).min(width);
    let min_y = (cy - outer_r - aa).floor().max(0.0) as u32;
    let max_y = ((cy + outer_r + aa).ceil() as u32).min(height);

    for y in min_y..max_y {
        let dy = (y as f32 + 0.5) - cy;
        for x in min_x..max_x {
            let dx = (x as f32 + 0.5) - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist >= outer_r + aa {
                continue;
            }
            let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
            let dst = [out[idx], out[idx + 1], out[idx + 2], out[idx + 3]];
            let pixel = if dist <= inner_r - aa {
                [badge_rgb[0], badge_rgb[1], badge_rgb[2], 255]
            } else if dist < inner_r + aa {
                let t = (dist - (inner_r - aa)) / (2.0 * aa);
                let rgb = lerp_rgb(badge_rgb, WHITE_RGB, t);
                [rgb[0], rgb[1], rgb[2], 255]
            } else if dist <= outer_r - aa {
                [WHITE_RGB[0], WHITE_RGB[1], WHITE_RGB[2], 255]
            } else {
                let cov = ((outer_r + aa) - dist) / (2.0 * aa);
                blend_over(dst, WHITE_RGB, cov)
            };
            out[idx..idx + 4].copy_from_slice(&pixel);
        }
    }
    out
}

fn build_tray_icons() -> tauri::Result<TrayIcons> {
    let base = Image::from_bytes(BASE_ICON_PNG)?;
    let width = base.width();
    let height = base.height();
    let default = base.rgba().to_vec();
    let recording = paint_badge_rgba(&default, width, height, RECORDING_BADGE_RGB);
    let paused = paint_badge_rgba(&default, width, height, PAUSED_BADGE_RGB);
    Ok(TrayIcons {
        width,
        height,
        default,
        recording,
        paused,
    })
}

fn tray_icon(state: TrayIconState) -> tauri::Result<Image<'static>> {
    if let Some(icons) = TRAY_ICONS.get() {
        return Ok(icons.image(state));
    }
    let built = build_tray_icons()?;
    let icons = TRAY_ICONS.get_or_init(|| built);
    Ok(icons.image(state))
}

fn tooltip(v: &AppSnapshot) -> String {
    let lang = crate::i18n::Language::resolve(&v.settings.language);
    let name = lang.name();
    let status = match v.phase {
        Phase::Recording => Some(lang.text("녹화 중")),
        Phase::Paused => Some(lang.text("일시정지됨")),
        Phase::Saving => Some(lang.text("저장 중")),
        Phase::Idle | Phase::Selecting | Phase::Countdown => None,
    };
    match status {
        Some(status) => format!("{name} · {status}"),
        None => name.to_owned(),
    }
}

fn entries(v: &AppSnapshot) -> Entries {
    let lang = crate::i18n::Language::resolve(&v.settings.language);
    let k = &v.settings.hotkeys;
    let recording = matches!(v.phase, Phase::Recording | Phase::Paused);
    let disable_start = matches!(
        v.phase,
        Phase::Recording | Phase::Paused | Phase::Countdown | Phase::Saving
    );
    let with_key = |label: &str, key: &str| {
        let key = crate::i18n::display_shortcut(key);
        if key.is_empty() {
            label.to_owned()
        } else {
            format!("{label}  {key}")
        }
    };
    let name = if recording { "정지" } else { "녹화" };
    let mut items = vec![(
        "record",
        with_key(lang.text(name), &k.select),
        v.phase != Phase::Saving,
    )];
    if recording {
        items.push(("cancel-recording", lang.text("녹화 취소").into(), true));
    }
    items.extend([
        (
            "previous",
            with_key(lang.text("이전 영역"), &k.previous),
            !disable_start,
        ),
        (
            "fullscreen",
            with_key(lang.text("모니터 전체"), &k.fullscreen),
            !disable_start,
        ),
    ]);
    if let Some(r) = &v.recovery {
        items.push((
            "recovery",
            lang.text("복구한 녹화 {time} 열기")
                .replace("{time}", &r.label),
            v.phase == Phase::Idle,
        ))
    }
    items.extend([
        (
            "show-pill",
            lang.text("알약 열기").into(),
            matches!(v.phase, Phase::Idle | Phase::Saving),
        ),
        ("folder", lang.text("저장 폴더 열기").into(), true),
        ("settings", lang.text("설정…").into(), true),
        ("quit", lang.text("끝내기").into(), true),
    ]);
    items
}

fn menu(app: &AppHandle, items: &Entries) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    for (id, label, enabled) in items {
        let item = MenuItem::with_id(app, *id, label, *enabled, None::<&str>)?;
        menu.append(&item)?;
    }
    Ok(menu)
}

fn tray_state(v: &AppSnapshot) -> InstalledTrayState {
    InstalledTrayState {
        entries: entries(v),
        tooltip: tooltip(v),
        icon_state: icon_state_for_phase(v.phase),
    }
}

pub fn refresh(app: &AppHandle, v: &AppSnapshot) -> tauri::Result<()> {
    let next = tray_state(v);
    let Some(installed) = app.try_state::<InstalledMenu>() else {
        return Ok(());
    };
    let mut current = installed.0.lock();
    if *current == next {
        return Ok(());
    }
    if let Some(icon) = app.tray_by_id("noknok") {
        if current.icon_state != next.icon_state {
            icon.set_icon(Some(tray_icon(next.icon_state)?))?;
            current.icon_state = next.icon_state;
        }
        if current.tooltip != next.tooltip {
            icon.set_tooltip(Some(&next.tooltip))?;
            current.tooltip = next.tooltip;
        }
        if current.entries != next.entries {
            icon.set_menu(Some(menu(app, &next.entries)?))?;
            current.entries = next.entries;
        }
    }
    Ok(())
}

pub fn init(app: &AppHandle) -> tauri::Result<()> {
    let view = state::snapshot(app);
    let initial = tray_state(&view);
    let menu = menu(app, &initial.entries)?;
    TrayIconBuilder::with_id("noknok")
        .icon(tray_icon(initial.icon_state)?)
        .tooltip(&initial.tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| commands::dispatch(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let app = tray.app_handle();
                let view = state::snapshot(app);
                let action = if !matches!(view.phase, Phase::Recording | Phase::Paused)
                    && view.settings.hide_mode == HideMode::Tray
                {
                    "toggle-pill"
                } else {
                    "record"
                };
                commands::dispatch(app, action);
            }
        })
        .build(app)?;
    app.manage(InstalledMenu(parking_lot::Mutex::new(initial)));
    log::info!("tray: ready");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(phase: Phase, language: &str) -> AppSnapshot {
        let mut v = AppSnapshot {
            phase,
            ..Default::default()
        };
        v.settings.language = language.to_owned();
        v
    }

    fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
        [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
    }

    #[test]
    fn icon_state_maps_phase_to_expected_badge() {
        assert_eq!(
            icon_state_for_phase(Phase::Recording),
            TrayIconState::Recording
        );
        assert_eq!(icon_state_for_phase(Phase::Paused), TrayIconState::Paused);
        assert_eq!(icon_state_for_phase(Phase::Idle), TrayIconState::Default);
        assert_eq!(
            icon_state_for_phase(Phase::Selecting),
            TrayIconState::Default
        );
        assert_eq!(
            icon_state_for_phase(Phase::Countdown),
            TrayIconState::Default
        );
        assert_eq!(icon_state_for_phase(Phase::Saving), TrayIconState::Default);
    }

    #[test]
    fn tooltip_formats_phase_and_language_variants() {
        assert_eq!(tooltip(&snap(Phase::Idle, "ko")), "녹녹");
        assert_eq!(tooltip(&snap(Phase::Selecting, "ko")), "녹녹");
        assert_eq!(tooltip(&snap(Phase::Countdown, "ko")), "녹녹");
        assert_eq!(tooltip(&snap(Phase::Recording, "ko")), "녹녹 · 녹화 중");
        assert_eq!(tooltip(&snap(Phase::Paused, "ko")), "녹녹 · 일시정지됨");
        assert_eq!(tooltip(&snap(Phase::Saving, "ko")), "녹녹 · 저장 중");

        assert_eq!(tooltip(&snap(Phase::Idle, "en")), "Noknok");
        assert_eq!(tooltip(&snap(Phase::Recording, "en")), "Noknok · Recording");
        assert_eq!(tooltip(&snap(Phase::Paused, "en")), "Noknok · Paused");
        assert_eq!(tooltip(&snap(Phase::Saving, "en")), "Noknok · Saving");

        assert_eq!(tooltip(&snap(Phase::Idle, "ja")), "Noknok");
        assert_eq!(tooltip(&snap(Phase::Recording, "ja")), "Noknok · 録画中");
        assert_eq!(tooltip(&snap(Phase::Paused, "ja")), "Noknok · 一時停止中");
        assert_eq!(tooltip(&snap(Phase::Saving, "ja")), "Noknok · 保存中");

        assert_eq!(tooltip(&snap(Phase::Idle, "zh")), "Noknok");
        assert_eq!(tooltip(&snap(Phase::Recording, "zh")), "Noknok · 正在录制");
        assert_eq!(tooltip(&snap(Phase::Paused, "zh")), "Noknok · 已暂停");
        assert_eq!(tooltip(&snap(Phase::Saving, "zh")), "Noknok · 正在保存");
    }

    #[test]
    fn show_bar_only_available_outside_capture() {
        for phase in [
            Phase::Idle,
            Phase::Selecting,
            Phase::Countdown,
            Phase::Recording,
            Phase::Paused,
            Phase::Saving,
        ] {
            let items = entries(&snap(phase, "ko"));
            let show = items.iter().find(|item| item.0 == "show-pill").unwrap();
            assert_eq!(show.2, matches!(phase, Phase::Idle | Phase::Saving));
        }
    }

    #[test]
    fn installed_tray_state_detects_recording_to_paused_transition() {
        let rec = tray_state(&snap(Phase::Recording, "ko"));
        let paused = tray_state(&snap(Phase::Paused, "ko"));
        assert_eq!(rec.entries, paused.entries);
        assert_ne!(rec.tooltip, paused.tooltip);
        assert_ne!(rec.icon_state, paused.icon_state);
        assert_ne!(rec, paused);
    }

    #[test]
    fn badge_rgba_paints_recording_and_paused_dots_with_white_ring() {
        let icons = build_tray_icons().expect("base 32x32 tray PNG should decode");
        assert_eq!(icons.width, 32);
        assert_eq!(icons.height, 32);
        let byte_len = (icons.width * icons.height * 4) as usize;
        assert_eq!(icons.default.len(), byte_len);
        assert_eq!(icons.recording.len(), byte_len);
        assert_eq!(icons.paused.len(), byte_len);

        // Top-left area outside the badge must remain identical to the base icon.
        for (x, y) in [(0, 0), (8, 8), (15, 15), (0, 31)] {
            let base_px = pixel_at(&icons.default, icons.width, x, y);
            assert_eq!(pixel_at(&icons.recording, icons.width, x, y), base_px);
            assert_eq!(pixel_at(&icons.paused, icons.width, x, y), base_px);
        }

        // Badge center (24, 24) has exact vermilion red / amber fill with full opacity.
        assert_eq!(
            pixel_at(&icons.recording, icons.width, 24, 24),
            [0xe0, 0x31, 0x31, 0xff]
        );
        assert_eq!(
            pixel_at(&icons.paused, icons.width, 24, 24),
            [0xf5, 0x9e, 0x0b, 0xff]
        );

        // White ring surrounding the badge dot is opaque white on both icons.
        for (x, y) in [(24, 29), (29, 24), (24, 19), (19, 24)] {
            assert_eq!(
                pixel_at(&icons.recording, icons.width, x, y),
                [0xff, 0xff, 0xff, 0xff]
            );
            assert_eq!(
                pixel_at(&icons.paused, icons.width, x, y),
                [0xff, 0xff, 0xff, 0xff]
            );
        }

        assert_ne!(icons.default, icons.recording);
        assert_ne!(icons.default, icons.paused);
        assert_ne!(icons.recording, icons.paused);

        // Cached static lookup returns valid 32x32 images for every state.
        for state in [
            TrayIconState::Default,
            TrayIconState::Recording,
            TrayIconState::Paused,
        ] {
            let img = tray_icon(state).expect("cached tray icon should load");
            assert_eq!(img.width(), 32);
            assert_eq!(img.height(), 32);
            assert_eq!(img.rgba().len(), byte_len);
        }
    }
}

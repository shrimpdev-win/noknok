use crate::{commands, state};
use nk_types::{AppSnapshot, HideMode, Phase};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

type Entries = Vec<(&'static str, String, bool)>;
struct InstalledMenu(parking_lot::Mutex<Entries>);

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
    let mut items = vec![("record", with_key(lang.text(name), &k.select), true)];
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
pub fn refresh(app: &AppHandle, v: &AppSnapshot) -> tauri::Result<()> {
    let next = entries(v);
    let Some(installed) = app.try_state::<InstalledMenu>() else {
        return Ok(());
    };
    let mut current = installed.0.lock();
    if *current == next {
        return Ok(());
    }
    if let Some(icon) = app.tray_by_id("noknok") {
        icon.set_tooltip(Some(
            crate::i18n::Language::resolve(&v.settings.language).name(),
        ))?;
        icon.set_menu(Some(menu(app, &next)?))?;
        *current = next;
    }
    Ok(())
}
pub fn init(app: &AppHandle) -> tauri::Result<()> {
    let view = state::snapshot(app);
    let items = entries(&view);
    let menu = menu(app, &items)?;
    TrayIconBuilder::with_id("noknok")
        .icon(Image::from_bytes(include_bytes!("../icons/32x32.png"))?)
        .tooltip(crate::i18n::Language::resolve(&view.settings.language).name())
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
    app.manage(InstalledMenu(parking_lot::Mutex::new(items)));
    log::info!("tray: ready");
    Ok(())
}

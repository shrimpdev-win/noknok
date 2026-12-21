use crate::i18n::Language;
use crate::state::{self, ExportKind, Shell};
use nk_output::files;
use nk_types::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

pub fn last(app: &AppHandle) -> AppResult<ClipResult> {
    state::snapshot(app)
        .last_clip
        .ok_or_else(|| "저장된 녹화 없음".into())
}
pub fn dir(s: &Settings) -> PathBuf {
    s.save_dir
        .clone()
        .unwrap_or_else(|| files::default_save_dir_path(Language::resolve(&s.language).name()))
}

fn encode(
    app: &AppHandle,
    raw: &RawClip,
    settings: &Settings,
    format: Format,
    path: PathBuf,
    trim: Option<(u64, u64)>,
    cancel: Option<&AtomicBool>,
) -> AppResult<ClipResult> {
    let kind = app
        .state::<Shell>()
        .session
        .lock()
        .active_export_kind
        .ok_or("작업 처리 실패")?;
    let opts = FinalizeOpts {
        format,
        fps: state::fps(settings, format),
        target_bytes: settings.target_bytes,
        half_size: settings.half_size,
        trim,
        out_path: path,
    };
    let mut clip = nk_output::finalize_with_cancel(
        raw,
        &opts,
        &|progress| {
            let _ = app.emit(
                "saving",
                serde_json::json!({"progress": progress.clamp(0., 1.), "kind": kind.as_str()}),
            );
        },
        cancel,
    )?;
    clip.raw_duration_ms = raw.duration_ms;
    Ok(clip)
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Acquire))
}

pub fn save_raw(
    app: &AppHandle,
    raw: RawClip,
    settings: &Settings,
    cancel: Option<&AtomicBool>,
) -> AppResult<ClipResult> {
    let local_guard = if cancel.is_none() {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        Some(ExportCancelGuard::install(
            app,
            &mut s,
            ExportKind::Recording,
        ))
    } else {
        None
    };
    let cancel = cancel.or_else(|| local_guard.as_ref().map(ExportCancelGuard::token));
    if is_cancelled(cancel) {
        return Err(nk_output::CANCELLED_ERROR.into());
    }
    let format = if raw.has_audio {
        Format::Mp4
    } else {
        state::format(settings)
    };
    let save_dir = files::validate_save_dir(&dir(settings))?;
    if is_cancelled(cancel) {
        return Err(nk_output::CANCELLED_ERROR.into());
    }
    let out = files::next_output_path(
        &save_dir,
        format,
        Language::resolve(&settings.language).name(),
    )
    .map_err(|e| format!("저장 폴더에 쓸 수 없음 ({e})"))?;
    let recovery = raw.path.clone();
    // Preserve capture.mp4 for startup recovery until the output encoder succeeds.
    let staging = recovery.with_file_name("retain.mp4");
    // A failed previous attempt can leave this name hard-linked to the original.
    if staging.try_exists().map_err(|e| e.to_string())? {
        std::fs::remove_file(&staging).map_err(|e| format!("복구용 임시 파일 정리 실패 ({e})"))?;
    }
    if std::fs::hard_link(&recovery, &staging).is_err() {
        std::fs::copy(&recovery, &staging).map_err(|e| format!("복구 원본 보존 실패 ({e})"))?;
    }
    let staging_stamp = std::fs::metadata(&staging).ok().map(|m| {
        (
            m.len(),
            std::os::windows::fs::MetadataExt::last_write_time(&m),
        )
    });
    let mut encode_raw = raw.clone();
    encode_raw.path = staging.clone();
    // Encode from the recovery staging copy first so failures/cancellations keep last/ and last_clip intact.
    let mut clip = match encode(app, &encode_raw, settings, format, out, None, cancel) {
        Ok(clip) => clip,
        Err(e) => {
            let _ = std::fs::remove_file(&staging);
            let _ = std::fs::remove_file(staging.with_file_name("poster.png"));
            return Err(e);
        }
    };
    let kept_raw = match files::keep_as_last(&staging) {
        Ok(path) => path,
        Err(e) => {
            let _ = std::fs::remove_file(&staging);
            let _ = std::fs::remove_file(staging.with_file_name("poster.png"));
            return Err(e);
        }
    };
    let kept_stamp = std::fs::metadata(&kept_raw).ok().map(|m| {
        (
            m.len(),
            std::os::windows::fs::MetadataExt::last_write_time(&m),
        )
    });
    if staging_stamp.is_none() || staging_stamp != kept_stamp {
        nk_output::refresh_poster_stamp(&encode_raw, &kept_raw);
    }
    let kept_poster = kept_raw.with_file_name("poster.png");
    if kept_poster.exists() {
        clip.poster_path = kept_poster;
    }
    clip.raw_path = kept_raw;
    clip.raw_duration_ms = raw.duration_ms;
    files::remove_recovery(&recovery);
    Ok(clip)
}

fn on_export_error(scope: Option<&str>, cancelled: bool) -> state::IdlePill {
    if scope == Some("trim") {
        state::IdlePill::Keep
    } else if cancelled {
        state::IdlePill::Mode
    } else {
        state::IdlePill::Notice
    }
}

pub fn finish(
    app: &AppHandle,
    result: AppResult<ClipResult>,
    rescan_recovery: bool,
    error_scope: Option<&str>,
) -> AppResult<ClipResult> {
    let shell = app.state::<Shell>();
    let _guard = shell.actions.lock();
    let quit_after_save = shell.session.lock().quit_after_save;
    let is_cancelled = matches!(&result, Err(e) if e == nk_output::CANCELLED_ERROR);
    if !quit_after_save && ((result.is_err() && !is_cancelled) || rescan_recovery) {
        let recovery = files::scan_recovery();
        shell.session.lock().view.recovery = recovery;
    } else if !quit_after_save {
        let existing_path = shell
            .session
            .lock()
            .view
            .recovery
            .as_ref()
            .map(|item| item.raw.path.clone());
        if let Some(path) = existing_path {
            if !path.exists() {
                let mut s = shell.session.lock();
                if s.view
                    .recovery
                    .as_ref()
                    .is_some_and(|item| item.raw.path == path)
                {
                    s.view.recovery = None;
                }
            }
        }
    }
    let published = match result {
        Ok(mut clip) => {
            if shell.session.lock().view.settings.auto_copy {
                match files::copy_files(std::slice::from_ref(&clip.path)) {
                    Ok(()) => clip.copied = true,
                    Err(e) => {
                        state::error(app, "clipboard", e);
                    }
                }
            }
            if quit_after_save {
                let prev = {
                    let mut s = shell.session.lock();
                    s.view.phase = Phase::Idle;
                    s.view.last_clip.take()
                };
                if let Some(old) = prev {
                    for path in [&old.path, &old.raw_path, &old.poster_path] {
                        let _ = app.asset_protocol_scope().forbid_file(path);
                    }
                }
                Ok(clip)
            } else {
                let (rev, prev) = {
                    let mut s = shell.session.lock();
                    s.clip_revision += 1;
                    (s.clip_revision, s.view.last_clip.clone())
                };
                clip.revision = rev;
                if let Some(old) = prev {
                    let keep = [&clip.path, &clip.raw_path, &clip.poster_path];
                    for path in [&old.path, &old.raw_path, &old.poster_path] {
                        if !keep.contains(&path) {
                            let _ = app.asset_protocol_scope().forbid_file(path);
                        }
                    }
                }
                for path in [&clip.path, &clip.raw_path, &clip.poster_path] {
                    let _ = app.asset_protocol_scope().allow_file(path);
                }
                let warning = {
                    let mut s = shell.session.lock();
                    s.view.last_clip = Some(clip.clone());
                    s.capture_warning.take()
                };
                state::set_idle_show_pill(app, true);
                let _ = app.emit("clip-ready", &clip);
                // The pill clears notices when handling clip-ready.
                if let Some(message) = warning {
                    state::error(app, "capture", message);
                }
                Ok(clip)
            }
        }
        Err(e) if e == nk_output::CANCELLED_ERROR => {
            if quit_after_save {
                shell.session.lock().view.phase = Phase::Idle;
            } else {
                state::reset_idle(app, on_export_error(error_scope, true));
            }
            Err(e)
        }
        Err(e) => {
            shell.session.lock().quit_after_save = false;
            state::reset_idle(app, on_export_error(error_scope, false));
            let (code, detail) = if e.contains("파일이 다른 프로그램에서 사용 중") {
                ("file-in-use", "파일이 다른 프로그램에서 사용 중")
            } else if e.starts_with("저장 폴더") {
                ("save-dir", e.as_str())
            } else {
                ("encode", e.as_str())
            };
            Err(state::error_in(app, error_scope, code, detail))
        }
    };
    if shell.session.lock().quit_after_save {
        crate::commands::shutdown_app(app);
    }
    published
}

pub(crate) struct ExportCancelGuard {
    app: AppHandle,
    token: Arc<AtomicBool>,
}

impl ExportCancelGuard {
    pub(crate) fn install(app: &AppHandle, s: &mut state::Session, kind: ExportKind) -> Self {
        s.active_export_kind = Some(kind);
        let token = Arc::new(AtomicBool::new(false));
        s.active_export_cancel = Some(token.clone());
        Self {
            app: app.clone(),
            token,
        }
    }

    pub(crate) fn token(&self) -> &AtomicBool {
        self.token.as_ref()
    }
}

impl Drop for ExportCancelGuard {
    fn drop(&mut self) {
        let shell = self.app.state::<Shell>();
        let mut s = shell.session.lock();
        if s.active_export_cancel
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &self.token))
        {
            s.active_export_cancel = None;
            s.active_export_kind = None;
        }
    }
}

struct ExportPhaseGuard {
    app: AppHandle,
    completed: bool,
    error_scope: Option<&'static str>,
}

impl ExportPhaseGuard {
    fn new(app: AppHandle, error_scope: Option<&'static str>) -> Self {
        Self {
            app,
            completed: false,
            error_scope,
        }
    }

    fn disarm(&mut self) {
        self.completed = true;
    }
}

impl Drop for ExportPhaseGuard {
    fn drop(&mut self) {
        if !self.completed {
            log::error!("export job panicked before finishing; resetting phase to Idle");
            let shell = self.app.state::<Shell>();
            let _guard = shell.actions.lock();
            shell.session.lock().quit_after_save = false;
            state::reset_idle(&self.app, on_export_error(self.error_scope, false));
            state::error_in(
                &self.app,
                self.error_scope,
                "encode",
                "파일을 저장할 수 없음",
            );
        }
    }
}

pub enum Export {
    Trim(u64, u64, bool),
    Mp4,
    Recovery,
}
pub fn export(app: &AppHandle, job: Export) -> AppResult<ClipResult> {
    let error_scope = matches!(job, Export::Trim(..)).then_some("trim");
    let shell = app.state::<Shell>();
    let (view, cancel_guard) = {
        let _guard = shell.actions.lock();
        let mut s = shell.session.lock();
        if s.view.phase != Phase::Idle {
            drop(s);
            drop(_guard);
            return Err(state::error_in(
                app,
                error_scope,
                "other",
                "진행 중인 작업이 있음",
            ));
        }
        s.view.phase = Phase::Saving;
        let kind = match &job {
            Export::Trim(..) => ExportKind::Trim,
            Export::Mp4 => ExportKind::Mp4,
            Export::Recovery => ExportKind::Recovery,
        };
        let cancel_guard = ExportCancelGuard::install(app, &mut s, kind);
        let v = s.view.clone();
        drop(s);
        state::publish(app);
        (v, cancel_guard)
    };
    let mut phase_guard = ExportPhaseGuard::new(app.clone(), error_scope);
    let is_recovery = matches!(job, Export::Recovery);
    let result = (|| match job {
        Export::Recovery => {
            let item = view.recovery.ok_or("복구할 녹화 없음")?;
            let raw_meta = item.raw.clone();
            let mut clip = save_raw(app, item.raw, &view.settings, Some(cancel_guard.token()))?;
            if !is_cancelled(Some(cancel_guard.token())) {
                let staging = clip.raw_path.with_file_name("recovered.mp4");
                let prepared = if clip.format == Format::Mp4
                    && !view.settings.half_size
                    && view.settings.target_bytes.is_none()
                {
                    std::fs::copy(&clip.path, &staging)
                        .map(|_| nk_output::refresh_poster_stamp(&raw_meta, &staging))
                        .map_err(|e| e.to_string())
                } else {
                    let mut repair_src = raw_meta;
                    repair_src.path = clip.raw_path.clone();
                    nk_output::repair_to_seekable_mp4(&repair_src, &staging)
                };
                match prepared.and_then(|_| files::keep_as_last(&staging)) {
                    Ok(clean_raw) => {
                        let new_poster = clean_raw.with_file_name("poster.png");
                        if new_poster.exists() {
                            clip.poster_path = new_poster;
                        }
                        clip.raw_path = clean_raw;
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&staging);
                        log::warn!("recovery clean raw copy skipped: {e}");
                    }
                }
            }
            Ok(clip)
        }
        Export::Trim(start, end, save_as_new) => {
            let clip = view.last_clip.ok_or("저장된 녹화 없음")?;
            let raw = nk_output::probe(&clip.raw_path)?;
            if end > raw.duration_ms.saturating_add(250) {
                return Err("자를 시간 범위 오류".into());
            }
            let end = end.min(raw.duration_ms);
            if start >= end {
                return Err("자를 시간 범위 오류".into());
            }
            if is_cancelled(Some(cancel_guard.token())) {
                return Err(nk_output::CANCELLED_ERROR.into());
            }
            let folder = files::validate_save_dir(clip.path.parent().ok_or("저장 폴더 없음")?)?;
            let out_path = if save_as_new {
                files::next_output_path(
                    &folder,
                    clip.format,
                    Language::resolve(&view.settings.language).name(),
                )?
            } else {
                let file_name = clip.path.file_name().ok_or("저장 폴더 경로 오류")?;
                folder.join(file_name)
            };
            // finalize atomically publishes its temporary output at this path.
            encode(
                app,
                &raw,
                &view.settings,
                clip.format,
                out_path,
                Some((start, end)),
                Some(cancel_guard.token()),
            )
        }
        Export::Mp4 => {
            let clip = view.last_clip.ok_or("저장된 녹화 없음")?;
            let raw = nk_output::probe(&clip.raw_path)?;
            if is_cancelled(Some(cancel_guard.token())) {
                return Err(nk_output::CANCELLED_ERROR.into());
            }
            let folder = files::validate_save_dir(clip.path.parent().ok_or("저장 폴더 없음")?)?;
            let path = files::next_output_path(
                &folder,
                Format::Mp4,
                Language::resolve(&view.settings.language).name(),
            )?;
            encode(
                app,
                &raw,
                &view.settings,
                Format::Mp4,
                path,
                None,
                Some(cancel_guard.token()),
            )
        }
    })();
    drop(cancel_guard);
    let finished = finish(app, result, is_recovery, error_scope);
    phase_guard.disarm();
    finished
}

pub fn discard(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let v = state::snapshot(app);
    if v.phase != Phase::Idle {
        return Ok(());
    }
    if let Some(item) = v.recovery {
        files::remove_recovery(&item.raw.path);
        if Path::new(&item.raw.path).exists() {
            return Err("복구 녹화를 지울 수 없음".into());
        }
        shell.session.lock().view.recovery = files::scan_recovery();
        state::publish(app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{on_export_error, state::IdlePill};

    #[test]
    fn trim_errors_and_cancellation_keep_existing_visibility() {
        assert_eq!(on_export_error(Some("trim"), false), IdlePill::Keep);
        assert_eq!(on_export_error(Some("trim"), true), IdlePill::Keep);
        assert_eq!(on_export_error(None, false), IdlePill::Notice);
        assert_eq!(on_export_error(None, true), IdlePill::Mode);
    }
}

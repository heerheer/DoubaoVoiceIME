use doubao_voice_asr::{smart, AsrError, AsrSession, SmartOutcome};
use doubao_voice_audio::AudioSink;
use doubao_voice_core::{apply_hotwords, format_text, load_hotwords, Config};
use doubao_voice_ui::OverlayController;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError, Sender},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PREVIEW_POLL_INTERVAL: Duration = Duration::from_millis(60);

/// Non-blocking audio sink that queues PCM chunks over an `mpsc` channel to a
/// dedicated feeder thread driving an active `AsrSession`.
pub struct SessionAudioSink {
    tx: Mutex<Option<Sender<Vec<u8>>>>,
    cancelled: Arc<AtomicBool>,
    latest_preview: Arc<Mutex<String>>,
}

impl AudioSink for SessionAudioSink {
    fn push(&self, pcm_bytes: &[u8]) {
        if self.cancelled.load(Ordering::Relaxed) || pcm_bytes.is_empty() {
            return;
        }
        if let Ok(guard) = self.tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(pcm_bytes.to_vec());
            }
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub struct SessionHandle {
    sink: Arc<SessionAudioSink>,
    worker: Option<JoinHandle<Result<String, AsrError>>>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl SessionAudioSink {
    pub fn start(session: Box<dyn AsrSession>) -> (Arc<Self>, SessionHandle) {
        Self::start_with_overlay(session, None, false)
    }

    pub fn start_with_overlay(
        mut session: Box<dyn AsrSession>,
        overlay: Option<OverlayController>,
        show_preview: bool,
    ) -> (Arc<Self>, SessionHandle) {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let latest_preview = Arc::new(Mutex::new(String::new()));
        let cancel_flag = Arc::clone(&cancelled);
        let latest_ref = Arc::clone(&latest_preview);

        let worker = thread::spawn(move || {
            let mut last_poll: Option<Instant> = None;
            let mut last_preview = String::new();

            let mut poll_preview = |sess: &dyn AsrSession, force: bool| {
                let now = Instant::now();
                if !force {
                    if let Some(prev) = last_poll {
                        if now.saturating_duration_since(prev) < PREVIEW_POLL_INTERVAL {
                            return;
                        }
                    }
                }
                last_poll = Some(now);
                if let Some(text) = sess.interim_text() {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && trimmed != last_preview {
                        last_preview = trimmed.to_string();
                        if let Ok(mut g) = latest_ref.lock() {
                            *g = last_preview.clone();
                        }
                        if show_preview {
                            if let Some(ov) = overlay.as_ref() {
                                ov.set_preview(last_preview.clone());
                            }
                        }
                    }
                }
            };

            loop {
                match rx.recv_timeout(PREVIEW_POLL_INTERVAL) {
                    Ok(chunk) => {
                        if cancel_flag.load(Ordering::Relaxed) {
                            session.cancel();
                            return Err(AsrError::EmptyResult);
                        }
                        let _ = session.push_pcm(&chunk);
                        poll_preview(&*session, false);
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if cancel_flag.load(Ordering::Relaxed) {
                            session.cancel();
                            return Err(AsrError::EmptyResult);
                        }
                        poll_preview(&*session, true);
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            if cancel_flag.load(Ordering::Relaxed) {
                session.cancel();
                Err(AsrError::EmptyResult)
            } else {
                session.finish()
            }
        });

        let sink = Arc::new(Self {
            tx: Mutex::new(Some(tx)),
            cancelled,
            latest_preview,
        });
        let handle = SessionHandle {
            sink: Arc::clone(&sink),
            worker: Some(worker),
        };
        (sink, handle)
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
impl SessionHandle {
    pub fn latest_preview(&self) -> Option<String> {
        self.sink.latest_preview.lock().ok().and_then(|g| {
            let trimmed = g.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
    }

    pub fn finish(mut self) -> Result<String, AsrError> {
        if let Ok(mut guard) = self.sink.tx.lock() {
            guard.take();
        }
        match self.worker.take() {
            Some(handle) => handle
                .join()
                .unwrap_or_else(|_| Err(AsrError::Protocol("session thread panicked".to_string()))),
            None => Err(AsrError::EmptyResult),
        }
    }

    pub fn cancel(mut self) {
        self.sink.cancelled.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.sink.tx.lock() {
            guard.take();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Applies formatting, hotword replacement, and optional smart text organization,
/// invoking `on_polishing` right before calling the smart organization endpoint.
pub fn postprocess_text_with_stage<F>(
    raw_text: &str,
    cfg: &Config,
    hotwords_path: &Path,
    on_polishing: F,
) -> String
where
    F: FnOnce(),
{
    let rules = load_hotwords(hotwords_path);
    let mut formatted = apply_hotwords(
        &format_text(
            raw_text,
            cfg.punctuation_mode,
            cfg.paragraph_mode,
            cfg.short_punct_chars,
        ),
        &rules,
    );
    if cfg.smart_text && !formatted.trim().is_empty() {
        on_polishing();
        if let Ok(SmartOutcome::Rewritten(rewritten)) = smart::organize(&formatted, 15) {
            formatted = apply_hotwords(&rewritten, &rules);
        }
    }
    formatted
}

/// Applies formatting, hotword replacement, and optional smart text organization.
pub fn postprocess_text(raw_text: &str, cfg: &Config, hotwords_path: &Path) -> String {
    postprocess_text_with_stage(raw_text, cfg, hotwords_path, || {})
}

#[cfg(windows)]
mod win {
    use super::{postprocess_text_with_stage, SessionAudioSink, SessionHandle};
    use crate::cli::CliArgs;
    use crate::state::{AppEffect, AppEvent, AppState};
    use doubao_voice_asr::{create_engine, AsrError};
    use doubao_voice_audio::{MicCapture, PeakMeter};
    use doubao_voice_core::config::MicMode;
    use doubao_voice_core::{
        append_log, Config, VoiceMode, APP_DISPLAY_NAME, APP_NAME, APP_RELEASE, DEFAULT_HOTKEY,
    };
    use doubao_voice_ui::{run_overlay, settings_window_title, OverlayController};
    use doubao_voice_win_platform::autostart;
    use doubao_voice_win_platform::hooks::{self, HookEvent};
    use doubao_voice_win_platform::media_mute::MediaMuter;
    use doubao_voice_win_platform::overlay::FloatButtonHandle;
    use doubao_voice_win_platform::tray::{self, TrayAction};
    use doubao_voice_win_platform::win32::{self, SingleInstance};
    use doubao_voice_win_platform::HotkeySpec;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    const SINGLE_INSTANCE_MUTEX: &str = "Local\\DouNaiTypeless_SingleInstance";

    enum DaemonEvent {
        Hook(HookEvent),
        Tray(TrayAction),
        ConfigFileChanged,
        FloatToggle,
        RecognizeFinished,
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    fn mic_device_name(cfg: &Config) -> Option<String> {
        cfg.mic_device
            .as_ref()
            .and_then(|v| v.get("name"))
            .and_then(|n| n.as_str())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    fn open_mic(cfg: &Config, meter: &Arc<PeakMeter>, log_dir: &Path) -> Option<MicCapture> {
        let dev = mic_device_name(cfg);
        match MicCapture::open(dev.as_deref(), Arc::clone(meter)) {
            Ok(mic) => Some(mic),
            Err(err) => {
                let msg = format!("mic open failed: {err}");
                eprintln!("warning: {msg}");
                append_log(log_dir, &msg);
                None
            }
        }
    }

    fn parse_hotkey(raw: &str) -> HotkeySpec {
        HotkeySpec::parse(raw)
            .or_else(|| HotkeySpec::parse(DEFAULT_HOTKEY))
            .expect("valid default hotkey")
    }

    fn parse_commit_key(raw: &str) -> Option<doubao_voice_win_platform::TriggerKey> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        HotkeySpec::parse(trimmed).map(|s| s.trigger)
    }

    fn build_hook_config(cfg: &Config) -> hooks::HookConfig {
        hooks::HookConfig {
            spec: parse_hotkey(&cfg.hotkey),
            commit_key: parse_commit_key(&cfg.commit_key),
            allow_both_alt: cfg.allow_both_alt,
            ignored_apps: cfg.ignored_apps.clone(),
        }
    }

    fn file_modified_time(path: &Path) -> Option<SystemTime> {
        std::fs::metadata(path).and_then(|m| m.modified()).ok()
    }

    fn spawn_settings_window() {
        if win32::focus_window_by_title(&settings_window_title()) {
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Err(err) = Command::new(exe).arg("--settings").spawn() {
                eprintln!("warning: failed to spawn --settings window: {err}");
            }
        }
    }

    fn finalize_and_inject(
        raw: &str,
        args: &CliArgs,
        cfg: &Config,
        hotwords_path: &Path,
        log_dir: &Path,
        overlay: Option<&OverlayController>,
    ) {
        let ov_polish = overlay.cloned();
        let show_ov = cfg.show_overlay;
        let text = postprocess_text_with_stage(raw, cfg, hotwords_path, || {
            if show_ov {
                if let Some(ov) = ov_polish.as_ref() {
                    ov.set_processing(true);
                }
            }
        });
        if text.trim().is_empty() {
            if cfg.show_overlay {
                if let Some(ov) = overlay {
                    ov.set_error("未检测到声音");
                }
            }
        } else if args.no_inject {
            let msg = format!("result (no-inject): {text}");
            println!("{msg}");
            append_log(log_dir, &msg);
            if let Some(ov) = overlay {
                if cfg.show_overlay && cfg.done_tip {
                    ov.set_done(Some("已识别".to_string()));
                } else {
                    ov.hide();
                }
            }
        } else {
            let ok = win32::inject_text(args.inject, &text, cfg.clipboard_backup);
            let msg = format!("inject ok={ok} len={}", text.chars().count());
            append_log(log_dir, &msg);
            if args.verbose {
                println!("{msg} text={text}");
            }
            if let Some(ov) = overlay {
                if cfg.show_overlay && cfg.done_tip {
                    ov.set_done(Some(if ok { "已输入" } else { "已复制" }.to_string()));
                } else {
                    ov.hide();
                }
            }
        }
    }

    fn spawn_commit_preview_and_inject(
        preview: String,
        args: &CliArgs,
        cfg: &Config,
        hotwords_path: &Path,
        log_dir: &Path,
        overlay: Option<&OverlayController>,
        tx: &mpsc::Sender<DaemonEvent>,
    ) {
        if let Some(ov) = overlay {
            if cfg.show_overlay {
                ov.set_processing(cfg.smart_text);
            }
        }
        let args = args.clone();
        let cfg = cfg.clone();
        let hotwords_path = hotwords_path.to_path_buf();
        let log_dir = log_dir.to_path_buf();
        let overlay = overlay.cloned();
        let done_tx = tx.clone();

        thread::spawn(move || {
            finalize_and_inject(&preview, &args, &cfg, &hotwords_path, &log_dir, overlay.as_ref());
            let _ = done_tx.send(DaemonEvent::RecognizeFinished);
        });
    }

    fn spawn_finish_and_inject(
        handle: SessionHandle,
        args: &CliArgs,
        cfg: &Config,
        hotwords_path: &Path,
        log_dir: &Path,
        overlay: Option<&OverlayController>,
        tx: &mpsc::Sender<DaemonEvent>,
    ) {
        if let Some(ov) = overlay {
            if cfg.show_overlay {
                ov.set_processing(false);
            }
        }
        let args = args.clone();
        let cfg = cfg.clone();
        let hotwords_path = hotwords_path.to_path_buf();
        let log_dir = log_dir.to_path_buf();
        let overlay = overlay.cloned();
        let done_tx = tx.clone();

        thread::spawn(move || {
            match handle.finish() {
                Ok(raw) => {
                    finalize_and_inject(
                        &raw,
                        &args,
                        &cfg,
                        &hotwords_path,
                        &log_dir,
                        overlay.as_ref(),
                    );
                }
                Err(AsrError::EmptyResult) => {
                    if cfg.show_overlay {
                        if let Some(ov) = overlay.as_ref() {
                            ov.set_error("未检测到声音");
                        }
                    }
                }
                Err(err) => {
                    let msg = format!("asr error: {err}");
                    append_log(&log_dir, &msg);
                    if args.verbose {
                        eprintln!("{msg}");
                    }
                    if cfg.show_overlay {
                        if let Some(ov) = overlay.as_ref() {
                            ov.set_error("识别失败");
                        }
                    }
                }
            }
            let _ = done_tx.send(DaemonEvent::RecognizeFinished);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn start_capture(
        args: &CliArgs,
        cfg: &Config,
        meter: &Arc<PeakMeter>,
        mic: &mut Option<MicCapture>,
        muter: &mut MediaMuter,
        overlay: Option<&OverlayController>,
        float_btn: Option<&FloatButtonHandle>,
        log_dir: &Path,
    ) -> Option<SessionHandle> {
        if mic.is_none() {
            *mic = open_mic(cfg, meter, log_dir);
        }
        let kind = args.engine.unwrap_or(cfg.asr_engine);
        match create_engine(kind).and_then(|e| e.start_session()) {
            Ok(sess) => {
                if cfg.media_mute {
                    let muted = muter.mute_playing();
                    if args.verbose {
                        println!("muted {muted} audio session(s)");
                    }
                }
                let show_preview = cfg.show_overlay && cfg.live_preview;
                let (sink, handle) =
                    SessionAudioSink::start_with_overlay(sess, overlay.cloned(), show_preview);
                if let Some(m) = mic.as_ref() {
                    m.attach(sink);
                }
                if let Some(ov) = overlay {
                    if cfg.show_overlay {
                        let badge = (cfg.voice_mode == VoiceMode::HandsFree)
                            .then(|| "免按".to_string());
                        ov.set_recording(badge);
                    }
                }
                if let Some(btn) = float_btn {
                    btn.set_recording(true);
                }
                let msg = format!("recording started (engine={kind})");
                append_log(log_dir, &msg);
                if args.verbose {
                    println!("{msg}");
                }
                Some(handle)
            }
            Err(err) => {
                let msg = format!("start session error: {err}");
                eprintln!("{msg}");
                append_log(log_dir, &msg);
                if cfg.mic_mode == MicMode::Press {
                    *mic = None;
                }
                if let Some(ov) = overlay {
                    if cfg.show_overlay {
                        ov.set_error("启动识别失败");
                    }
                }
                None
            }
        }
    }

    fn stop_capture(
        cfg: &Config,
        mic: &mut Option<MicCapture>,
        muter: &mut MediaMuter,
        float_btn: Option<&FloatButtonHandle>,
    ) {
        if let Some(m) = mic.as_ref() {
            m.detach();
        }
        if cfg.mic_mode == MicMode::Press {
            *mic = None;
        }
        muter.restore();
        if let Some(btn) = float_btn {
            btn.set_recording(false);
        }
    }

    fn run_daemon_worker(
        args: CliArgs,
        meter: Arc<PeakMeter>,
        overlay: Option<OverlayController>,
    ) {
        let config_path = PathBuf::from("config.json");
        let hotwords_path = PathBuf::from("hotwords.txt");
        let log_dir = PathBuf::from("logs");
        let mut cfg = Config::load(&config_path);
        autostart::refresh_autostart();

        let engine_kind = args.engine.unwrap_or(cfg.asr_engine);
        let ready_msg = format!(
            "{APP_NAME} daemon v{APP_RELEASE} ready (engine={engine_kind}, hotkey={}, mode={:?})",
            cfg.hotkey, cfg.voice_mode
        );
        println!("{ready_msg}");
        append_log(&log_dir, &ready_msg);

        let mut mic = if cfg.mic_mode == MicMode::Always {
            open_mic(&cfg, &meter, &log_dir)
        } else {
            None
        };
        let mut muter = MediaMuter::new();

        let (tx, rx) = mpsc::channel::<DaemonEvent>();

        let spawn_float = |tx_main: &mpsc::Sender<DaemonEvent>| -> FloatButtonHandle {
            let (ftx, frx) = mpsc::channel::<()>();
            let fwd_tx = tx_main.clone();
            thread::spawn(move || {
                for () in frx {
                    if fwd_tx.send(DaemonEvent::FloatToggle).is_err() {
                        break;
                    }
                }
            });
            FloatButtonHandle::spawn(ftx)
        };

        let mut float_btn = if !args.no_ui && cfg.float_visible {
            Some(spawn_float(&tx))
        } else {
            None
        };

        let hook_tx = tx.clone();
        let initial_hook_cfg = build_hook_config(&cfg);
        thread::spawn(move || {
            let (htx, hrx) = mpsc::channel::<HookEvent>();
            let fwd = thread::spawn(move || {
                for ev in hrx {
                    if hook_tx.send(DaemonEvent::Hook(ev)).is_err() {
                        break;
                    }
                }
            });
            if let Err(err) = hooks::run_hook_loop(initial_hook_cfg, htx) {
                eprintln!("hook loop error: {err}");
            }
            let _ = fwd.join();
        });

        {
            let watch_path = config_path.clone();
            let watch_tx = tx.clone();
            let mut last_modified = file_modified_time(&watch_path);
            thread::spawn(move || loop {
                thread::sleep(Duration::from_secs(1));
                let current = file_modified_time(&watch_path);
                if current != last_modified {
                    last_modified = current;
                    if watch_tx.send(DaemonEvent::ConfigFileChanged).is_err() {
                        break;
                    }
                }
            });
        }

        if !args.no_tray {
            let tray_tx = tx.clone();
            let tooltip = format!("{APP_DISPLAY_NAME} v{APP_RELEASE}");
            thread::spawn(move || {
                let (ttx, trx) = mpsc::channel::<TrayAction>();
                let fwd = thread::spawn(move || {
                    for action in trx {
                        if tray_tx.send(DaemonEvent::Tray(action)).is_err() {
                            break;
                        }
                    }
                });
                if let Err(err) = tray::run_tray_loop(tooltip, ttx) {
                    eprintln!("tray loop error: {err}");
                }
                let _ = fwd.join();
            });
        }

        let mut state = AppState::Idle;
        let mut active_session: Option<SessionHandle> = None;

        for event in rx {
            match event {
                DaemonEvent::RecognizeFinished => {
                    if !matches!(state, AppState::Listening { .. }) {
                        state = AppState::Idle;
                    }
                }
                DaemonEvent::Tray(TrayAction::OpenSettings) => {
                    spawn_settings_window();
                }
                DaemonEvent::Tray(TrayAction::ReloadConfig) | DaemonEvent::ConfigFileChanged => {
                    cfg = Config::load(&config_path);
                    hooks::update_config(build_hook_config(&cfg));
                    if cfg.mic_mode == MicMode::Always {
                        if mic.is_none() {
                            mic = open_mic(&cfg, &meter, &log_dir);
                        }
                    } else if active_session.is_none() {
                        mic = None;
                    }
                    if !args.no_ui {
                        if cfg.float_visible && float_btn.is_none() {
                            float_btn = Some(spawn_float(&tx));
                        } else if !cfg.float_visible && float_btn.is_some() {
                            float_btn = None;
                        }
                    }
                    let msg = format!(
                        "config reloaded (engine={}, hotkey={}, allow_both_alt={}, ignored_apps={}, mode={:?})",
                        cfg.asr_engine,
                        cfg.hotkey,
                        cfg.allow_both_alt,
                        cfg.ignored_apps.len(),
                        cfg.voice_mode
                    );
                    println!("{msg}");
                    append_log(&log_dir, &msg);
                }
                DaemonEvent::Tray(TrayAction::Quit) => {
                    stop_capture(&cfg, &mut mic, &mut muter, float_btn.as_ref());
                    if let Some(handle) = active_session.take() {
                        handle.cancel();
                    }
                    if let Some(ov) = overlay.as_ref() {
                        ov.hide();
                        ov.quit();
                    }
                    append_log(&log_dir, "daemon exiting");
                    break;
                }
                DaemonEvent::FloatToggle => {
                    if matches!(state, AppState::Idle) {
                        cfg = Config::load(&config_path);
                        let (next_state, effect) =
                            state.transition(AppEvent::HotkeyPressed { now_ms: now_ms() });
                        if effect == AppEffect::StartCapture {
                            if let Some(handle) = start_capture(
                                &args,
                                &cfg,
                                &meter,
                                &mut mic,
                                &mut muter,
                                overlay.as_ref(),
                                float_btn.as_ref(),
                                &log_dir,
                            ) {
                                active_session = Some(handle);
                                state = next_state;
                            } else {
                                state = AppState::Idle;
                            }
                        } else {
                            state = next_state;
                        }
                    } else if matches!(state, AppState::Listening { .. }) {
                        stop_capture(&cfg, &mut mic, &mut muter, float_btn.as_ref());
                        if let Some(handle) = active_session.take() {
                            state = AppState::Recognizing {
                                partial: String::new(),
                            };
                            spawn_finish_and_inject(
                                handle,
                                &args,
                                &cfg,
                                &hotwords_path,
                                &log_dir,
                                overlay.as_ref(),
                                &tx,
                            );
                        } else {
                            state = AppState::Idle;
                        }
                    }
                }
                DaemonEvent::Hook(HookEvent::HotkeyDown) => {
                    if matches!(state, AppState::Idle) {
                        cfg = Config::load(&config_path);
                        let (next_state, effect) =
                            state.transition(AppEvent::HotkeyPressed { now_ms: now_ms() });
                        if effect == AppEffect::StartCapture {
                            if let Some(handle) = start_capture(
                                &args,
                                &cfg,
                                &meter,
                                &mut mic,
                                &mut muter,
                                overlay.as_ref(),
                                float_btn.as_ref(),
                                &log_dir,
                            ) {
                                active_session = Some(handle);
                                state = next_state;
                            } else {
                                state = AppState::Idle;
                            }
                        } else {
                            state = next_state;
                        }
                    } else if matches!(state, AppState::Listening { .. })
                        && cfg.voice_mode == VoiceMode::HandsFree
                    {
                        stop_capture(&cfg, &mut mic, &mut muter, float_btn.as_ref());
                        if let Some(handle) = active_session.take() {
                            state = AppState::Recognizing {
                                partial: String::new(),
                            };
                            spawn_finish_and_inject(
                                handle,
                                &args,
                                &cfg,
                                &hotwords_path,
                                &log_dir,
                                overlay.as_ref(),
                                &tx,
                            );
                        } else {
                            state = AppState::Idle;
                        }
                    }
                }
                DaemonEvent::Hook(HookEvent::HotkeyUp) => {
                    if cfg.voice_mode == VoiceMode::HandsFree {
                        continue;
                    }
                    if !matches!(state, AppState::Listening { .. }) {
                        continue;
                    }
                    let (next_state, effect) = state.transition(AppEvent::HotkeyReleased {
                        now_ms: now_ms(),
                        min_hold_ms: cfg.min_hold_ms as u64,
                    });
                    state = next_state;
                    stop_capture(&cfg, &mut mic, &mut muter, float_btn.as_ref());
                    match effect {
                        AppEffect::CancelSession => {
                            if let Some(handle) = active_session.take() {
                                handle.cancel();
                            }
                            if let Some(ov) = overlay.as_ref() {
                                ov.hide();
                            }
                            state = AppState::Idle;
                        }
                        AppEffect::StopCaptureAndRecognize => {
                            if let Some(handle) = active_session.take() {
                                state = AppState::Recognizing {
                                    partial: String::new(),
                                };
                                spawn_finish_and_inject(
                                    handle,
                                    &args,
                                    &cfg,
                                    &hotwords_path,
                                    &log_dir,
                                    overlay.as_ref(),
                                    &tx,
                                );
                            } else {
                                state = AppState::Idle;
                            }
                        }
                        _ => {}
                    }
                }
                DaemonEvent::Hook(HookEvent::CommitNow) => {
                    if let Some(handle) = active_session.take() {
                        stop_capture(&cfg, &mut mic, &mut muter, float_btn.as_ref());
                        state = AppState::Recognizing {
                            partial: String::new(),
                        };
                        if let Some(preview) = handle.latest_preview() {
                            spawn_commit_preview_and_inject(
                                preview,
                                &args,
                                &cfg,
                                &hotwords_path,
                                &log_dir,
                                overlay.as_ref(),
                                &tx,
                            );
                            thread::spawn(move || handle.cancel());
                        } else {
                            spawn_finish_and_inject(
                                handle,
                                &args,
                                &cfg,
                                &hotwords_path,
                                &log_dir,
                                overlay.as_ref(),
                                &tx,
                            );
                        }
                    }
                }
                DaemonEvent::Hook(HookEvent::Cancel) => {
                    stop_capture(&cfg, &mut mic, &mut muter, float_btn.as_ref());
                    let had_session = active_session.take().map(|h| h.cancel()).is_some();
                    if let Some(ov) = overlay.as_ref() {
                        if had_session && cfg.show_overlay {
                            ov.set_error("已取消");
                        } else {
                            ov.hide();
                        }
                    }
                    append_log(&log_dir, "recording cancelled");
                    state = AppState::Idle;
                }
            }
        }
    }

    pub fn run_daemon(args: &CliArgs) -> ExitCode {
        let _guard = match SingleInstance::acquire(SINGLE_INSTANCE_MUTEX) {
            Ok(Some(g)) => g,
            Ok(None) => {
                eprintln!("{APP_NAME} is already running.");
                if !win32::focus_window_by_title(&settings_window_title())
                    && !tray::notify_open_settings()
                {
                    spawn_settings_window();
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("single-instance mutex error: {err}");
                return ExitCode::FAILURE;
            }
        };

        let meter = Arc::new(PeakMeter::new());
        if !args.no_ui {
            let overlay = OverlayController::new(Arc::clone(&meter));
            let worker_args = args.clone();
            let worker_overlay = overlay.clone();
            let worker = thread::spawn(move || {
                run_daemon_worker(worker_args, meter, Some(worker_overlay));
            });
            let res = run_overlay(overlay);
            if let Err(err) = res {
                eprintln!("overlay UI error: {err}");
            }
            let _ = worker.join();
        } else {
            run_daemon_worker(args.clone(), meter, None);
        }

        ExitCode::SUCCESS
    }
}

#[cfg(windows)]
pub use win::run_daemon;

#[cfg(test)]
mod tests {
    use super::*;
    use doubao_voice_core::{ParagraphMode, PunctuationMode};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockSession {
        received: Vec<u8>,
        cancelled: bool,
    }

    impl AsrSession for MockSession {
        fn push_pcm(&mut self, pcm_bytes: &[u8]) -> Result<(), AsrError> {
            self.received.extend_from_slice(pcm_bytes);
            Ok(())
        }

        fn finish(&mut self) -> Result<String, AsrError> {
            if self.cancelled {
                Err(AsrError::EmptyResult)
            } else {
                Ok(format!("len={}", self.received.len()))
            }
        }

        fn cancel(&mut self) {
            self.cancelled = true;
        }
    }

    #[test]
    fn session_audio_sink_delivers_pcm_and_finishes() {
        let mock = Box::new(MockSession {
            received: Vec::new(),
            cancelled: false,
        });
        let (sink, handle) = SessionAudioSink::start(mock);
        sink.push(&[1, 2, 3, 4]);
        sink.push(&[5, 6]);
        let result = handle.finish().unwrap();
        assert_eq!(result, "len=6");
    }

    struct MockInterimSession {
        interim: Arc<Mutex<String>>,
        cancelled: bool,
    }

    impl AsrSession for MockInterimSession {
        fn push_pcm(&mut self, _pcm_bytes: &[u8]) -> Result<(), AsrError> {
            Ok(())
        }

        fn finish(&mut self) -> Result<String, AsrError> {
            if self.cancelled {
                Err(AsrError::EmptyResult)
            } else {
                Ok(self.interim.lock().unwrap().clone())
            }
        }

        fn cancel(&mut self) {
            self.cancelled = true;
        }

        fn interim_text(&self) -> Option<String> {
            let text = self.interim.lock().unwrap().clone();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
    }

    #[test]
    fn session_audio_sink_polls_and_updates_preview_with_dedup() {
        let interim = Arc::new(Mutex::new(String::new()));
        let mock = Box::new(MockInterimSession {
            interim: Arc::clone(&interim),
            cancelled: false,
        });
        let overlay = OverlayController::new(Arc::new(doubao_voice_audio::PeakMeter::new()));
        overlay.set_recording(None);

        let (sink, handle) =
            SessionAudioSink::start_with_overlay(mock, Some(overlay.clone()), true);
        assert_eq!(handle.latest_preview(), None);

        *interim.lock().unwrap() = "  你好  ".to_string();
        sink.push(&[1, 2]);
        thread::sleep(Duration::from_millis(120));
        assert_eq!(handle.latest_preview().as_deref(), Some("你好"));
        assert_eq!(overlay.preview(), "你好");

        // Duplicate text stays unchanged and does not clear preview on empty interim.
        *interim.lock().unwrap() = "   ".to_string();
        thread::sleep(Duration::from_millis(120));
        assert_eq!(handle.latest_preview().as_deref(), Some("你好"));
        assert_eq!(overlay.preview(), "你好");

        *interim.lock().unwrap() = "你好世界".to_string();
        thread::sleep(Duration::from_millis(120));
        assert_eq!(handle.latest_preview().as_deref(), Some("你好世界"));
        assert_eq!(overlay.preview(), "你好世界");

        handle.cancel();
    }

    #[test]
    fn postprocess_applies_format_and_hotwords_without_network() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let hw_path = std::env::temp_dir().join(format!("doubao_voice_hw_{unique}.txt"));
        fs::write(&hw_path, "豆包 -> Doubao\n").unwrap();

        let mut cfg = Config::default();
        cfg.punctuation_mode = PunctuationMode::RemovePeriod;
        cfg.paragraph_mode = ParagraphMode::None;
        cfg.smart_text = false;

        let out = postprocess_text("你好豆包。", &cfg, &hw_path);
        assert_eq!(out, "你好Doubao");
        let _ = fs::remove_file(&hw_path);
    }
}

pub mod overlay;

pub use overlay::{
    run_overlay, OverlayApp, OverlayController, OverlayPhase, OVERLAY_CANVAS_H, OVERLAY_CANVAS_W,
};

use cpui::{App, Locale, Options, Ui, Waker};
use doubao_voice_asr::create_engine;
use doubao_voice_audio::{PeakMeter, WavPcm16, FRAME_BYTES_40MS, SAMPLE_BYTES, SAMPLE_RATE};
use doubao_voice_core::{
    add_hotword, is_app_ignored, is_bare_alt_hotkey, load_hotwords, normalize_app_display_name,
    normalize_app_match_key, AsrEngineKind, Config, HotwordRule, ParagraphMode, PunctuationMode,
    VoiceMode, APP_DISPLAY_NAME, APP_NAME, APP_RELEASE,
};
use doubao_voice_update::{
    check_for_update, download_and_verify, launch_apply_script, ReleaseInfo, UpdateCheck,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const ENGINE_TEST_MAX_RECORD_DURATION: Duration = Duration::from_secs(30);
pub const ENGINE_TEST_MIN_RECORD_BYTES: usize = 8_000; // 250 ms @ 16 kHz mono 16-bit PCM

const ENGINE_TEST_MAX_RECORD_BYTES: usize =
    ENGINE_TEST_MAX_RECORD_DURATION.as_secs() as usize * SAMPLE_RATE as usize * SAMPLE_BYTES;

/// Returns the duration in seconds for raw 16 kHz mono 16-bit PCM bytes.
pub fn pcm_duration_secs(pcm_bytes: usize) -> f32 {
    pcm_bytes as f32 / (SAMPLE_RATE as f32 * SAMPLE_BYTES as f32)
}

/// Validates a recorded PCM buffer for engine benchmarking and returns a summary label.
pub fn validate_recorded_pcm(pcm_len: usize, auto_stopped: bool) -> Result<String, String> {
    if pcm_len < ENGINE_TEST_MIN_RECORD_BYTES {
        return Err("录音过短，请重试".to_string());
    }
    let secs = pcm_duration_secs(pcm_len);
    let stop_note = if auto_stopped {
        "（已达上限自动停止）"
    } else {
        ""
    };
    Ok(format!("已录制 {secs:.1}s（{pcm_len} 字节 PCM）{stop_note}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineTestRecordState {
    Idle,
    Recording {
        started_at: Instant,
        max_duration: Duration,
    },
    Error(String),
}

#[cfg(any(windows, test))]
struct VecPcmSink {
    buf: Mutex<Vec<u8>>,
    bytes: Arc<AtomicUsize>,
    max_bytes: usize,
}

#[cfg(any(windows, test))]
impl VecPcmSink {
    fn new(bytes: Arc<AtomicUsize>, max_bytes: usize) -> Self {
        Self {
            buf: Mutex::new(Vec::new()),
            bytes,
            max_bytes,
        }
    }

    fn take_pcm(&self) -> Vec<u8> {
        self.buf
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

#[cfg(any(windows, test))]
impl doubao_voice_audio::AudioSink for VecPcmSink {
    fn push(&self, pcm_bytes: &[u8]) {
        if pcm_bytes.is_empty() {
            return;
        }
        if let Ok(mut g) = self.buf.lock() {
            if g.len() >= self.max_bytes {
                return;
            }
            let remaining = self.max_bytes - g.len();
            let take = pcm_bytes.len().min(remaining);
            g.extend_from_slice(&pcm_bytes[..take]);
            self.bytes.store(g.len(), Ordering::Relaxed);
        }
    }
}

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

/// Loads the embedded 256x256 application icon for CPUI windows.
pub fn app_window_icon() -> Option<cpui::Bitmap> {
    cpui::Bitmap::from_png(APP_ICON_PNG).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTab {
    Settings,
    IgnoredApps,
    Hotwords,
    EngineTest,
    Update,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateUiState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        info: ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    ReadyToInstall {
        info: ReleaseInfo,
        new_exe: PathBuf,
    },
    Error(String),
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAppEntry {
    pub process_name: String,
    pub window_title: String,
}

fn query_running_apps() -> Vec<RunningAppEntry> {
    #[cfg(windows)]
    {
        doubao_voice_win_platform::win32::list_running_apps()
            .into_iter()
            .map(|app| RunningAppEntry {
                process_name: app.process_name,
                window_title: app.window_title,
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineBenchRow {
    pub kind: AsrEngineKind,
    pub status: String,
    pub text: String,
    pub elapsed_ms: Option<u128>,
}

/// Returns the fastest and slowest completed engines from benchmark rows.
pub fn fastest_and_slowest(
    rows: &[EngineBenchRow],
) -> (Option<AsrEngineKind>, Option<AsrEngineKind>) {
    let mut best: Option<(AsrEngineKind, u128)> = None;
    let mut worst: Option<(AsrEngineKind, u128)> = None;
    for row in rows {
        let Some(ms) = row.elapsed_ms else {
            continue;
        };
        if best.is_none_or(|(_, b)| ms < b) {
            best = Some((row.kind, ms));
        }
        if worst.is_none_or(|(_, w)| ms > w) {
            worst = Some((row.kind, ms));
        }
    }
    (best.map(|(k, _)| k), worst.map(|(k, _)| k))
}

/// Lightweight CPU-rendered Settings window built with CPUI (`=0.4.3`).
pub struct SettingsApp {
    pub tab: UiTab,
    pub config: Config,
    pub config_path: PathBuf,
    pub hotwords_path: PathBuf,
    pub hotwords: Vec<HotwordRule>,
    pub hotword_src: String,
    pub hotword_dst: String,
    pub hotword_status: String,
    pub ignored_app_input: String,
    pub ignored_app_status: String,
    pub running_apps: Vec<RunningAppEntry>,
    pub autostart: bool,
    pub wav_path: String,
    pub bench_status: String,
    pub bench_rows: Arc<Mutex<Vec<EngineBenchRow>>>,
    pub record_state: Arc<Mutex<EngineTestRecordState>>,
    pub record_meter: Arc<PeakMeter>,
    pub record_summary: String,
    record_stop_tx: Option<mpsc::Sender<()>>,
    record_pending_pcm: Arc<Mutex<Option<(Vec<u8>, bool)>>>,
    record_bytes: Arc<AtomicUsize>,
    pub update_state: Arc<Mutex<UpdateUiState>>,
    pub update_auto_checked: bool,
    pub update_confirm_open: bool,
    pub update_status: String,
    pub status: String,
    icon_applied: bool,
}

impl SettingsApp {
    pub fn new(config: Config, config_path: PathBuf) -> Self {
        let hotwords_path = config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("hotwords.txt"))
            .unwrap_or_else(|| PathBuf::from("hotwords.txt"));
        let hotwords = load_hotwords(&hotwords_path);

        #[cfg(windows)]
        let autostart = doubao_voice_win_platform::autostart::autostart_enabled();
        #[cfg(not(windows))]
        let autostart = false;

        Self {
            tab: UiTab::Settings,
            config,
            config_path,
            hotwords_path,
            hotwords,
            hotword_src: String::new(),
            hotword_dst: String::new(),
            hotword_status: String::new(),
            ignored_app_input: String::new(),
            ignored_app_status: String::new(),
            running_apps: query_running_apps(),
            autostart,
            wav_path: String::new(),
            bench_status: String::new(),
            bench_rows: Arc::new(Mutex::new(Vec::new())),
            record_state: Arc::new(Mutex::new(EngineTestRecordState::Idle)),
            record_meter: Arc::new(PeakMeter::new()),
            record_summary: String::new(),
            record_stop_tx: None,
            record_pending_pcm: Arc::new(Mutex::new(None)),
            record_bytes: Arc::new(AtomicUsize::new(0)),
            update_state: Arc::new(Mutex::new(UpdateUiState::Idle)),
            update_auto_checked: false,
            update_confirm_open: false,
            update_status: String::new(),
            status: String::new(),
            icon_applied: false,
        }
    }

    #[cfg(windows)]
    fn apply_win_icon(&mut self, ui: &Ui<'_>) {
        use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if self.icon_applied {
            return;
        }
        if let Ok(handle) = ui.window_handle() {
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                doubao_voice_win_platform::icon::apply_window_icon(win32.hwnd.get());
                self.icon_applied = true;
            }
        }
    }

    #[cfg(not(windows))]
    fn apply_win_icon(&mut self, _ui: &Ui<'_>) {
        self.icon_applied = true;
    }

    pub fn save(&mut self) -> bool {
        #[cfg(windows)]
        {
            if !doubao_voice_win_platform::autostart::set_autostart(self.autostart) {
                self.status = "开机自启写入失败（已继续保存配置）".to_string();
            }
        }
        match self.config.save(&self.config_path) {
            Ok(()) => {
                self.status = format!("已保存到 {}", self.config_path.display());
                true
            }
            Err(err) => {
                self.status = format!("保存失败: {err}");
                false
            }
        }
    }

    pub fn add_hotword_rule(&mut self) -> bool {
        match add_hotword(&self.hotwords_path, &self.hotword_src, &self.hotword_dst) {
            Ok(true) => {
                self.hotword_src.clear();
                self.hotword_dst.clear();
                self.hotwords = load_hotwords(&self.hotwords_path);
                self.hotword_status = format!("已添加，当前共 {} 条规则", self.hotwords.len());
                true
            }
            Ok(false) => {
                self.hotword_status = "规则无效：请填写非空原文和替换文本（原文不能含 -> / #）".to_string();
                false
            }
            Err(err) => {
                self.hotword_status = format!("写入失败: {err}");
                false
            }
        }
    }

    pub fn add_ignored_app(&mut self, raw: &str) -> bool {
        let Some(name) = normalize_app_display_name(raw) else {
            self.ignored_app_status = "请输入有效的应用程序名称（例如 Feishu.exe）".to_string();
            return false;
        };
        if is_app_ignored(&name, &self.config.ignored_apps) {
            self.ignored_app_status = format!("已在忽略列表中：{name}");
            return false;
        }
        self.config.ignored_apps.push(name.clone());
        if self.save() {
            self.ignored_app_status = format!("已添加忽略应用：{name}（已保存）");
        } else {
            self.ignored_app_status = format!("已添加忽略应用：{name}（{}）", self.status);
        }
        true
    }

    pub fn remove_ignored_app(&mut self, name_or_key: &str) -> bool {
        let key = normalize_app_match_key(name_or_key);
        if key.is_empty() {
            return false;
        }
        let before = self.config.ignored_apps.len();
        self.config
            .ignored_apps
            .retain(|entry| normalize_app_match_key(entry) != key);
        if self.config.ignored_apps.len() == before {
            return false;
        }
        if self.save() {
            self.ignored_app_status = format!("已移除忽略应用：{name_or_key}（已保存）");
        } else {
            self.ignored_app_status = format!("已移除忽略应用：{name_or_key}（{}）", self.status);
        }
        true
    }

    pub fn refresh_running_apps(&mut self) {
        self.running_apps = query_running_apps();
        self.ignored_app_status = format!("已刷新运行中的应用（共 {} 个）", self.running_apps.len());
    }

    fn is_bench_running(&self) -> bool {
        self.bench_rows
            .lock()
            .map(|rows| rows.iter().any(|r| r.status.starts_with("测试中")))
            .unwrap_or(false)
    }

    pub fn is_engine_test_recording(&self) -> bool {
        self.record_state
            .lock()
            .map(|s| matches!(*s, EngineTestRecordState::Recording { .. }))
            .unwrap_or(false)
    }

    pub fn start_engine_test_recording(&mut self, waker: Option<Waker>) {
        if self.is_engine_test_recording() || self.is_bench_running() {
            return;
        }
        self.record_summary.clear();
        self.record_meter.reset();
        self.record_bytes.store(0, Ordering::Relaxed);
        if let Ok(mut pending) = self.record_pending_pcm.lock() {
            *pending = None;
        }

        #[cfg(not(windows))]
        {
            let _ = waker;
            let msg = "当前平台不支持直接麦克风录音，请使用 WAV 文件测试".to_string();
            if let Ok(mut s) = self.record_state.lock() {
                *s = EngineTestRecordState::Error(msg.clone());
            }
            self.bench_status = msg;
        }

        #[cfg(windows)]
        {
            use doubao_voice_audio::MicCapture;

            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            self.record_stop_tx = Some(stop_tx);
            if let Ok(mut s) = self.record_state.lock() {
                *s = EngineTestRecordState::Recording {
                    started_at: Instant::now(),
                    max_duration: ENGINE_TEST_MAX_RECORD_DURATION,
                };
            }
            self.bench_status.clear();

            let state_ref = Arc::clone(&self.record_state);
            let meter_ref = Arc::clone(&self.record_meter);
            let pending_ref = Arc::clone(&self.record_pending_pcm);
            let bytes_ref = Arc::clone(&self.record_bytes);

            thread::spawn(move || {
                let mic = match MicCapture::open(None, Arc::clone(&meter_ref)) {
                    Ok(mic) => mic,
                    Err(err) => {
                        if let Ok(mut s) = state_ref.lock() {
                            *s = EngineTestRecordState::Error(format!("打开麦克风失败: {err}"));
                        }
                        if let Some(w) = &waker {
                            w.wake();
                        }
                        return;
                    }
                };

                let started_at = Instant::now();
                if let Ok(mut s) = state_ref.lock() {
                    *s = EngineTestRecordState::Recording {
                        started_at,
                        max_duration: ENGINE_TEST_MAX_RECORD_DURATION,
                    };
                }
                let sink = Arc::new(VecPcmSink::new(bytes_ref, ENGINE_TEST_MAX_RECORD_BYTES));
                mic.attach(sink.clone());
                if let Some(w) = &waker {
                    w.wake();
                }

                let auto_stopped = loop {
                    let elapsed = started_at.elapsed();
                    if elapsed >= ENGINE_TEST_MAX_RECORD_DURATION {
                        break true;
                    }
                    let wait = ENGINE_TEST_MAX_RECORD_DURATION
                        .saturating_sub(elapsed)
                        .min(Duration::from_millis(100));
                    match stop_rx.recv_timeout(wait) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break false,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(w) = &waker {
                                w.wake();
                            }
                        }
                    }
                };

                mic.detach();
                drop(mic);
                meter_ref.reset();

                let pcm = sink.take_pcm();
                if let Ok(mut pending) = pending_ref.lock() {
                    *pending = Some((pcm, auto_stopped));
                }
                if let Ok(mut s) = state_ref.lock() {
                    *s = EngineTestRecordState::Idle;
                }
                if let Some(w) = &waker {
                    w.wake();
                }
            });
        }
    }

    pub fn stop_engine_test_recording(&mut self) {
        if let Some(tx) = self.record_stop_tx.take() {
            let _ = tx.send(());
            self.bench_status = "正在停止录音…".to_string();
        }
    }

    fn handle_recorded_pcm(&mut self, pcm: Vec<u8>, auto_stopped: bool, waker: Option<Waker>) {
        match validate_recorded_pcm(pcm.len(), auto_stopped) {
            Ok(summary) => {
                self.record_summary = summary;
                self.start_engine_benchmark_pcm(Arc::new(pcm), waker);
            }
            Err(msg) => {
                self.record_summary = format!(
                    "录音过短（{:.1}s，{} 字节）",
                    pcm_duration_secs(pcm.len()),
                    pcm.len()
                );
                self.bench_status = msg;
            }
        }
    }

    fn poll_recorded_pcm(&mut self, waker: Option<Waker>) {
        let taken = self
            .record_pending_pcm
            .lock()
            .ok()
            .and_then(|mut g| g.take());
        if let Some((pcm, auto_stopped)) = taken {
            self.record_stop_tx = None;
            self.handle_recorded_pcm(pcm, auto_stopped, waker);
        } else if !self.is_engine_test_recording() {
            self.record_stop_tx = None;
        }
    }

    pub fn start_engine_benchmark_pcm(&mut self, pcm_bytes: Arc<Vec<u8>>, waker: Option<Waker>) {
        if pcm_bytes.is_empty() {
            self.bench_status = "音频数据为空，请重试".to_string();
            return;
        }

        let initial_rows: Vec<EngineBenchRow> = AsrEngineKind::ALL
            .iter()
            .map(|&kind| EngineBenchRow {
                kind,
                status: "测试中…".to_string(),
                text: String::new(),
                elapsed_ms: None,
            })
            .collect();
        if let Ok(mut guard) = self.bench_rows.lock() {
            *guard = initial_rows;
        }
        self.bench_status = format!(
            "正在并发测试 {} 个引擎（{:.1}s / {} 字节 PCM）",
            AsrEngineKind::ALL.len(),
            pcm_duration_secs(pcm_bytes.len()),
            pcm_bytes.len()
        );

        for (idx, &kind) in AsrEngineKind::ALL.iter().enumerate() {
            let rows_ref = Arc::clone(&self.bench_rows);
            let pcm_ref = Arc::clone(&pcm_bytes);
            let waker = waker.clone();
            thread::spawn(move || {
                let start = Instant::now();
                let outcome = (|| -> Result<String, String> {
                    let engine = create_engine(kind).map_err(|e| e.to_string())?;
                    let mut session = engine.start_session().map_err(|e| e.to_string())?;
                    for frame in pcm_ref.chunks(FRAME_BYTES_40MS) {
                        session.push_pcm(frame).map_err(|e| e.to_string())?;
                    }
                    session.finish().map_err(|e| e.to_string())
                })();
                let elapsed = start.elapsed().as_millis();

                if let Ok(mut guard) = rows_ref.lock() {
                    if let Some(row) = guard.get_mut(idx) {
                        match outcome {
                            Ok(text) => {
                                row.status = "成功".to_string();
                                row.text = text;
                                row.elapsed_ms = Some(elapsed);
                            }
                            Err(err) => {
                                row.status = "失败".to_string();
                                row.text = err;
                                row.elapsed_ms = None;
                            }
                        }
                    }
                }
                if let Some(w) = &waker {
                    w.wake();
                }
            });
        }
    }

    pub fn start_engine_benchmark(&mut self, waker: Option<Waker>) {
        if self.is_engine_test_recording() {
            return;
        }
        let path = PathBuf::from(self.wav_path.trim());
        if self.wav_path.trim().is_empty() {
            self.bench_status = "请输入 WAV 文件路径".to_string();
            return;
        }
        let wav = match WavPcm16::from_file(&path) {
            Ok(w) => w,
            Err(err) => {
                self.bench_status = format!("读取 WAV 失败: {err}");
                return;
            }
        };
        let pcm = wav.pcm_bytes().to_vec();
        self.record_summary.clear();
        self.start_engine_benchmark_pcm(Arc::new(pcm), waker);
    }

    pub fn start_update_check(&mut self, waker: Option<Waker>, silent: bool) {
        if let Ok(guard) = self.update_state.lock() {
            if matches!(
                *guard,
                UpdateUiState::Checking | UpdateUiState::Downloading { .. }
            ) {
                return;
            }
        }
        if let Ok(mut guard) = self.update_state.lock() {
            *guard = UpdateUiState::Checking;
        }
        self.update_status.clear();
        self.update_confirm_open = false;

        let state_ref = Arc::clone(&self.update_state);
        thread::spawn(move || {
            let outcome = check_for_update(APP_RELEASE);
            if let Ok(mut guard) = state_ref.lock() {
                match outcome {
                    Ok(UpdateCheck::UpToDate { .. }) => *guard = UpdateUiState::UpToDate,
                    Ok(UpdateCheck::Available { latest, .. }) => {
                        *guard = UpdateUiState::Available(latest);
                    }
                    Err(err) => {
                        if silent {
                            *guard = UpdateUiState::Idle;
                        } else {
                            *guard = UpdateUiState::Error(err);
                        }
                    }
                }
            }
            if let Some(w) = &waker {
                w.wake();
            }
        });
    }

    pub fn start_update_download(&mut self, info: ReleaseInfo, waker: Option<Waker>) {
        if let Ok(mut guard) = self.update_state.lock() {
            *guard = UpdateUiState::Downloading {
                info: info.clone(),
                downloaded: 0,
                total: info.size,
            };
        }
        self.update_status.clear();
        self.update_confirm_open = false;

        let state_ref = Arc::clone(&self.update_state);
        let progress_info = info.clone();
        thread::spawn(move || {
            let mut last_percent: u64 = 101;
            let outcome = download_and_verify(&info, |downloaded, total| {
                let pct = if total > 0 {
                    downloaded.saturating_mul(100) / total
                } else {
                    0
                };
                if pct != last_percent || downloaded == total {
                    last_percent = pct;
                    if let Ok(mut guard) = state_ref.lock() {
                        *guard = UpdateUiState::Downloading {
                            info: progress_info.clone(),
                            downloaded,
                            total,
                        };
                    }
                    if let Some(w) = &waker {
                        w.wake();
                    }
                }
            });

            if let Ok(mut guard) = state_ref.lock() {
                match outcome {
                    Ok(new_exe) => {
                        *guard = UpdateUiState::ReadyToInstall { info, new_exe };
                    }
                    Err(err) => {
                        *guard = UpdateUiState::Error(err);
                    }
                }
            }
            if let Some(w) = &waker {
                w.wake();
            }
        });
    }

    fn apply_downloaded_update(&mut self, new_exe: &PathBuf) -> bool {
        let current_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(err) => {
                self.update_status = format!("无法获取当前程序路径: {err}");
                return false;
            }
        };
        match launch_apply_script(&current_exe, new_exe) {
            Ok(_) => {
                self.update_status = "正在退出并安装更新…".to_string();
                true
            }
            Err(err) => {
                self.update_status = err;
                false
            }
        }
    }

    fn render_settings_tab(&mut self, ui: &mut Ui<'_>) {
        ui.column().w_fill().p(24).gap(24).children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("语音输入");
                ui.separator();
                ui.form().children(|ui| {
                    ui.field("识别引擎").children(|ui| {
                        let engines: Vec<_> = AsrEngineKind::ALL
                            .iter()
                            .map(|&kind| (kind, kind.label()))
                            .collect();
                        ui.select(&mut self.config.asr_engine, &engines).w(280);
                    });
                    ui.field("输入方式").children(|ui| {
                        ui.segmented(&mut self.config.voice_mode)
                            .aria_label("输入方式")
                            .children(|group| {
                                group.item(VoiceMode::Hold, "长按说话");
                                group.item(VoiceMode::HandsFree, "免按模式");
                            });
                    });
                });
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("快捷键");
                ui.separator();
                ui.form().children(|ui| {
                    ui.field("语音快捷键").children(|ui| {
                        ui.text_input(&mut self.config.hotkey)
                            .w(240)
                            .placeholder("RALT")
                            .tooltip("支持 Ctrl/Alt/Shift 组合键、F1–F12，以及左/右 Alt 单键");
                    });
                    ui.field("立即输入键").children(|ui| {
                        ui.text_input(&mut self.config.commit_key)
                            .w(160)
                            .placeholder("SPACE")
                            .tooltip("聆听或识别中按下此键，立即输入当前结果");
                    });
                    if is_bare_alt_hotkey(&self.config.hotkey) {
                        ui.field("Alt 兼容").children(|ui| {
                            ui.switch(&mut self.config.allow_both_alt, "左右 Alt 均可触发");
                        });
                    }
                });
                ui.row().gap(8).children(|ui| {
                    if ui.button("设为右 Alt").link().small().clicked() {
                        self.config.hotkey = "RALT".to_string();
                    }
                    if ui.button("设为左 Alt").link().small().clicked() {
                        self.config.hotkey = "LALT".to_string();
                    }
                });
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("文字格式");
                ui.separator();
                ui.form().children(|ui| {
                    ui.field("标点展示").children(|ui| {
                        ui.select(
                            &mut self.config.punctuation_mode,
                            &[
                                (PunctuationMode::KeepAll, "保留所有标点"),
                                (PunctuationMode::RemovePeriod, "句末不加句号"),
                                (PunctuationMode::RemoveTrailing, "句末不加标点"),
                                (PunctuationMode::SpaceReplace, "空格代替标点"),
                            ],
                        )
                        .w(220);
                    });
                    ui.field("分段方式").children(|ui| {
                        ui.select(
                            &mut self.config.paragraph_mode,
                            &[
                                (ParagraphMode::None, "不自动分段"),
                                (ParagraphMode::Blank, "分段后空行"),
                                (ParagraphMode::Single, "分段不空行"),
                            ],
                        )
                        .w(220);
                    });
                    ui.field("数字、英文").children(|ui| {
                        ui.switch(&mut self.config.zh_space, "与中文之间加空格");
                    });
                });
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("智能整理");
                ui.separator();
                ui.switch(&mut self.config.smart_text, "语音输入后自动整理")
                    .tooltip("识别结果将发送至豆包服务进行排版、纠错和润色");
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("通用");
                ui.separator();
                ui.column().w_fill().gap(12).children(|ui| {
                    #[cfg(windows)]
                    ui.switch(&mut self.autostart, "开机自启");
                    ui.switch(&mut self.config.show_overlay, "显示识别浮窗");
                    ui.switch(&mut self.config.live_preview, "语音输入时预览文字")
                        .disabled(!self.config.show_overlay)
                        .tooltip("需开启「显示识别浮窗」；部分引擎为分段更新");
                    ui.switch(&mut self.config.done_tip, "输入完成提示")
                        .tooltip("浮窗关闭时，仅在出错时提示");
                    ui.switch(&mut self.config.media_mute, "录音时静音其他程序")
                        .tooltip("录音结束后自动恢复系统声音");
                    ui.switch(&mut self.config.clipboard_backup, "输入失败时复制到剪贴板");
                    ui.switch(&mut self.config.float_visible, "显示悬浮按钮");
                });
            });

            if !self.status.is_empty() {
                ui.text(&self.status).muted();
            }
        });
    }

    fn render_ignored_apps_tab(&mut self, ui: &mut Ui<'_>) {
        let mut add_input = false;
        let mut to_add: Option<String> = None;
        let mut to_remove: Option<String> = None;
        let mut refresh_apps = false;
        let ignored_snapshot = self.config.ignored_apps.clone();
        let running_snapshot = self.running_apps.clone();

        ui.column().w_fill().p(24).gap(24).children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("忽略应用");
                ui.separator();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text_input(&mut self.ignored_app_input)
                        .w_fill()
                        .placeholder("进程名，如 Feishu.exe")
                        .tooltip("目标应用位于前台时，语音快捷键将直接交给该程序");
                    if ui.button("添加").clicked() {
                        add_input = true;
                    }
                });
                ui.row().gap(8).children(|ui| {
                    if ui.button("添加飞书").ghost().small().clicked() {
                        to_add = Some("Feishu.exe".to_string());
                    }
                    if ui.button("添加 Lark").ghost().small().clicked() {
                        to_add = Some("Lark.exe".to_string());
                    }
                });
                if !self.ignored_app_status.is_empty() {
                    ui.text(&self.ignored_app_status).muted();
                }
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading(format!("已忽略 · {}", ignored_snapshot.len()));
                ui.separator();
                if ignored_snapshot.is_empty() {
                    ui.text("暂无忽略应用").muted();
                } else {
                    for app_name in &ignored_snapshot {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(app_name).w_fill().truncate();
                            if ui.button("移除").ghost().small().clicked() {
                                to_remove = Some(app_name.clone());
                            }
                        });
                    }
                }
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.heading(format!("运行中的应用 · {}", running_snapshot.len()));
                    ui.spacer();
                    if ui.button("刷新").ghost().small().clicked() {
                        refresh_apps = true;
                    }
                });
                ui.separator();
                if running_snapshot.is_empty() {
                    ui.text("暂无运行中的应用").muted();
                } else {
                    for entry in &running_snapshot {
                        let ignored = is_app_ignored(&entry.process_name, &ignored_snapshot);
                        ui.row().w_fill().gap(12).children(|ui| {
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.text(&entry.process_name).w_fill().truncate();
                                ui.text(&entry.window_title).muted().w_fill().truncate();
                            });
                            let label = if ignored { "取消忽略" } else { "忽略" };
                            if ui.button(label).ghost().small().clicked() {
                                if ignored {
                                    to_remove = Some(entry.process_name.clone());
                                } else {
                                    to_add = Some(entry.process_name.clone());
                                }
                            }
                        });
                    }
                }
            });
        });

        if add_input {
            let raw = self.ignored_app_input.clone();
            if self.add_ignored_app(&raw) {
                self.ignored_app_input.clear();
            }
        }
        if let Some(app_name) = to_add {
            self.add_ignored_app(&app_name);
        }
        if let Some(app_name) = to_remove {
            self.remove_ignored_app(&app_name);
        }
        if refresh_apps {
            self.refresh_running_apps();
        }
    }

    fn render_hotwords_tab(&mut self, ui: &mut Ui<'_>) {
        ui.column().w_fill().p(24).gap(24).children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.heading("热词替换");
                    ui.spacer();
                    let reload = ui.button("重新加载").ghost().small();
                    let reload =
                        reload.tooltip(format!("从 {} 重新加载", self.hotwords_path.display()));
                    if reload.clicked() {
                        self.hotwords = load_hotwords(&self.hotwords_path);
                        self.hotword_status = format!("已重载 {} 条规则", self.hotwords.len());
                    }
                });
                ui.separator();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text_input(&mut self.hotword_src)
                        .w_fill()
                        .placeholder("识别原文")
                        .aria_label("识别原文");
                    ui.text("→").muted();
                    ui.text_input(&mut self.hotword_dst)
                        .w_fill()
                        .placeholder("替换为")
                        .aria_label("替换为");
                    if ui.button("添加").clicked() {
                        self.add_hotword_rule();
                    }
                });
                if !self.hotword_status.is_empty() {
                    ui.text(&self.hotword_status).muted();
                }
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading(format!("当前规则 · {}", self.hotwords.len()));
                ui.separator();
                if self.hotwords.is_empty() {
                    ui.text("暂无热词规则").muted();
                } else {
                    for rule in &self.hotwords {
                        ui.text(format!("{}  →  {}", rule.src, rule.dst))
                            .w_fill()
                            .truncate();
                    }
                }
            });
        });
    }

    fn render_engine_test_tab(&mut self, ui: &mut Ui<'_>) {
        let rows = self
            .bench_rows
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let running = rows.iter().any(|r| r.status.starts_with("测试中"));
        let rec_state = self
            .record_state
            .lock()
            .map(|g| g.clone())
            .unwrap_or(EngineTestRecordState::Idle);
        let recording = matches!(rec_state, EngineTestRecordState::Recording { .. });
        let (best, worst) = fastest_and_slowest(&rows);
        let mut start_wav = false;
        let mut toggle_record = false;

        ui.column().w_fill().p(24).gap(24).children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.heading("引擎测试");
                    ui.spacer();
                    let rec_label = if recording {
                        "停止并测试"
                    } else {
                        "开始录音测试"
                    };
                    if ui
                        .button(rec_label)
                        .primary()
                        .disabled(running && !recording)
                        .clicked()
                    {
                        toggle_record = true;
                    }
                    if ui
                        .button("测试全部引擎")
                        .disabled(running || recording)
                        .clicked()
                    {
                        start_wav = true;
                    }
                });
                ui.separator();
                match &rec_state {
                    EngineTestRecordState::Recording {
                        started_at,
                        max_duration,
                    } => {
                        let elapsed = started_at.elapsed().min(*max_duration);
                        let bytes = self.record_bytes.load(Ordering::Relaxed);
                        let level = self.record_meter.get();
                        ui.column().w_fill().gap(6).children(|ui| {
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.text(format!(
                                    "正在录音 {:.1}s / {:.0}s…",
                                    elapsed.as_secs_f32(),
                                    max_duration.as_secs_f32()
                                ));
                                ui.spacer();
                                ui.text(format!("{bytes} 字节 PCM")).muted();
                            });
                            ui.progress(Some(level as f64));
                        });
                    }
                    EngineTestRecordState::Error(err) => {
                        ui.alert(err);
                    }
                    EngineTestRecordState::Idle => {}
                }
                if !recording && !self.record_summary.is_empty() {
                    ui.text(&self.record_summary).muted();
                }
                ui.form().children(|ui| {
                    ui.field("WAV 文件").children(|ui| {
                        ui.text_input(&mut self.wav_path)
                            .w_fill()
                            .placeholder("16 kHz、单声道、16-bit WAV")
                            .aria_label("WAV 文件路径");
                    });
                });
                if !self.bench_status.is_empty() {
                    ui.text(&self.bench_status).muted();
                }
            });

            ui.column().w_fill().gap(10).children(|ui| {
                ui.heading("测试结果");
                ui.separator();
                if rows.is_empty() {
                    ui.text("尚无测试结果").muted();
                }
                for row in &rows {
                    let mut time_str = row
                        .elapsed_ms
                        .map(|ms| format!("{ms} ms"))
                        .unwrap_or_else(|| "-".to_string());
                    if Some(row.kind) == best {
                        time_str.push_str(" · 最快");
                    } else if Some(row.kind) == worst {
                        time_str.push_str(" · 最慢");
                    }
                    ui.row().w_fill().gap(12).children(|ui| {
                        ui.text(row.kind.label());
                        ui.spacer();
                        ui.text(time_str).muted();
                    });
                    if row.text.is_empty() {
                        ui.text(&row.status).muted();
                    } else {
                        ui.text(&row.text).w_fill();
                    }
                    ui.separator();
                }
            });
        });
        if toggle_record {
            if recording {
                self.stop_engine_test_recording();
            } else {
                self.start_engine_test_recording(Some(ui.waker()));
            }
        }
        if start_wav {
            self.start_engine_benchmark(Some(ui.waker()));
        }
    }

    fn render_update_tab(&mut self, ui: &mut Ui<'_>) {
        if !self.update_auto_checked {
            self.update_auto_checked = true;
            self.start_update_check(Some(ui.waker()), true);
        }

        let snapshot = self
            .update_state
            .lock()
            .map(|g| g.clone())
            .unwrap_or(UpdateUiState::Idle);
        let busy = matches!(
            snapshot,
            UpdateUiState::Checking | UpdateUiState::Downloading { .. }
        );

        let mut do_check = false;
        let mut do_download: Option<ReleaseInfo> = None;
        let mut do_open_confirm = false;
        let mut do_cancel_confirm = false;
        let mut do_apply: Option<PathBuf> = None;

        ui.column().w_fill().p(24).gap(24).children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.heading("检查更新");
                    ui.spacer();
                    if ui.button("检查更新").disabled(busy).clicked() {
                        do_check = true;
                    }
                });
                ui.separator();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(format!("当前版本：v{APP_RELEASE}"));
                });
                match &snapshot {
                    UpdateUiState::Idle => {
                        ui.text("点击「检查更新」获取最新版本。").muted();
                    }
                    UpdateUiState::Checking => {
                        ui.text("正在检查更新…").muted();
                    }
                    UpdateUiState::UpToDate => {
                        ui.text("当前已是最新版本。").muted();
                    }
                    UpdateUiState::Error(err) => {
                        ui.alert(err);
                    }
                    UpdateUiState::Available(info) => {
                        ui.card().w_fill().gap(10).p(16).children(|ui| {
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.heading(format!("发现新版本 {}", info.tag_name));
                                ui.spacer();
                                if info.size > 0 {
                                    ui.text(format_bytes(info.size)).muted();
                                }
                            });
                            if !info.body.trim().is_empty() {
                                ui.text(info.body.trim()).w_fill();
                            }
                            if !info.html_url.is_empty() {
                                ui.text(&info.html_url).muted().w_fill().truncate();
                            }
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.spacer();
                                if ui.button("下载并安装更新").primary().clicked() {
                                    do_download = Some(info.clone());
                                }
                            });
                        });
                    }
                    UpdateUiState::Downloading {
                        info,
                        downloaded,
                        total,
                    } => {
                        let fraction = if *total > 0 {
                            Some((*downloaded as f64 / *total as f64).clamp(0.0, 1.0))
                        } else {
                            None
                        };
                        ui.column().w_fill().gap(8).children(|ui| {
                            ui.text(format!("正在下载 {}…", info.tag_name));
                            ui.progress(fraction);
                            let label = if *total > 0 {
                                let pct = downloaded.saturating_mul(100) / *total;
                                format!(
                                    "{} / {} ({pct}%)",
                                    format_bytes(*downloaded),
                                    format_bytes(*total)
                                )
                            } else {
                                format!("已下载 {}", format_bytes(*downloaded))
                            };
                            ui.text(label).muted();
                        });
                    }
                    UpdateUiState::ReadyToInstall { info, new_exe } => {
                        ui.card().w_fill().gap(10).p(16).children(|ui| {
                            ui.heading(format!("{} 已下载并通过校验", info.tag_name));
                            if self.update_confirm_open {
                                ui.text(format!(
                                    "将退出程序并更新到 {}。若正在录音或识别，未完成状态将丢失。立即重启？",
                                    info.tag_name
                                ))
                                .w_fill();
                                ui.row().w_fill().gap(8).children(|ui| {
                                    ui.spacer();
                                    if ui.button("稍后").ghost().clicked() {
                                        do_cancel_confirm = true;
                                    }
                                    if ui.button("立即更新并重启").primary().clicked() {
                                        do_apply = Some(new_exe.clone());
                                    }
                                });
                            } else {
                                ui.text("点击下方按钮后将退出主程序与设置窗口，替换完成后自动重启。")
                                    .muted()
                                    .w_fill();
                                ui.row().w_fill().gap(8).children(|ui| {
                                    ui.spacer();
                                    if ui.button("安装并重启").primary().clicked() {
                                        do_open_confirm = true;
                                    }
                                });
                            }
                        });
                    }
                }
                if !self.update_status.is_empty() {
                    ui.text(&self.update_status).muted();
                }
            });
        });

        if do_check {
            self.start_update_check(Some(ui.waker()), false);
        }
        if let Some(info) = do_download {
            self.start_update_download(info, Some(ui.waker()));
        }
        if do_open_confirm {
            self.update_confirm_open = true;
        }
        if do_cancel_confirm {
            self.update_confirm_open = false;
        }
        if let Some(new_exe) = do_apply {
            if self.apply_downloaded_update(&new_exe) {
                ui.close_window();
            }
        }
    }
}

impl Drop for SettingsApp {
    fn drop(&mut self) {
        if let Some(tx) = self.record_stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl App for SettingsApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.apply_win_icon(ui);
        self.poll_recorded_pcm(Some(ui.waker()));
        ui.row().fill().children(|ui| {
            ui.column().w(152).h_fill().p(12).gap(4).children(|ui| {
                ui.sidebar_item(&mut self.tab, UiTab::Settings, "设置");
                ui.sidebar_item(&mut self.tab, UiTab::IgnoredApps, "忽略应用");
                ui.sidebar_item(&mut self.tab, UiTab::Hotwords, "热词替换");
                ui.sidebar_item(&mut self.tab, UiTab::EngineTest, "引擎测试");
                ui.sidebar_item(&mut self.tab, UiTab::Update, "更新");
            });
            ui.vertical_separator();
            ui.column().w_fill().h_fill().children(|ui| {
                ui.scroll().w_fill().h_fill().children(|ui| match self.tab {
                    UiTab::Settings => self.render_settings_tab(ui),
                    UiTab::IgnoredApps => self.render_ignored_apps_tab(ui),
                    UiTab::Hotwords => self.render_hotwords_tab(ui),
                    UiTab::EngineTest => self.render_engine_test_tab(ui),
                    UiTab::Update => self.render_update_tab(ui),
                });
                ui.separator();
                ui.row().w_fill().p(12).gap(8).children(|ui| {
                    ui.spacer();
                    if self.tab == UiTab::Settings && ui.button("保存设置").primary().clicked()
                    {
                        self.save();
                    }
                    if ui.button("关闭").clicked() {
                        ui.close_window();
                    }
                });
            });
        });
    }
}

pub fn settings_window_title() -> String {
    format!("{APP_DISPLAY_NAME} 设置 v{APP_RELEASE}")
}

pub fn run_settings(config_path: PathBuf) -> Result<(), cpui::Error> {
    let cfg = Config::load(&config_path);
    let mut options = Options::new(settings_window_title())
        .app_id(APP_NAME)
        .size(840, 680)
        .min_size(680, 560)
        .centered()
        .locale(Locale::zh_cn());
    if let Some(icon) = app_window_icon() {
        options = options.icon(icon);
    }
    cpui::run(options, SettingsApp::new(cfg, config_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_non_blank_frames_for_all_tabs() {
        let tmp = std::env::temp_dir().join(format!(
            "doubao_voice_ui_render_{}.json",
            std::process::id()
        ));
        let mut app = SettingsApp::new(Config::default(), tmp.clone());

        for (width, height) in [(840.0, 680.0), (680.0, 560.0)] {
            let mut target = cpui::Offscreen::new(width, height, 1.0).unwrap();
            let mut ctx = cpui::Context::new(cpui::Theme::light());
            for tab in [
                UiTab::Settings,
                UiTab::IgnoredApps,
                UiTab::Hotwords,
                UiTab::EngineTest,
                UiTab::Update,
            ] {
                app.tab = tab;
                ctx.frame(&mut target, &mut app);
                let snap = target.snapshot();
                let bg = snap.pixels[0];
                let non_bg = snap.pixels.iter().filter(|&&p| p != bg).count();
                assert!(
                    non_bg > 5_000,
                    "{width}x{height} tab {tab:?} rendered nearly blank ({non_bg} non-bg pixels)"
                );
            }
        }

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn saves_config_roundtrip_and_updates_status() {
        let tmp = std::env::temp_dir().join(format!(
            "doubao_voice_ui_test_{}.json",
            std::process::id()
        ));
        let mut cfg = Config::default();
        cfg.asr_engine = AsrEngineKind::Ifly;
        cfg.smart_text = true;

        let mut app = SettingsApp::new(cfg, tmp.clone());
        assert!(app.save());
        assert!(app.status.starts_with("已保存到"));

        let loaded = Config::load(&tmp);
        assert_eq!(loaded.asr_engine, AsrEngineKind::Ifly);
        assert!(loaded.smart_text);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn adds_and_reloads_hotword_rule() {
        let dir = std::env::temp_dir().join(format!(
            "doubao_voice_ui_hw_dir_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("config.json");
        let mut app = SettingsApp::new(Config::default(), cfg_path);
        app.hotword_src = "豆包".to_string();
        app.hotword_dst = "Doubao".to_string();
        assert!(app.add_hotword_rule());
        assert_eq!(app.hotwords.len(), 1);
        assert_eq!(app.hotwords[0].src, "豆包");
        assert_eq!(app.hotwords[0].dst, "Doubao");
        assert!(app.hotword_src.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_deduplicates_and_removes_ignored_apps() {
        let dir = std::env::temp_dir().join(format!(
            "doubao_voice_ui_ignored_dir_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("config.json");
        let mut app = SettingsApp::new(Config::default(), cfg_path.clone());

        assert!(!app.add_ignored_app("   "));
        assert!(app.add_ignored_app("Feishu.exe"));
        assert!(!app.add_ignored_app("feishu"));
        assert!(app.add_ignored_app(r"C:\Apps\Lark\Lark.exe"));
        assert_eq!(app.config.ignored_apps, vec!["Feishu.exe", "Lark.exe"]);

        let loaded = Config::load(&cfg_path);
        assert_eq!(loaded.ignored_apps, vec!["Feishu.exe", "Lark.exe"]);

        assert!(app.remove_ignored_app("FEISHU"));
        assert!(!app.remove_ignored_app("Weixin.exe"));
        let loaded_after = Config::load(&cfg_path);
        assert_eq!(loaded_after.ignored_apps, vec!["Lark.exe"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_allow_both_alt_setting() {
        let tmp = std::env::temp_dir().join(format!(
            "doubao_voice_ui_both_alt_{}.json",
            std::process::id()
        ));
        let cfg = Config {
            hotkey: "LALT".to_string(),
            allow_both_alt: true,
            ..Default::default()
        };

        let mut app = SettingsApp::new(cfg, tmp.clone());
        assert!(app.save());

        let loaded = Config::load(&tmp);
        assert_eq!(loaded.hotkey, "LALT");
        assert!(loaded.allow_both_alt);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn computes_fastest_and_slowest_engines() {
        let rows = vec![
            EngineBenchRow {
                kind: AsrEngineKind::Ifly,
                status: "成功".to_string(),
                text: "a".to_string(),
                elapsed_ms: Some(420),
            },
            EngineBenchRow {
                kind: AsrEngineKind::Qwen,
                status: "失败".to_string(),
                text: "err".to_string(),
                elapsed_ms: None,
            },
            EngineBenchRow {
                kind: AsrEngineKind::Baidu,
                status: "成功".to_string(),
                text: "b".to_string(),
                elapsed_ms: Some(180),
            },
            EngineBenchRow {
                kind: AsrEngineKind::Wetype,
                status: "成功".to_string(),
                text: "c".to_string(),
                elapsed_ms: Some(950),
            },
        ];
        assert_eq!(
            fastest_and_slowest(&rows),
            (Some(AsrEngineKind::Baidu), Some(AsrEngineKind::Wetype))
        );
    }

    #[test]
    fn loads_embedded_256px_window_icon() {
        let bmp = app_window_icon().expect("embedded icon.png should decode");
        assert_eq!(bmp.size(), (256, 256));
    }

    #[test]
    fn validates_recorded_pcm_duration_and_handles_short_audio() {
        assert!((pcm_duration_secs(32_000) - 1.0).abs() < f32::EPSILON);
        assert_eq!(
            validate_recorded_pcm(0, false).unwrap_err(),
            "录音过短，请重试"
        );
        assert_eq!(
            validate_recorded_pcm(ENGINE_TEST_MIN_RECORD_BYTES - 1, false).unwrap_err(),
            "录音过短，请重试"
        );
        let ok = validate_recorded_pcm(64_000, false).unwrap();
        assert_eq!(ok, "已录制 2.0s（64000 字节 PCM）");
        let auto = validate_recorded_pcm(960_000, true).unwrap();
        assert_eq!(auto, "已录制 30.0s（960000 字节 PCM）（已达上限自动停止）");

        let tmp = std::env::temp_dir().join(format!(
            "doubao_voice_ui_short_rec_{}.json",
            std::process::id()
        ));
        let mut app = SettingsApp::new(Config::default(), tmp.clone());
        app.handle_recorded_pcm(vec![0u8; 64], false, None);
        assert_eq!(app.bench_status, "录音过短，请重试");
        assert!(app.record_summary.contains("录音过短"));
        assert!(app.bench_rows.lock().unwrap().is_empty());

        app.start_engine_benchmark_pcm(Arc::new(Vec::new()), None);
        assert_eq!(app.bench_status, "音频数据为空，请重试");
        assert!(app.bench_rows.lock().unwrap().is_empty());

        app.start_engine_benchmark(None);
        assert_eq!(app.bench_status, "请输入 WAV 文件路径");
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn pcm_sink_caps_buffer_at_max_bytes() {
        use doubao_voice_audio::AudioSink;
        let bytes = Arc::new(AtomicUsize::new(0));
        let sink = VecPcmSink::new(Arc::clone(&bytes), 10);
        sink.push(&[1, 2, 3, 4]);
        sink.push(&[5, 6, 7, 8, 9, 10, 11, 12]);
        sink.push(&[13, 14]);
        assert_eq!(bytes.load(Ordering::Relaxed), 10);
        assert_eq!(sink.take_pcm(), vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    }

    #[test]
    fn renders_engine_test_recording_and_error_states() {
        let tmp = std::env::temp_dir().join(format!(
            "doubao_voice_ui_rec_states_{}.json",
            std::process::id()
        ));
        let mut app = SettingsApp::new(Config::default(), tmp.clone());
        app.tab = UiTab::EngineTest;

        let mut target = cpui::Offscreen::new(840.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());

        *app.record_state.lock().unwrap() = EngineTestRecordState::Recording {
            started_at: Instant::now(),
            max_duration: ENGINE_TEST_MAX_RECORD_DURATION,
        };
        app.record_bytes.store(32_000, Ordering::Relaxed);
        app.record_meter.set(0.45);
        ctx.frame(&mut target, &mut app);
        let snap = target.snapshot();
        let bg = snap.pixels[0];
        let non_bg = snap.pixels.iter().filter(|&&p| p != bg).count();
        assert!(non_bg > 5_000);

        *app.record_state.lock().unwrap() =
            EngineTestRecordState::Error("打开麦克风失败: no audio input device available".into());
        ctx.frame(&mut target, &mut app);
        let snap = target.snapshot();
        let bg = snap.pixels[0];
        let non_bg = snap.pixels.iter().filter(|&&p| p != bg).count();
        assert!(non_bg > 5_000);

        let _ = std::fs::remove_file(&tmp);
    }
}

pub mod overlay;

pub use overlay::{
    run_overlay, OverlayApp, OverlayController, OverlayPhase, OVERLAY_CANVAS_H, OVERLAY_CANVAS_W,
};

use cpui::{App, Locale, Options, Ui, Waker};
use doubao_voice_asr::create_engine;
use doubao_voice_audio::WavPcm16;
use doubao_voice_core::{
    add_hotword, is_app_ignored, is_bare_alt_hotkey, load_hotwords, normalize_app_display_name,
    normalize_app_match_key, AsrEngineKind, Config, HotwordRule, ParagraphMode, PunctuationMode,
    VoiceMode, APP_DISPLAY_NAME, APP_NAME, APP_RELEASE,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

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

    pub fn start_engine_benchmark(&mut self, waker: Option<Waker>) {
        let path = PathBuf::from(self.wav_path.trim());
        if self.wav_path.trim().is_empty() {
            self.bench_status = "请输入 WAV 文件路径".to_string();
            return;
        }
        let wav = match WavPcm16::from_file(&path) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                self.bench_status = format!("读取 WAV 失败: {err}");
                return;
            }
        };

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
            "正在并发测试 {} 个引擎（{} 字节 PCM）",
            AsrEngineKind::ALL.len(),
            wav.pcm_bytes().len()
        );

        for (idx, &kind) in AsrEngineKind::ALL.iter().enumerate() {
            let rows_ref = Arc::clone(&self.bench_rows);
            let wav_ref = Arc::clone(&wav);
            let waker = waker.clone();
            thread::spawn(move || {
                let start = Instant::now();
                let outcome = (|| -> Result<String, String> {
                    let engine = create_engine(kind).map_err(|e| e.to_string())?;
                    let mut session = engine.start_session().map_err(|e| e.to_string())?;
                    for frame in wav_ref.frames_40ms() {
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

    fn render_settings_tab(&mut self, ui: &mut Ui<'_>) {
        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.heading("语音输入方式");
            ui.radio_group(&mut self.config.voice_mode)
                .horizontal()
                .children(|group| {
                    group.item(VoiceMode::Hold, "长按说话");
                    group.item(VoiceMode::HandsFree, "免按模式");
                });
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text("语音快捷键");
                ui.text_input(&mut self.config.hotkey).placeholder("RALT");
                ui.text("立即输入键");
                ui.text_input(&mut self.config.commit_key)
                    .placeholder("SPACE");
            });
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text("快捷切换：").muted();
                if ui.button("右 Alt (RALT)").clicked() {
                    self.config.hotkey = "RALT".to_string();
                }
                if ui.button("左 Alt (LALT)").clicked() {
                    self.config.hotkey = "LALT".to_string();
                }
            });
            if is_bare_alt_hotkey(&self.config.hotkey) {
                ui.switch(
                    &mut self.config.allow_both_alt,
                    "L/R ALT 支持（左右 Alt 均可触发）",
                );
            } else {
                ui.text("提示：当语音快捷键为 LALT 或 RALT 时，可开启「L/R ALT 支持」。")
                    .muted();
            }
            let ignored_count = self.config.ignored_apps.len();
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text(format!("已忽略应用：{ignored_count} 个")).muted();
                if ui.button("管理忽略应用…").clicked() {
                    self.tab = UiTab::IgnoredApps;
                }
            });
        });

        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.heading("识别引擎");
            ui.radio_group(&mut self.config.asr_engine)
                .children(|group| {
                    for &kind in AsrEngineKind::ALL {
                        group.item(kind, kind.label());
                    }
                });
        });

        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.heading("文字格式");
            ui.radio_group(&mut self.config.punctuation_mode)
                .horizontal()
                .children(|group| {
                    group.item(PunctuationMode::KeepAll, "保留全部");
                    group.item(PunctuationMode::RemovePeriod, "句末去句号");
                    group.item(PunctuationMode::RemoveTrailing, "句末去标点");
                    group.item(PunctuationMode::SpaceReplace, "空格代替");
                });
            ui.radio_group(&mut self.config.paragraph_mode)
                .horizontal()
                .children(|group| {
                    group.item(ParagraphMode::None, "不自动分段");
                    group.item(ParagraphMode::Blank, "分段空行");
                    group.item(ParagraphMode::Single, "分段不空行");
                });
            ui.switch(&mut self.config.zh_space, "汉字与数字/英文间加空格");
        });

        ui.card().w_fill().p(14).gap(8).children(|ui| {
            ui.heading("其他选项");
            #[cfg(windows)]
            ui.switch(&mut self.autostart, "开机自动启动");
            ui.switch(&mut self.config.show_overlay, "显示识别浮窗");
            ui.switch(&mut self.config.done_tip, "显示输入完成提示");
            ui.switch(&mut self.config.media_mute, "录音时静音其他程序");
            ui.switch(
                &mut self.config.clipboard_backup,
                "输入失败时自动复制到剪贴板",
            );
            ui.switch(&mut self.config.smart_text, "智能文字整理");
            ui.switch(&mut self.config.float_visible, "显示悬浮按钮");
        });

        ui.row().w_fill().gap(12).children(|ui| {
            if ui.button("保存设置").primary().clicked() {
                self.save();
            }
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

        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.heading("忽略的应用程序");
            ui.text("当以下应用程序处于前台窗口时，快捷键不会触发语音输入，按键将直接交给目标程序（例如飞书自带的 Alt 语音输入）。")
                .muted();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text_input(&mut self.ignored_app_input)
                    .placeholder("输入进程名，如 Feishu.exe");
                if ui.button("添加").primary().clicked() {
                    add_input = true;
                }
            });
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text("常用快捷添加：").muted();
                if ui.button("飞书 (Feishu.exe)").clicked() {
                    to_add = Some("Feishu.exe".to_string());
                }
                if ui.button("Lark (Lark.exe)").clicked() {
                    to_add = Some("Lark.exe".to_string());
                }
            });
            if !self.ignored_app_status.is_empty() {
                ui.text(&self.ignored_app_status).muted();
            }
        });

        let ignored_snapshot = self.config.ignored_apps.clone();
        ui.card().w_fill().p(14).gap(6).children(|ui| {
            ui.heading(format!("已忽略列表（{} 个）", ignored_snapshot.len()));
            if ignored_snapshot.is_empty() {
                ui.text("暂无忽略的应用程序").muted();
            } else {
                for app_name in &ignored_snapshot {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(app_name);
                        if ui.button("移除").clicked() {
                            to_remove = Some(app_name.clone());
                        }
                    });
                }
            }
        });

        let running_snapshot = self.running_apps.clone();
        ui.card().w_fill().p(14).gap(8).children(|ui| {
            ui.heading("从当前运行的应用快速选择");
            ui.row().w_fill().gap(8).children(|ui| {
                if ui.button("刷新运行中应用").clicked() {
                    refresh_apps = true;
                }
                ui.text(format!("检测到 {} 个应用", running_snapshot.len()))
                    .muted();
            });
            if running_snapshot.is_empty() {
                ui.text("未检测到其他可见桌面窗口，可点击刷新或在上方手动输入进程名")
                    .muted();
            } else {
                for entry in &running_snapshot {
                    let ignored = is_app_ignored(&entry.process_name, &ignored_snapshot);
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ignored {
                            if ui.button("已忽略（点击取消）").clicked() {
                                to_remove = Some(entry.process_name.clone());
                            }
                        } else if ui.button("+ 忽略").clicked() {
                            to_add = Some(entry.process_name.clone());
                        }
                        ui.text(format!("{}  —  {}", entry.process_name, entry.window_title));
                    });
                }
            }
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
        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.heading("添加热词规则");
            ui.text(format!("热词文件：{}", self.hotwords_path.display())).muted();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text_input(&mut self.hotword_src).placeholder("识别原文");
                ui.text("->");
                ui.text_input(&mut self.hotword_dst).placeholder("替换为");
                if ui.button("添加规则").primary().clicked() {
                    self.add_hotword_rule();
                }
            });
            if ui.button("重新加载列表").clicked() {
                self.hotwords = load_hotwords(&self.hotwords_path);
                self.hotword_status = format!("已重载 {} 条规则", self.hotwords.len());
            }
            if !self.hotword_status.is_empty() {
                ui.text(&self.hotword_status).muted();
            }
        });

        ui.card().w_fill().p(14).gap(6).children(|ui| {
            ui.heading(format!("当前规则（{} 条）", self.hotwords.len()));
            if self.hotwords.is_empty() {
                ui.text("暂无热词规则").muted();
            } else {
                for rule in &self.hotwords {
                    ui.text(format!("{}  ->  {}", rule.src, rule.dst));
                }
            }
        });
    }

    fn render_engine_test_tab(&mut self, ui: &mut Ui<'_>) {
        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.heading("多引擎 WAV 对比测试");
            ui.text("选择 16kHz 单声道 16-bit PCM WAV 文件，并发对比全部引擎的耗时与识别结果。")
                .muted();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text_input(&mut self.wav_path)
                    .placeholder(r"例如: test.wav");
                if ui.button("开始对比测试").primary().clicked() {
                    let waker = ui.waker();
                    self.start_engine_benchmark(Some(waker));
                }
            });
            if !self.bench_status.is_empty() {
                ui.text(&self.bench_status).muted();
            }
        });

        let snapshot: Vec<EngineBenchRow> = self
            .bench_rows
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        if !snapshot.is_empty() {
            let (fastest, slowest) = fastest_and_slowest(&snapshot);
            ui.card().w_fill().p(14).gap(8).children(|ui| {
                ui.heading("测试结果");
                if fastest.is_some() || slowest.is_some() {
                    let f = fastest.map(|k| k.short_name()).unwrap_or("-");
                    let s = slowest.map(|k| k.short_name()).unwrap_or("-");
                    ui.text(format!("最快：{f}   最慢：{s}")).muted();
                }
                for row in &snapshot {
                    let time_str = row
                        .elapsed_ms
                        .map(|ms| format!("{ms} ms"))
                        .unwrap_or_else(|| "-".to_string());
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(format!(
                            "[{}] {} ({time_str})",
                            row.status,
                            row.kind.short_name()
                        ));
                    });
                    if !row.text.is_empty() {
                        ui.text(&row.text).muted();
                    }
                }
            });
        }
    }
}

impl App for SettingsApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.apply_win_icon(ui);
        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().p(20).gap(14).children(|ui| {
                ui.heading(format!("{APP_DISPLAY_NAME} 设置 v{APP_RELEASE}"));
                ui.text("基于 CPUI（纯 CPU 渲染，无 GPU 常驻开销）").muted();

                ui.tabs(
                    &mut self.tab,
                    &[
                        (UiTab::Settings, "设置"),
                        (UiTab::IgnoredApps, "忽略应用"),
                        (UiTab::Hotwords, "热词"),
                        (UiTab::EngineTest, "引擎对比"),
                    ],
                )
                .line();

                match self.tab {
                    UiTab::Settings => self.render_settings_tab(ui),
                    UiTab::IgnoredApps => self.render_ignored_apps_tab(ui),
                    UiTab::Hotwords => self.render_hotwords_tab(ui),
                    UiTab::EngineTest => self.render_engine_test_tab(ui),
                }
            });
        });
    }
}

pub fn run_settings(config_path: PathBuf) -> Result<(), cpui::Error> {
    let cfg = Config::load(&config_path);
    let mut options = Options::new(format!("{APP_DISPLAY_NAME} 设置 v{APP_RELEASE}"))
        .app_id(APP_NAME)
        .size(760, 680)
        .min_size(560, 480)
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
        let mut target = cpui::Offscreen::new(760.0, 680.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let tmp = std::env::temp_dir().join(format!(
            "doubao_voice_ui_render_{}.json",
            std::process::id()
        ));
        let mut app = SettingsApp::new(Config::default(), tmp.clone());

        for tab in [
            UiTab::Settings,
            UiTab::IgnoredApps,
            UiTab::Hotwords,
            UiTab::EngineTest,
        ] {
            app.tab = tab;
            ctx.frame(&mut target, &mut app);
            let snap = target.snapshot();
            let bg = snap.pixels[0];
            let non_bg = snap.pixels.iter().filter(|&&p| p != bg).count();
            assert!(
                non_bg > 5_000,
                "tab {tab:?} rendered nearly blank ({non_bg} non-bg pixels)"
            );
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
}

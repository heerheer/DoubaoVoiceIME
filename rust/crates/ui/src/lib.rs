use cpui::{App, Options, Ui};
use doubao_voice_core::{
    AsrEngineKind, Config, ParagraphMode, PunctuationMode, VoiceMode, APP_RELEASE,
};
use std::path::PathBuf;

/// Lightweight CPU-rendered Settings window built with CPUI (`=0.4.3`).
pub struct SettingsApp {
    pub config: Config,
    pub config_path: PathBuf,
    pub status: String,
}

impl SettingsApp {
    pub fn new(config: Config, config_path: PathBuf) -> Self {
        Self {
            config,
            config_path,
            status: String::new(),
        }
    }

    pub fn save(&mut self) -> bool {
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
}

impl App for SettingsApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.scroll().w_fill().children(|ui| {
            ui.column().w_fill().p(20).gap(14).children(|ui| {
                ui.heading(format!("豆包语音输入 设置 v{APP_RELEASE}"));
                ui.text("基于 CPUI（纯 CPU 渲染，无 GPU 常驻开销）").muted();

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
            });
        });
    }
}

pub fn run_settings(config_path: PathBuf) -> Result<(), cpui::Error> {
    let cfg = Config::load(&config_path);
    let options = Options::new(format!("豆包语音输入 设置 v{APP_RELEASE}"));
    cpui::run(options, SettingsApp::new(cfg, config_path))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(non_snake_case)]

mod cli;
mod daemon;
mod state;

use cli::CliArgs;
use doubao_voice_asr::create_engine;
use doubao_voice_audio::WavPcm16;
use doubao_voice_core::{Config, APP_NAME, APP_RELEASE};
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match CliArgs::parse(env::args().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if args.settings {
        #[cfg(windows)]
        if doubao_voice_win_platform::win32::focus_window_by_title(
            &doubao_voice_ui::settings_window_title(),
        ) {
            return ExitCode::SUCCESS;
        }
        return match doubao_voice_ui::run_settings(PathBuf::from("config.json")) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("settings UI error: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let cfg = Config::load(Path::new("config.json"));
    let exe_path = env::current_exe().ok();
    doubao_voice_update::cleanup_update_artifacts(exe_path.as_deref());
    let engine_kind = args.engine.unwrap_or(cfg.asr_engine);
    println!("{APP_NAME} v{APP_RELEASE} engine={engine_kind}");

    if let Some(wav_path) = &args.wav {
        let wav = match WavPcm16::from_file(wav_path) {
            Ok(w) => w,
            Err(err) => {
                eprintln!("wav error: {err}");
                return ExitCode::FAILURE;
            }
        };
        let frame_count = wav.frames_40ms().count();
        println!(
            "wav loaded: {} ({} bytes, {} frames @ 40ms)",
            wav_path.display(),
            wav.pcm_bytes().len(),
            frame_count
        );

        if args.once {
            let engine = match create_engine(engine_kind) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("engine error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let mut session = match engine.start_session() {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("session error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            for frame in wav.frames_40ms() {
                if let Err(err) = session.push_pcm(frame) {
                    eprintln!("push error: {err}");
                    return ExitCode::FAILURE;
                }
            }
            let raw_text = match session.finish() {
                Ok(t) => t,
                Err(err) => {
                    eprintln!("asr error: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let formatted = daemon::postprocess_text(&raw_text, &cfg, Path::new("hotwords.txt"));
            println!("result: {formatted}");
        }
        return ExitCode::SUCCESS;
    }

    #[cfg(windows)]
    {
        return daemon::run_daemon(&args);
    }

    #[cfg(not(windows))]
    {
        let _ = state::AppState::Idle;
        println!("Live daemon mode is Windows-only; use --wav FILE --once or --settings.");
        ExitCode::SUCCESS
    }
}

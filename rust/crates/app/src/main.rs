mod cli;
mod state;

use cli::CliArgs;
use doubao_voice_asr::{create_engine, smart, SmartOutcome};
use doubao_voice_audio::WavPcm16;
use doubao_voice_core::{apply_hotwords, format_text, load_hotwords, Config, APP_RELEASE};
use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match CliArgs::parse(env::args().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let cfg = Config::load(Path::new("config.json"));
    let engine_kind = args.engine.unwrap_or(cfg.asr_engine);
    println!("DoubaoVoice (Rust rewrite) v{APP_RELEASE} engine={engine_kind}");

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
            let rules = load_hotwords(Path::new("hotwords.txt"));
            let mut formatted = apply_hotwords(
                &format_text(
                    &raw_text,
                    cfg.punctuation_mode,
                    cfg.paragraph_mode,
                    cfg.short_punct_chars,
                ),
                &rules,
            );
            if cfg.smart_text {
                if let Ok(SmartOutcome::Rewritten(rewritten)) = smart::organize(&formatted, 15) {
                    formatted = apply_hotwords(&rewritten, &rules);
                }
            }
            println!("result: {formatted}");
        }
    }

    let _ = state::AppState::Idle;
    ExitCode::SUCCESS
}

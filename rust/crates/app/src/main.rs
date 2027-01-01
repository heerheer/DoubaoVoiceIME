mod cli;
mod state;

use cli::CliArgs;
use doubao_voice_audio::WavPcm16;
use doubao_voice_core::{Config, APP_RELEASE};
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
    let engine = args.engine.unwrap_or(cfg.asr_engine);
    println!("DoubaoVoice (Rust rewrite) v{APP_RELEASE} engine={engine}");

    if let Some(wav_path) = &args.wav {
        match WavPcm16::from_file(wav_path) {
            Ok(wav) => {
                let frame_count = wav.frames_40ms().count();
                println!(
                    "wav loaded: {} ({} bytes, {} frames @ 40ms)",
                    wav_path.display(),
                    wav.pcm_bytes().len(),
                    frame_count
                );
            }
            Err(err) => {
                eprintln!("wav error: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    let _ = state::AppState::Idle;
    ExitCode::SUCCESS
}

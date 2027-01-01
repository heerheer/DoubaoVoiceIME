# DoubaoVoiceIME Rust Rewrite

This directory holds the incremental Rust rewrite of `DoubaoVoiceIME` on the `rust-rewrite` branch. The existing Python app in `app/` remains untouched while crates are migrated and verified phase by phase.

## Workspace Layout

- `crates/core`: `config.json` schema/IO, `hotwords.txt` parser and punctuation-tolerant replacer, paragraph/punctuation text formatter, engine definitions.
- `crates/audio`: 16 kHz mono PCM constants, lock-free-friendly `PreRollBuffer` ring buffer, atomic `PeakMeter`, `WavPcm16` reader/40 ms chunker, `AudioFanout`, pure-Rust resampler, and optional `cpal` live microphone capture (`capture` feature, enabled automatically on Windows builds of `crates/app`).
- `crates/asr`: Unified `AsrEngine`/`AsrSession` traits (`create_engine()` wired for all 5 cloud engines), protobuf/PKCS#7/Snappy codecs, **device ID persistence** (`identity.rs`: `qwen.json`, `doubao_api.json`, `baidu.json`, `wetype.json`), live streaming sessions for all 5 cloud engines (**iFlytek IAT v2**, **Qwen**, **Doubao API**, **Baidu HTTPS chunked**, **WeType secp128r1 WSS**), live **`smart::organize`** HTTP client (`ureq` + `rustls`), and Windows `app/opus.dll` FFI encoder (`doubao_api`/`baidu`/`wetype`).
- `crates/win-platform`: PR #25 full-format clipboard snapshot/restore with sequence-number guard, unified `inject_text` (`SendInput` Unicode + WeChat 4.x Qt snapshot paste + clipboard fallback), `SingleInstance` mutex, exact-modifier hotkey matching (`effective_modifiers` for `RALT`/`LALT`), `WH_KEYBOARD_LL`/`WH_MOUSE_LL` global hooks with live reload & `CommitNow`, and `Shell_NotifyIconW` system tray icon with context menu (`设置…` / `重新加载配置` / `退出`).
- `crates/ui`: **CPUI** (`=0.4.3`, CPU-rendered native UI, Apache-2.0) Settings window wired directly to `doubao-voice-core::Config` (`cargo run -p doubao-voice-ui`, or `doubao-voice.exe --settings`).
- `crates/app`: Minimal usable **Windows daemon** (`SingleInstance` + `MicCapture` + global hooks + non-blocking `SessionAudioSink` + `postprocess_text` + `win32::inject_text` + tray menu spawning `--settings`), plus cross-platform `--once --wav FILE` CLI and deterministic `AppState` machine.

## Verification & Artifacts

```bash
cd rust
cargo test --workspace
cargo build --workspace --release
```

GitHub Actions (`rust-check.yml`) tests and builds on both `ubuntu-latest` and `windows-latest`, uploading `doubao-voice.exe` and `opus.dll` as the `DoubaoVoice-rust-<sha>` workflow artifact on Windows. Place `doubao-voice.exe` and `opus.dll` in the same directory to run.

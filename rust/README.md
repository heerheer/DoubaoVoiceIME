# DoubaoVoiceIME Rust Rewrite

This directory holds the Rust rewrite of `DoubaoVoiceIME` on the `rust-rewrite` branch. The existing Python app in `app/` remains untouched while the Rust rewrite is developed and verified.

## Workspace Layout

- `crates/core`: `config.json` schema/IO, `hotwords.txt` parser and punctuation-tolerant replacer, paragraph/punctuation text formatter, engine definitions, and daily rotating file logger (`log.rs`: `logs/voice_ime-YYYY-MM-DD.log`).
- `crates/audio`: 16 kHz mono PCM constants, lock-free-friendly `PreRollBuffer` ring buffer, atomic `PeakMeter`, `WavPcm16` reader/40 ms chunker, `AudioFanout`, pure-Rust resampler, and optional `cpal` live microphone capture (`capture` feature, enabled automatically on Windows builds of `crates/app`).
- `crates/asr`: Unified `AsrEngine`/`AsrSession` traits (`create_engine()` wired for **all 6 engines**), protobuf/PKCS#7/Snappy codecs, **device ID persistence** (`identity.rs`: `qwen.json`, `doubao_api.json`, `baidu.json`, `wetype.json`), live streaming sessions for all 5 cloud engines (**iFlytek IAT v2**, **Qwen**, **Doubao API**, **Baidu HTTPS chunked**, **WeType secp128r1 WSS**), local **Doubao SAMI Core DLL** engine (`doubao_local.rs`: `audioeffect-mt.dll` + `sscronet.dll`), live **`smart::organize`** HTTP client (`ureq` + `rustls`), and Windows `app/opus.dll` FFI encoder (`doubao_api`/`baidu`/`wetype`).
- `crates/win-platform`: PR #25 full-format clipboard snapshot/restore with sequence-number guard, unified `inject_text` (`SendInput` Unicode + WeChat 4.x Qt snapshot paste + clipboard fallback), `SingleInstance` mutex, exact-modifier hotkey matching (`effective_modifiers` for `RALT`/`LALT`), `WH_KEYBOARD_LL`/`WH_MOUSE_LL` global hooks with live reload & `CommitNow`, `Shell_NotifyIconW` system tray icon with context menu (`设置…` / `重新加载配置` / `退出`), **HKCU Run autostart** (`autostart.rs`), **WASAPI session media mute** (`media_mute.rs`), floating toggle button + `apply_overlay_ex_styles` helper (`overlay.rs`).
- `crates/ui`: **CPUI** (`=0.4.3`, CPU-rendered native UI, Apache-2.0) tabbed Settings window (`设置` / `热词` / `引擎对比`) with Windows autostart toggle, live hotword rule editor, concurrent multi-engine WAV benchmark runner (`cargo run -p doubao-voice-ui`, or `doubao-voice.exe --settings`), and **transparent Hex/Typeless-style floating capsule overlay** (`overlay.rs`: 4-state spring/easing motion, live equalizer, processing shimmer/spinner, checkmark draw, error shake, auto-dismiss).
- `crates/app`: Full **Windows daemon** (`SingleInstance` + daily log + `refresh_autostart()` + `MicCapture` + `Hold`/`HandsFree` modes + global hooks + non-blocking `SessionAudioSink` & recognition worker + `MediaMuter` + CPUI `OverlayController` on main thread + `FloatButtonHandle` + `postprocess_text_with_stage` + `win32::inject_text` + tray menu spawning `--settings`), plus cross-platform `--once --wav FILE` CLI and deterministic `AppState` machine.

## Verification & Artifacts

```bash
cd rust
cargo test --workspace
cargo build --workspace --release
```

GitHub Actions (`rust-check.yml`) tests and builds on both `ubuntu-latest` and `windows-latest`, uploading a ready-to-run `release-bundle/` artifact (`DoubaoVoice-rust-<sha>`) containing:

- `doubao-voice.exe`
- `opus.dll`
- `dll/audioeffect-mt.dll`
- `dll/sscronet.dll`

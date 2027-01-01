# DoubaoVoiceIME Rust Rewrite

This directory holds the incremental Rust rewrite of `DoubaoVoiceIME` on the `rust-rewrite` branch. The existing Python app in `app/` remains untouched while crates are migrated and verified phase by phase.

## Workspace Layout

- `crates/core`: `config.json` schema/IO, `hotwords.txt` parser and punctuation-tolerant replacer, paragraph/punctuation text formatter, engine definitions.
- `crates/audio`: 16 kHz mono PCM constants, lock-free-friendly `PreRollBuffer` ring buffer, atomic `PeakMeter`, `WavPcm16` reader/40 ms chunker, `AudioFanout`.
- `crates/asr`: Unified `AsrEngine`/`AsrSession` traits (`create_engine()` wired for all 5 cloud engines), protobuf/PKCS#7/Snappy codecs, **device ID persistence** (`identity.rs`: `qwen.json`, `doubao_api.json`, `baidu.json`, `wetype.json`), live streaming sessions for all 5 cloud engines (**iFlytek IAT v2**, **Qwen**, **Doubao API**, **Baidu HTTPS chunked**, **WeType secp128r1 WSS**), live **`smart::organize`** HTTP client (`ureq` + `rustls`), and Windows `app/opus.dll` FFI encoder (`doubao_api`/`baidu`/`wetype`).
- `crates/win-platform`: PR #25 full-format clipboard snapshot policy and sequence-number guard, exact-modifier hotkey matching, WeChat 4.x Qt injection strategy (Win32 `windows-rs` bindings next).
- `crates/ui`: **CPUI** (`=0.4.3`, CPU-rendered native UI, Apache-2.0) Settings window wired directly to `doubao-voice-core::Config` (`cargo run -p doubao-voice-ui`).
- `crates/app`: CLI argument parser matching `README.md`, deterministic `AppState` machine, and live `--once --wav FILE --engine ifly` recognition pipeline (with hotwords, text formatting, and optional smart organize).

## Verification

```bash
cd rust
cargo test --workspace
cargo build --workspace --release
```

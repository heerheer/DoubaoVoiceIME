# DoubaoVoiceIME Rust Rewrite

This directory holds the incremental Rust rewrite of `DoubaoVoiceIME` on the `rust-rewrite` branch. The existing Python app in `app/` remains untouched while crates are migrated and verified phase by phase.

## Workspace Layout

- `crates/core`: `config.json` schema/IO, `hotwords.txt` parser and punctuation-tolerant replacer, paragraph/punctuation text formatter, engine definitions.
- `crates/audio`: 16 kHz mono PCM constants, lock-free-friendly `PreRollBuffer` ring buffer, atomic `PeakMeter`, `WavPcm16` reader/40 ms chunker, `AudioFanout`.
- `crates/asr`: Unified `AsrEngine`/`AsrSession` traits, protobuf varint wire codec, PKCS#7, Snappy codec, and `api_smart` request/response parser (cloud WebSocket/HTTP clients and local DLL loader next).
- `crates/win-platform`: PR #25 full-format clipboard snapshot policy and sequence-number guard, exact-modifier hotkey matching, WeChat 4.x Qt injection strategy (Win32 `windows-rs` bindings next).
- `crates/ui` *(planned)*: **CPUI** (`=0.4.3`, CPU-rendered native UI, Apache-2.0) for Settings and Engine Comparison windows; evaluate lightweight Win32 layered windows if frameless/no-activate overlay styling needs custom `WS_EX_NOACTIVATE` handling.
- `crates/app`: CLI argument parser matching `README.md`, deterministic `AppState` machine, and runnable entry point.

## Verification

```bash
cd rust
cargo test --workspace
cargo build --workspace --release
```

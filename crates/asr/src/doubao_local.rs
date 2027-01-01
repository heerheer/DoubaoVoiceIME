use crate::identity;
use crate::{AsrEngine, AsrError, AsrSession};
use doubao_voice_core::AsrEngineKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const LOCAL_ID_FILE: &str = "doubao_local.json";
pub const AID: u32 = 685_343;
pub const APP_VERSION: &str = "0.9.3";
pub const QUIC_URL: &str = "wss://frontier-audio-ime-quic.doubao.com/api/v1/ws";
pub const WS_URL: &str = "wss://frontier-audio-ime-ws.doubao.com/ocean/api/v1/ws";
pub const PROTO_JSON: &str = r#"{"proto-version":"v2"}"#;
pub const APPKEY: &str = "OrnqKvSSrs";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalIdentity {
    pub device_id: String,
    #[serde(default)]
    pub fail_streak: u32,
    #[serde(default)]
    pub last_rotate: f64,
}

/// Generates a random 16-digit numeric device ID matching `_new_device_id()` in `app/voice_ime.py`.
pub fn new_device_id() -> String {
    let raw = u64::from_le_bytes(Uuid::new_v4().as_bytes()[..8].try_into().unwrap());
    let num = (raw % 9_000_000_000_000_000) + 1_000_000_000_000_000;
    num.to_string()
}

pub fn load_or_create_local_identity() -> LocalIdentity {
    if let Some(saved) = identity::load_data::<LocalIdentity>(LOCAL_ID_FILE) {
        if (10..=20).contains(&saved.device_id.len())
            && saved.device_id.bytes().all(|b| b.is_ascii_digit())
        {
            return saved;
        }
    }
    let fresh = LocalIdentity {
        device_id: new_device_id(),
        fail_streak: 0,
        last_rotate: 0.0,
    };
    let _ = identity::save_data(LOCAL_ID_FILE, &fresh);
    fresh
}

pub fn rotate_local_device_id(old_did: &str) -> String {
    let mut new_did = new_device_id();
    while new_did == old_did {
        new_did = new_device_id();
    }
    let updated = LocalIdentity {
        device_id: new_did.clone(),
        fail_streak: 0,
        last_rotate: (identity::now_ms() as f64) / 1000.0,
    };
    let _ = identity::save_data(LOCAL_ID_FILE, &updated);
    new_did
}

/// Parses a SAMI Core JSON callback payload into `(text, is_interim)`.
pub fn parse_sami_json(raw: &[u8]) -> Option<(String, bool)> {
    let obj: Value = serde_json::from_slice(raw).ok()?;
    let r0 = obj.get("results")?.as_array()?.first()?.as_object()?;
    let text = r0.get("text")?.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let is_interim = r0
        .get("is_interim")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Some((text.to_string(), is_interim))
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DoubaoLocalEngine;

impl DoubaoLocalEngine {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use libloading::{Library, Symbol};
    use serde_json::json;
    use std::ffi::{c_int, c_void, CStr, CString};
    use std::path::PathBuf;
    use std::ptr;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    };
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;

    const CHUNK_BYTES: usize = 1_280;
    const MAX_PENDING_BYTES: usize = 16_000 * 2 * 30;

    type FnInitContext = unsafe extern "C" fn(c_int, *const c_void) -> c_int;
    type FnCreateHandle = unsafe extern "C" fn(*mut *mut c_void, c_int, *const c_void) -> c_int;
    type FnProcess = unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void) -> c_int;
    type FnSetProperty = unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> c_int;
    type FnDestroyHandle = unsafe extern "C" fn(*mut c_void) -> c_int;
    type CallbackFn = unsafe extern "C" fn(*const c_void, *mut c_void);

    #[repr(C)]
    struct SamiBlock {
        kind: i32,
        size: i32,
        data: *mut c_void,
        a: i64,
        b: i64,
    }

    #[derive(Default)]
    struct CallbackState {
        text: String,
        is_final: bool,
    }

    static ACTIVE_CB: OnceLock<Mutex<Option<Arc<(Mutex<CallbackState>, Condvar)>>>> =
        OnceLock::new();

    unsafe extern "C" fn sami_callback(block: *const c_void, _ud: *mut c_void) {
        if block.is_null() {
            return;
        }
        let kind = *(block as *const i32);
        let dp = *((block as *const u8).add(8) as *const usize);
        if kind == 0x258 && dp != 0 {
            let jp = *((dp as *const u8).add(0x30) as *const *const std::os::raw::c_char);
            if !jp.is_null() {
                let raw = CStr::from_ptr(jp).to_bytes();
                if raw.first() == Some(&b'{') {
                    if let Some((text, is_interim)) = parse_sami_json(raw) {
                        if let Some(slot) = ACTIVE_CB.get() {
                            if let Ok(guard) = slot.lock() {
                                if let Some(shared) = guard.as_ref() {
                                    let (lock, cvar) = &**shared;
                                    let mut st = lock.lock().unwrap();
                                    st.text = text;
                                    if !is_interim {
                                        st.is_final = true;
                                        cvar.notify_all();
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn find_dll_dir() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("dll"));
            }
        }
        candidates.push(PathBuf::from("dll"));
        candidates.push(PathBuf::from("assets/dll"));
        candidates.push(PathBuf::from("../assets/dll"));
        candidates.push(PathBuf::from("../../assets/dll"));
        candidates
            .into_iter()
            .find(|d| d.join("audioeffect-mt.dll").is_file())
    }

    fn put_u64(buf: &mut [u8], off: usize, val: u64) {
        buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
    }

    fn put_u32(buf: &mut [u8], off: usize, val: u32) {
        buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    struct SamiCore {
        lib: Library,
        cfg: Box<[u8; 0x100]>,
        _cb_array: Box<[u64; 5]>,
        _kept: Vec<CString>,
    }

    unsafe impl Send for SamiCore {}
    unsafe impl Sync for SamiCore {}

    static SAMI_CORE: OnceLock<Result<Arc<SamiCore>, String>> = OnceLock::new();

    fn get_core() -> Result<Arc<SamiCore>, AsrError> {
        let res = SAMI_CORE.get_or_init(|| {
            let dll_dir = match find_dll_dir() {
                Some(d) => d,
                None => crate::runtime_dlls::ensure_doubao_dll_dir().map_err(|e| {
                    format!("missing dll/audioeffect-mt.dll and extraction failed: {e}")
                })?,
            };
            let wide_dir: Vec<u16> = dll_dir
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                SetDllDirectoryW(wide_dir.as_ptr());
            }
            let lib = unsafe { Library::new(dll_dir.join("audioeffect-mt.dll")) }
                .map_err(|e| format!("failed to load audioeffect-mt.dll: {e}"))?;

            let id = load_or_create_local_identity();
            let token = json!({ "device_id": id.device_id, "aid": AID.to_string() }).to_string();
            let ctx = json!({
                "screen_width": 1920,
                "screen_height": 1080,
                "device_platform": "windows",
                "device_brand": "PC",
                "device_model": "PC",
                "os_version": "Windows 10",
                "device_type": "release",
                "channel": "ImeService",
                "app_name": "oime_windows",
                "aid": AID.to_string(),
                "os": "windows",
                "device_id": id.device_id,
                "version_name": APP_VERSION,
                "app_version": APP_VERSION,
                "cellularProvider": "",
                "region": "cn",
            })
            .to_string();

            let mut kept: Vec<CString> = Vec::new();
            let mut keep = |s: &str| -> u64 {
                let cs = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
                let p = cs.as_ptr() as u64;
                kept.push(cs);
                p
            };

            let p_quic = keep(QUIC_URL);
            let p_ws = keep(WS_URL);
            let p_proto = keep(PROTO_JSON);
            let p_appkey = keep(APPKEY);
            let p_ctx = keep(&ctx);
            let p_did = keep(&id.device_id);
            let p_ver = keep(APP_VERSION);
            let p_token = keep(&token);
            let p_empty = keep("");
            let p_opus = keep("speech_opus");
            let p_zh = keep("zh");
            let p_extra = keep("{}");
            let p_app_name = keep("oime_windows");

            unsafe {
                let init_ctx: Symbol<FnInitContext> = lib
                    .get(b"SAMICoreInitContext\0")
                    .map_err(|e| format!("missing SAMICoreInitContext: {e}"))?;

                let mut ctx12 = [0u8; 0x40];
                put_u64(&mut ctx12, 0x00, p_quic);
                put_u64(&mut ctx12, 0x08, p_proto);
                put_u64(&mut ctx12, 0x10, p_ctx);
                put_u32(&mut ctx12, 0x18, 10);
                put_u32(&mut ctx12, 0x1C, AID);
                put_u64(&mut ctx12, 0x20, p_did);
                put_u64(&mut ctx12, 0x28, p_ver);
                put_u32(&mut ctx12, 0x34, 5000);
                put_u32(&mut ctx12, 0x38, 3);
                init_ctx(12, ctx12.as_ptr() as *const c_void);

                let tmo: u32 = 3000;
                init_ctx(14, (&tmo as *const u32) as *const c_void);

                let mut pool7 = [0u8; 0x10];
                put_u32(&mut pool7, 0x00, 5);
                put_u32(&mut pool7, 0x04, 5000);
                put_u32(&mut pool7, 0x08, 500);
                init_ctx(7, pool7.as_ptr() as *const c_void);
            }

            thread::sleep(Duration::from_millis(3500));

            let cb_fn: CallbackFn = sami_callback;
            let cb_addr = cb_fn as usize as u64;
            let cb_array = Box::new([cb_addr; 5]);

            let mut cfg = Box::new([0u8; 0x100]);
            put_u64(&mut *cfg, 0x00, p_ws);
            put_u64(&mut *cfg, 0x08, p_appkey);
            put_u64(&mut *cfg, 0x10, p_proto);
            put_u64(&mut *cfg, 0x18, p_ctx);
            put_u64(&mut *cfg, 0x28, p_empty);
            put_u32(&mut *cfg, 0x38, 1);
            put_u64(&mut *cfg, 0x40, p_token);
            put_u64(&mut *cfg, 0x48, p_opus);
            put_u32(&mut *cfg, 0x50, 16000);
            put_u32(&mut *cfg, 0x54, 1);
            put_u32(&mut *cfg, 0x58, 5000);
            put_u32(&mut *cfg, 0x5C, 1);
            put_u64(&mut *cfg, 0x60, p_zh);
            put_u64(&mut *cfg, 0x68, p_extra);
            put_u64(&mut *cfg, 0xA0, cb_array.as_ptr() as u64);
            put_u64(&mut *cfg, 0xA8, p_app_name);
            cfg[0xB0] = 1;
            put_u32(&mut *cfg, 0xB8, 1);
            put_u32(&mut *cfg, 0xBC, 7);
            put_u32(&mut *cfg, 0xCC, 9500);
            put_u32(&mut *cfg, 0xD0, 6000);
            put_u32(&mut *cfg, 0xD4, 8500);
            put_u32(&mut *cfg, 0xD8, 40);
            put_u32(&mut *cfg, 0xE0, 1);
            put_u64(&mut *cfg, 0xE8, p_empty);

            Ok(Arc::new(SamiCore {
                lib,
                cfg,
                _cb_array: cb_array,
                _kept: kept,
            }))
        });

        res.clone().map_err(AsrError::Protocol)
    }

    pub struct DoubaoLocalSession {
        core: Arc<SamiCore>,
        handle: *mut c_void,
        audio: Arc<Mutex<Vec<u8>>>,
        cb_state: Arc<(Mutex<CallbackState>, Condvar)>,
        stop: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
        feeder: Option<JoinHandle<()>>,
    }

    unsafe impl Send for DoubaoLocalSession {}

    impl DoubaoLocalEngine {
        pub(super) fn start_win_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
            let core = get_core()?;
            let mut handle: *mut c_void = ptr::null_mut();
            let rc = unsafe {
                let create: Symbol<FnCreateHandle> = core
                    .lib
                    .get(b"SAMICoreCreateHandleByIdentify\0")
                    .map_err(|e| AsrError::Protocol(format!("missing create symbol: {e}")))?;
                create(&mut handle, 670, core.cfg.as_ptr() as *const c_void)
            };
            if rc != 0 || handle.is_null() {
                return Err(AsrError::Protocol(format!(
                    "SAMICoreCreateHandleByIdentify failed rc={rc}"
                )));
            }

            let cb_state = Arc::new((Mutex::new(CallbackState::default()), Condvar::new()));
            let slot = ACTIVE_CB.get_or_init(|| Mutex::new(None));
            if let Ok(mut g) = slot.lock() {
                *g = Some(Arc::clone(&cb_state));
            }

            let audio = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let cancelled = Arc::new(AtomicBool::new(false));

            let core_f = Arc::clone(&core);
            let audio_f = Arc::clone(&audio);
            let stop_f = Arc::clone(&stop);
            let cancel_f = Arc::clone(&cancelled);
            let h_usize = handle as usize;

            let feeder = thread::spawn(move || {
                let h = h_usize as *mut c_void;
                let t0 = Instant::now();
                let mut n: u64 = 0;
                let mut errors: u32 = 0;

                while !stop_f.load(Ordering::Relaxed) {
                    let chunk = {
                        let mut guard = audio_f.lock().unwrap();
                        if guard.len() >= CHUNK_BYTES {
                            Some(guard.drain(..CHUNK_BYTES).collect::<Vec<u8>>())
                        } else {
                            None
                        }
                    };
                    let Some(mut data) = chunk else {
                        thread::sleep(Duration::from_millis(4));
                        continue;
                    };
                    let blk = SamiBlock {
                        kind: 0,
                        size: data.len() as i32,
                        data: data.as_mut_ptr() as *mut c_void,
                        a: 0,
                        b: 0,
                    };
                    let rc = unsafe {
                        match core_f.lib.get::<FnProcess>(b"SAMICoreProcess\0") {
                            Ok(process) => {
                                process(h, (&blk as *const SamiBlock) as *const c_void, ptr::null_mut())
                            }
                            Err(_) => -1,
                        }
                    };
                    n += 1;
                    if rc != 0 {
                        errors += 1;
                        if errors >= 3 {
                            break;
                        }
                    }
                    let backlog = audio_f.lock().unwrap().len();
                    if backlog < 4_800 {
                        let target = t0 + Duration::from_millis(n * 40);
                        let now = Instant::now();
                        if target > now {
                            thread::sleep(target - now);
                        }
                    }
                }

                if !cancel_f.load(Ordering::Relaxed) {
                    let mut tail = {
                        let mut guard = audio_f.lock().unwrap();
                        std::mem::take(&mut *guard)
                    };
                    if !tail.is_empty() {
                        let blk = SamiBlock {
                            kind: 0,
                            size: tail.len() as i32,
                            data: tail.as_mut_ptr() as *mut c_void,
                            a: 0,
                            b: 0,
                        };
                        unsafe {
                            if let Ok(process) = core_f.lib.get::<FnProcess>(b"SAMICoreProcess\0") {
                                process(h, (&blk as *const SamiBlock) as *const c_void, ptr::null_mut());
                            }
                        }
                    }
                }
            });

            Ok(Box::new(DoubaoLocalSession {
                core,
                handle,
                audio,
                cb_state,
                stop,
                cancelled,
                feeder: Some(feeder),
            }))
        }
    }

    impl AsrSession for DoubaoLocalSession {
        fn push_pcm(&mut self, pcm_bytes: &[u8]) -> Result<(), AsrError> {
            if self.cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let mut guard = self.audio.lock().unwrap();
            guard.extend_from_slice(pcm_bytes);
            if guard.len() > MAX_PENDING_BYTES {
                let drop_n = guard.len() - MAX_PENDING_BYTES;
                guard.drain(..drop_n);
            }
            Ok(())
        }

        fn finish(&mut self) -> Result<String, AsrError> {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(feeder) = self.feeder.take() {
                let _ = feeder.join();
            }
            if !self.cancelled.load(Ordering::Relaxed) && !self.handle.is_null() {
                unsafe {
                    if let Ok(set_prop) = self.core.lib.get::<FnSetProperty>(b"SAMICoreSetProperty\0")
                    {
                        set_prop(self.handle, 0xA2A, ptr::null());
                    }
                }
                let (lock, cvar) = &*self.cb_state;
                let guard = lock.lock().unwrap();
                let _ = cvar.wait_timeout_while(guard, Duration::from_secs(4), |s| !s.is_final);
            }
            let text = self.cb_state.0.lock().unwrap().text.clone();
            if text.trim().is_empty() {
                Err(AsrError::EmptyResult)
            } else {
                Ok(text)
            }
        }

        fn cancel(&mut self) {
            self.cancelled.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
            if let Some(feeder) = self.feeder.take() {
                let _ = feeder.join();
            }
        }

        fn interim_text(&self) -> Option<String> {
            let guard = self.cb_state.0.try_lock().ok()?;
            crate::non_empty_trimmed(&guard.text)
        }
    }

    impl Drop for DoubaoLocalSession {
        fn drop(&mut self) {
            self.cancel();
            if let Some(slot) = ACTIVE_CB.get() {
                if let Ok(mut g) = slot.lock() {
                    *g = None;
                }
            }
            if !self.handle.is_null() {
                unsafe {
                    if let Ok(destroy) =
                        self.core.lib.get::<FnDestroyHandle>(b"SAMICoreDestroyHandle\0")
                    {
                        destroy(self.handle);
                    }
                }
                self.handle = ptr::null_mut();
            }
        }
    }
}

impl AsrEngine for DoubaoLocalEngine {
    fn kind(&self) -> AsrEngineKind {
        AsrEngineKind::Doubao
    }

    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        #[cfg(windows)]
        {
            self.start_win_session()
        }
        #[cfg(not(windows))]
        {
            Err(AsrError::Protocol(
                "doubao local SDK requires Windows assets/dll/audioeffect-mt.dll".to_string(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_16_digit_numeric_device_id() {
        let did = new_device_id();
        assert_eq!(did.len(), 16);
        assert!(did.bytes().all(|b| b.is_ascii_digit()));
    }

    #[test]
    fn parses_sami_interim_and_final_json() {
        let interim = br#"{"results":[{"text":"hello","is_interim":true}]}"#;
        assert_eq!(parse_sami_json(interim), Some(("hello".to_string(), true)));

        let fin = r#"{"results":[{"text":"你好世界","is_interim":false}]}"#.as_bytes();
        assert_eq!(
            parse_sami_json(fin),
            Some(("你好世界".to_string(), false))
        );
        assert_eq!(parse_sami_json(br#"{"results":[]}"#), None);
    }

    #[test]
    fn local_identity_serializes_roundtrip() {
        let id = LocalIdentity {
            device_id: "1234567890123456".to_string(),
            fail_streak: 2,
            last_rotate: 123.5,
        };
        let json = serde_json::to_string(&id).unwrap();
        let back: LocalIdentity = serde_json::from_str(&json).unwrap();
        assert_eq!(back, id);
    }
}

use std::ffi::c_void;
use std::ptr;
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
const IID_IMM_DEVICE: GUID = GUID::from_u128(0xD666063F_1587_4E43_81F1_B948E807363F);
const IID_IAUDIO_SESSION_MANAGER2: GUID = GUID::from_u128(0x77AA99A0_1BD6_484F_8BC7_2C654C9A9B6F);
const IID_IAUDIO_SESSION_ENUMERATOR: GUID = GUID::from_u128(0xE2F5BB11_0570_40CA_ACDD_3AA01277DEE8);
const IID_IAUDIO_SESSION_CONTROL: GUID = GUID::from_u128(0xF4B1A599_7266_4319_A8CA_E70ACB11E8CD);
const IID_ISIMPLE_AUDIO_VOLUME: GUID = GUID::from_u128(0x87CE5498_68D6_44E5_9215_6DA47EF883D8);

const E_RENDER: i32 = 0;
const E_CONSOLE: i32 = 0;
const AUDIO_SESSION_STATE_ACTIVE: i32 = 1;
const S_OK: HRESULT = 0;
const S_FALSE: HRESULT = 1;
const RPC_E_CHANGED_MODE: HRESULT = 0x80010106u32 as i32;

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IMMDeviceEnumeratorVtbl {
    base: IUnknownVtbl,
    enum_audio_endpoints:
        unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void) -> HRESULT,
    get_default_audio_endpoint:
        unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IMMDeviceVtbl {
    base: IUnknownVtbl,
    activate: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        u32,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IAudioSessionManager2Vtbl {
    base: IUnknownVtbl,
    get_audio_session_control:
        unsafe extern "system" fn(*mut c_void, *const GUID, u32, *mut *mut c_void) -> HRESULT,
    get_simple_audio_volume:
        unsafe extern "system" fn(*mut c_void, *const GUID, u32, *mut *mut c_void) -> HRESULT,
    get_session_enumerator: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IAudioSessionEnumeratorVtbl {
    base: IUnknownVtbl,
    get_count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    get_session: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IAudioSessionControlVtbl {
    base: IUnknownVtbl,
    get_state: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
}

#[repr(C)]
struct ISimpleAudioVolumeVtbl {
    base: IUnknownVtbl,
    set_master_volume: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> HRESULT,
    get_master_volume: unsafe extern "system" fn(*mut c_void, *mut f32) -> HRESULT,
    set_mute: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> HRESULT,
    get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
}

#[inline]
unsafe fn vtbl<T>(obj: *mut c_void) -> *const T {
    *(obj as *const *const T)
}

#[inline]
unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        ((*vtbl::<IUnknownVtbl>(obj)).release)(obj);
    }
}

/// Temporarily mutes active WASAPI audio render sessions during voice capture
/// and restores them when recording ends or the muter is dropped.
pub struct MediaMuter {
    co_init: bool,
    muted: Vec<*mut c_void>,
}

impl Default for MediaMuter {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaMuter {
    pub fn new() -> Self {
        let _ = IID_IMM_DEVICE;
        let _ = IID_IAUDIO_SESSION_CONTROL;
        let co_init = unsafe {
            let hr = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32);
            hr == S_OK || hr == S_FALSE
        };
        Self {
            co_init,
            muted: Vec::new(),
        }
    }

    fn ensure_com(&mut self) -> bool {
        if self.co_init {
            return true;
        }
        let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        if hr == S_OK || hr == S_FALSE {
            self.co_init = true;
            true
        } else {
            hr == RPC_E_CHANGED_MODE
        }
    }

    /// Mutes all currently active, unmuted render audio sessions.
    /// Returns the number of sessions newly muted.
    pub fn mute_playing(&mut self) -> usize {
        if !self.muted.is_empty() {
            return self.muted.len();
        }
        if !self.ensure_com() {
            return 0;
        }

        let mut count_muted = 0usize;
        unsafe {
            let mut enumerator: *mut c_void = ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_MM_DEVICE_ENUMERATOR,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IMM_DEVICE_ENUMERATOR,
                &mut enumerator,
            );
            if hr < 0 || enumerator.is_null() {
                return 0;
            }

            let mut device: *mut c_void = ptr::null_mut();
            let hr = ((*vtbl::<IMMDeviceEnumeratorVtbl>(enumerator)).get_default_audio_endpoint)(
                enumerator,
                E_RENDER,
                E_CONSOLE,
                &mut device,
            );
            release(enumerator);
            if hr < 0 || device.is_null() {
                return 0;
            }

            let mut mgr: *mut c_void = ptr::null_mut();
            let hr = ((*vtbl::<IMMDeviceVtbl>(device)).activate)(
                device,
                &IID_IAUDIO_SESSION_MANAGER2,
                CLSCTX_ALL,
                ptr::null_mut(),
                &mut mgr,
            );
            release(device);
            if hr < 0 || mgr.is_null() {
                return 0;
            }

            let mut sessions: *mut c_void = ptr::null_mut();
            let hr = ((*vtbl::<IAudioSessionManager2Vtbl>(mgr)).get_session_enumerator)(
                mgr,
                &mut sessions,
            );
            release(mgr);
            if hr < 0 || sessions.is_null() {
                return 0;
            }

            let mut count: i32 = 0;
            let hr = ((*vtbl::<IAudioSessionEnumeratorVtbl>(sessions)).get_count)(
                sessions, &mut count,
            );
            if hr >= 0 {
                for i in 0..count {
                    let mut ctrl: *mut c_void = ptr::null_mut();
                    if ((*vtbl::<IAudioSessionEnumeratorVtbl>(sessions)).get_session)(
                        sessions, i, &mut ctrl,
                    ) < 0
                        || ctrl.is_null()
                    {
                        continue;
                    }

                    let mut state: i32 = 0;
                    let active = ((*vtbl::<IAudioSessionControlVtbl>(ctrl)).get_state)(
                        ctrl, &mut state,
                    ) >= 0
                        && state == AUDIO_SESSION_STATE_ACTIVE;
                    if !active {
                        release(ctrl);
                        continue;
                    }

                    let mut vol: *mut c_void = ptr::null_mut();
                    let qhr = ((*vtbl::<IUnknownVtbl>(ctrl)).query_interface)(
                        ctrl,
                        &IID_ISIMPLE_AUDIO_VOLUME,
                        &mut vol,
                    );
                    release(ctrl);
                    if qhr < 0 || vol.is_null() {
                        continue;
                    }

                    let mut is_muted: i32 = 0;
                    let ghr = ((*vtbl::<ISimpleAudioVolumeVtbl>(vol)).get_mute)(vol, &mut is_muted);
                    if ghr >= 0 && is_muted == 0 {
                        if ((*vtbl::<ISimpleAudioVolumeVtbl>(vol)).set_mute)(vol, 1, ptr::null())
                            >= 0
                        {
                            self.muted.push(vol);
                            count_muted += 1;
                            continue;
                        }
                    }
                    release(vol);
                }
            }
            release(sessions);
        }
        count_muted
    }

    /// Unmutes all sessions previously muted by `mute_playing()` and releases COM pointers.
    pub fn restore(&mut self) {
        let items = std::mem::take(&mut self.muted);
        for vol in items {
            unsafe {
                let _ = ((*vtbl::<ISimpleAudioVolumeVtbl>(vol)).set_mute)(vol, 0, ptr::null());
                release(vol);
            }
        }
    }
}

impl Drop for MediaMuter {
    fn drop(&mut self) {
        self.restore();
        if self.co_init {
            unsafe {
                CoUninitialize();
            }
            self.co_init = false;
        }
    }
}

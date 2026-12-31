//! Linux microphone capture through the system ALSA library.
//!
//! The library is loaded at runtime with `dlopen` (`libasound.so.2`), so the
//! build has no ALSA header or pkg-config dependency and a headless build still
//! compiles. Capture asks ALSA's `plug` layer to resample to 16 kHz mono PCM16.

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Duration;

use super::{CaptureError, MicrophoneDevice, RecorderShared};

const SND_PCM_STREAM_CAPTURE: c_int = 1;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
const LATENCY_US: c_uint = 80_000;
const FRAMES_PER_READ: usize = 1600;

type HintApi = unsafe extern "C" fn(c_int, *const c_char, *mut *mut *mut c_void) -> c_int;
type FreeHintApi = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
type GetHintApi = unsafe extern "C" fn(*const c_void, *const c_char) -> *mut c_char;
type OpenApi = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type SetParamsApi =
    unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type ReadiApi = unsafe extern "C" fn(*mut c_void, *mut c_void, c_ulong) -> c_long;
type RecoverApi = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type CloseApi = unsafe extern "C" fn(*mut c_void) -> c_int;
type StrErrorApi = unsafe extern "C" fn(c_int) -> *const c_char;

struct Alsa {
    _handle: *mut c_void,
    device_name_hint: HintApi,
    free_device_name_hint: FreeHintApi,
    device_name_get_hint: GetHintApi,
    pcm_open: OpenApi,
    pcm_set_params: SetParamsApi,
    pcm_readi: ReadiApi,
    pcm_recover: RecoverApi,
    pcm_close: CloseApi,
    strerror: StrErrorApi,
}

impl Alsa {
    fn load() -> Result<Self, CaptureError> {
        let candidates = [c"libasound.so.2".as_ptr(), c"libasound.so".as_ptr()];
        let mut handle = std::ptr::null_mut();
        for name in candidates {
            // SAFETY: `name` is a valid NUL-terminated string and we only
            // inspect the returned handle.
            handle = unsafe { libc::dlopen(name, libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if !handle.is_null() {
                break;
            }
        }
        if handle.is_null() {
            return Err(CaptureError::Unsupported(
                "ALSA (libasound.so.2) is not installed, so ansa cannot open a microphone."
                    .to_owned(),
            ));
        }
        unsafe fn load<T: Copy>(handle: *mut c_void, name: &CStr) -> Result<T, CaptureError> {
            // SAFETY: the symbol name is NUL-terminated; the caller only
            // transmutes it to the matching ALSA C signature.
            let symbol = unsafe { libc::dlsym(handle, name.as_ptr()) };
            if symbol.is_null() {
                return Err(CaptureError::Unsupported(format!(
                    "This ALSA library is missing {}.",
                    name.to_string_lossy()
                )));
            }
            Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&symbol) })
        }
        let result = (|| -> Result<Self, CaptureError> {
            Ok(Self {
                _handle: handle,
                device_name_hint: unsafe { load(handle, c"snd_device_name_hint")? },
                free_device_name_hint: unsafe { load(handle, c"snd_device_name_free_hint")? },
                device_name_get_hint: unsafe { load(handle, c"snd_device_name_get_hint")? },
                pcm_open: unsafe { load(handle, c"snd_pcm_open")? },
                pcm_set_params: unsafe { load(handle, c"snd_pcm_set_params")? },
                pcm_readi: unsafe { load(handle, c"snd_pcm_readi")? },
                pcm_recover: unsafe { load(handle, c"snd_pcm_recover")? },
                pcm_close: unsafe { load(handle, c"snd_pcm_close")? },
                strerror: unsafe { load(handle, c"snd_strerror")? },
            })
        })();
        if result.is_err() {
            unsafe { libc::dlclose(handle) };
        }
        result
    }

    fn error_text(&self, code: c_int) -> String {
        let pointer = unsafe { (self.strerror)(code) };
        if pointer.is_null() {
            return format!("ALSA error {code}");
        }
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }

    fn map_error(&self, code: c_int, device: &str) -> CaptureError {
        let errno = -code;
        let message = self.error_text(code);
        if errno == libc::EACCES || errno == libc::EPERM {
            CaptureError::PermissionDenied(format!(
                "Microphone access was denied by the system ({message}). Check your desktop privacy settings."
            ))
        } else if errno == libc::EBUSY {
            CaptureError::Busy
        } else if errno == libc::ENODEV || errno == libc::ENXIO {
            CaptureError::DeviceNotFound(device.to_owned())
        } else {
            CaptureError::Failed(format!("Could not open microphone: {message}"))
        }
    }
}

impl Drop for Alsa {
    fn drop(&mut self) {
        // SAFETY: handle was returned by dlopen and is closed once.
        unsafe { libc::dlclose(self._handle) };
    }
}

fn hint_string(alsa: &Alsa, hint: *const c_void, key: &CStr) -> Option<String> {
    // SAFETY: `hint` is an entry from snd_device_name_hint and `key` is a
    // NUL-terminated ALSA hint key. The returned string is freed with free().
    let raw = unsafe { (alsa.device_name_get_hint)(hint, key.as_ptr()) };
    if raw.is_null() {
        return None;
    }
    let value = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    unsafe { libc::free(raw.cast()) };
    Some(value)
}

pub(super) fn list_devices() -> Result<Vec<MicrophoneDevice>, CaptureError> {
    let alsa = Alsa::load()?;
    let mut hints: *mut *mut c_void = std::ptr::null_mut();
    // SAFETY: card -1 means all cards and "pcm" selects PCM devices; hints is
    // an out pointer freed with snd_device_name_free_hint.
    let status = unsafe { (alsa.device_name_hint)(-1, c"pcm".as_ptr(), &mut hints) };
    if status < 0 || hints.is_null() {
        return Ok(Vec::new());
    }
    let mut devices = Vec::new();
    let mut index = 0usize;
    loop {
        // SAFETY: the hint array is NULL-terminated.
        let hint = unsafe { *hints.add(index) };
        if hint.is_null() || index >= 128 {
            break;
        }
        index += 1;
        let Some(name) = hint_string(&alsa, hint, c"NAME") else {
            continue;
        };
        let name = name.trim().to_owned();
        if name.is_empty()
            || name.starts_with("null")
            || name == "default"
            || name == "sysdefault"
            || name == "timer"
            || name == "seq"
        {
            continue;
        }
        if let Some(ioid) = hint_string(&alsa, hint, c"IOID")
            && ioid != "Input"
        {
            continue;
        }
        if devices
            .iter()
            .any(|device: &MicrophoneDevice| device.id == name)
        {
            continue;
        }
        let description = hint_string(&alsa, hint, c"DESC")
            .map(|value| value.replace(['\n', '\r'], " ").trim().to_owned())
            .filter(|value| !value.is_empty());
        let label = description
            .map(|desc| {
                if desc.eq_ignore_ascii_case(&name) {
                    desc
                } else {
                    format!("{desc} ({name})")
                }
            })
            .unwrap_or_else(|| name.clone());
        devices.push(MicrophoneDevice {
            id: name,
            name: label,
            is_default: false,
        });
        if devices.len() >= 32 {
            break;
        }
    }
    // SAFETY: frees the hint array returned above.
    unsafe { (alsa.free_device_name_hint)(hints) };
    Ok(devices)
}

fn is_usable_default(alsa: &Alsa, requested: &str) -> bool {
    let Ok(name) = CString::new(requested) else {
        return false;
    };
    let mut pcm = std::ptr::null_mut();
    // SAFETY: name is a valid C string; pcm is an out pointer.
    let status = unsafe { (alsa.pcm_open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_CAPTURE, 0) };
    if status >= 0 {
        // SAFETY: pcm was opened successfully.
        unsafe { (alsa.pcm_close)(pcm) };
        true
    } else {
        false
    }
}

pub(super) fn record(
    device: Option<&str>,
    shared: &Arc<RecorderShared>,
    ready: &SyncSender<Result<(), CaptureError>>,
) {
    let alsa = match Alsa::load() {
        Ok(alsa) => alsa,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let requested = device.unwrap_or("default");
    let mut name = if requested == "default" {
        "default".to_owned()
    } else {
        requested.to_owned()
    };
    let mut cname = CString::new(name.clone()).unwrap_or_else(|_| CString::new("default").unwrap());
    let mut pcm = std::ptr::null_mut();
    // SAFETY: valid C string and out pointer.
    let mut status =
        unsafe { (alsa.pcm_open)(&mut pcm, cname.as_ptr(), SND_PCM_STREAM_CAPTURE, 0) };
    if status < 0 && device.is_none() && is_usable_default(&alsa, "sysdefault") {
        name = "sysdefault".to_owned();
        cname = CString::new(name.clone()).unwrap_or_else(|_| CString::new("default").unwrap());
        pcm = std::ptr::null_mut();
        // SAFETY: same typed call with the fallback device name.
        status = unsafe { (alsa.pcm_open)(&mut pcm, cname.as_ptr(), SND_PCM_STREAM_CAPTURE, 0) };
    }
    if status < 0 {
        let error = if device.is_none() && (-status == libc::ENOENT || -status == libc::ENODEV) {
            CaptureError::NoDevices
        } else {
            alsa.map_error(status, &name)
        };
        let _ = ready.send(Err(error));
        return;
    }

    // SAFETY: pcm is open; snd_pcm_set_params configures capture format.
    let params = unsafe {
        (alsa.pcm_set_params)(
            pcm,
            SND_PCM_FORMAT_S16_LE,
            SND_PCM_ACCESS_RW_INTERLEAVED,
            1,
            16_000,
            1,
            LATENCY_US,
        )
    };
    if params < 0 {
        let error = alsa.map_error(params, &name);
        // SAFETY: pcm is open.
        unsafe { (alsa.pcm_close)(pcm) };
        let _ = ready.send(Err(error));
        return;
    }
    if ready.send(Ok(())).is_err() {
        // SAFETY: pcm is open.
        unsafe { (alsa.pcm_close)(pcm) };
        return;
    }

    let mut buffer = vec![0i16; FRAMES_PER_READ];
    while !shared.should_stop() {
        // SAFETY: pcm and buffer are valid for the given frame count.
        let frames = unsafe {
            (alsa.pcm_readi)(
                pcm,
                buffer.as_mut_ptr().cast::<c_void>(),
                FRAMES_PER_READ as c_ulong,
            )
        };
        if frames > 0 {
            shared.push_pcm16(&buffer[..frames as usize]);
        } else if frames == 0 {
            std::thread::sleep(Duration::from_millis(5));
        } else {
            let code = frames as c_int;
            if code == -libc::EAGAIN {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            // SAFETY: pcm is open and recover handles overrun/suspend errors.
            let recovered = unsafe { (alsa.pcm_recover)(pcm, code, 1) };
            if recovered < 0 {
                if !shared.cancelled() && !shared.should_stop() {
                    let message = alsa.error_text(code);
                    shared.fail(CaptureError::DeviceLost(message));
                }
                break;
            }
        }
    }
    // SAFETY: pcm is open and closed once on every path.
    unsafe { (alsa.pcm_close)(pcm) };
}

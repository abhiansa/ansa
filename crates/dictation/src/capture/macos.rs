//! macOS microphone capture through AVAudioEngine with CoreAudio device
//! selection. Buffers are mixed to mono and resampled to 16 kHz PCM16 in Rust.

use std::ffi::{c_char, c_void};
use std::sync::Arc;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool as ObjcBool};
use objc2::{class, msg_send};
use objc2_foundation::NSString;

use super::{CaptureError, MicrophoneDevice, RecorderShared};

const FOURCC_GLOBAL: u32 = 0x676C_6F62; // 'glob'
const FOURCC_MAIN: u32 = 0;
const K_AUDIO_OBJECT_SYSTEM: u32 = 1;
const K_AUDIO_HARDWARE_PROPERTY_DEVICES: u32 = 0x6465_7623; // 'dev#'
const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT: u32 = 0x6449_6E20; // 'dIn '
const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: u32 = 0x7569_6420; // 'uid '
const K_AUDIO_DEVICE_PROPERTY_DEVICE_ALIVE: u32 = 0x6C69_766E; // 'livn'
const K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE: u32 = 2000;

#[repr(C)]
#[derive(Clone, Copy)]
struct AudioObjectPropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object_id: u32,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        out_size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        object_id: u32,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        io_size: *mut u32,
        out: *mut c_void,
    ) -> i32;
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioUnitSetProperty(
        unit: *mut c_void,
        property: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringGetLength(string: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(value: *const c_void);
}

const UTF8: u32 = 0x0800_0100;

fn nsstring_to_string(value: *mut AnyObject) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let string: &NSString = unsafe { &*value.cast::<NSString>() };
    Some(string.to_string())
}

fn cfstring_to_string(value: *const c_void) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let length = unsafe { CFStringGetLength(value) };
    let max = unsafe { CFStringGetMaximumSizeForEncoding(length, UTF8) };
    if max < 0 {
        return None;
    }
    let mut buffer = vec![0u8; (max as usize).saturating_add(4)];
    let ok = unsafe {
        CFStringGetCString(
            value,
            buffer.as_mut_ptr().cast::<c_char>(),
            buffer.len() as isize,
            UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

fn property_address(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        selector,
        scope: FOURCC_GLOBAL,
        element: FOURCC_MAIN,
    }
}

fn device_ids() -> Vec<u32> {
    let address = property_address(K_AUDIO_HARDWARE_PROPERTY_DEVICES);
    let mut size = 0u32;
    // SAFETY: querying the size of the device id array for the system object.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            K_AUDIO_OBJECT_SYSTEM,
            &address,
            0,
            std::ptr::null(),
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let count = (size as usize / std::mem::size_of::<u32>()).min(128);
    let mut ids = vec![0u32; count];
    let mut io_size = (ids.len() * std::mem::size_of::<u32>()) as u32;
    // SAFETY: ids has room for io_size bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM,
            &address,
            0,
            std::ptr::null(),
            &mut io_size,
            ids.as_mut_ptr().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids.truncate(io_size as usize / std::mem::size_of::<u32>());
    ids
}

fn device_uid(device: u32) -> Option<String> {
    let address = property_address(K_AUDIO_DEVICE_PROPERTY_DEVICE_UID);
    let mut value: *const c_void = std::ptr::null();
    let mut size = std::mem::size_of::<*const c_void>() as u32;
    // SAFETY: CoreAudio returns a +1 CFStringRef in `value`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&mut value as *mut *const c_void).cast::<c_void>(),
        )
    };
    if status != 0 || value.is_null() {
        return None;
    }
    let text = cfstring_to_string(value);
    // SAFETY: the property returns a retained CFString.
    unsafe { CFRelease(value) };
    text
}

fn default_input_device() -> Option<u32> {
    let address = property_address(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT);
    let mut device = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: reads the default input AudioDeviceID.
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&mut device as *mut u32).cast::<c_void>(),
        )
    };
    (status == 0 && device != 0).then_some(device)
}

fn device_id_for_uid(uid: &str) -> Option<u32> {
    device_ids()
        .into_iter()
        .find(|id| device_uid(*id).as_deref() == Some(uid))
}

fn device_is_alive(device: u32) -> bool {
    let address = property_address(K_AUDIO_DEVICE_PROPERTY_DEVICE_ALIVE);
    let mut alive = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: reads the device alive flag.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&mut alive as *mut u32).cast::<c_void>(),
        )
    };
    status == 0 && alive != 0
}

struct MacDevice {
    id: String,
    name: String,
}

fn enumerate_devices() -> Vec<MacDevice> {
    autoreleasepool(|_| {
        let media_type = NSString::from_str("soun");
        let array: *mut AnyObject = unsafe {
            msg_send![
                class!(AVCaptureDevice),
                devicesWithMediaType: &*media_type
            ]
        };
        if array.is_null() {
            return Vec::new();
        }
        let count: usize = unsafe { msg_send![array, count] };
        let mut devices = Vec::new();
        for index in 0..count.min(64) {
            let object: *mut AnyObject = unsafe { msg_send![array, objectAtIndex: index] };
            if object.is_null() {
                continue;
            }
            let id_object: *mut AnyObject = unsafe { msg_send![object, uniqueID] };
            let Some(id) = nsstring_to_string(id_object) else {
                continue;
            };
            let name_object: *mut AnyObject = unsafe { msg_send![object, localizedName] };
            let name = nsstring_to_string(name_object).unwrap_or_else(|| "Microphone".to_owned());
            devices.push(MacDevice { id, name });
        }
        devices
    })
}

pub(super) fn list_devices() -> Result<Vec<MicrophoneDevice>, CaptureError> {
    let default_uid = default_input_device()
        .and_then(device_uid)
        .unwrap_or_default();
    Ok(enumerate_devices()
        .into_iter()
        .map(|device| MicrophoneDevice {
            is_default: !default_uid.is_empty() && default_uid == device.id,
            id: device.id,
            name: device.name,
        })
        .collect())
}

fn denied_error() -> CaptureError {
    CaptureError::PermissionDenied(
        "Microphone access was denied. Allow ansa to use the microphone in System Settings > Privacy & Security > Microphone."
            .to_owned(),
    )
}

fn ensure_microphone_access(shared: &RecorderShared) -> Result<(), CaptureError> {
    autoreleasepool(|_| {
        let media_type = NSString::from_str("soun");
        let status: isize = unsafe {
            msg_send![
                class!(AVCaptureDevice),
                authorizationStatusForMediaType: &*media_type
            ]
        };
        match status {
            // AVAuthorizationStatusAuthorized
            3 => Ok(()),
            // Restricted or denied.
            1 | 2 => Err(denied_error()),
            // Not determined: ask once and wait.
            0 => {
                let (tx, rx) = mpsc::channel();
                let block = RcBlock::new(move |granted: ObjcBool| {
                    let _ = tx.send(granted.as_bool());
                });
                let _: () = unsafe {
                    msg_send![
                        class!(AVCaptureDevice),
                        requestAccessForMediaType: &*media_type,
                        completionHandler: &*block
                    ]
                };
                loop {
                    if shared.should_stop() || shared.cancelled() {
                        return Err(CaptureError::Failed(
                            "The microphone permission request was cancelled.".to_owned(),
                        ));
                    }
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(true) => return Ok(()),
                        Ok(false) => return Err(denied_error()),
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            return Err(CaptureError::Failed(
                                "The microphone permission request did not finish.".to_owned(),
                            ));
                        }
                    }
                }
            }
            _ => Err(CaptureError::Unsupported(
                "Microphone capture is unavailable on this Mac.".to_owned(),
            )),
        }
    })
}

pub(super) fn record(
    device: Option<&str>,
    shared: &Arc<RecorderShared>,
    ready: &SyncSender<Result<(), CaptureError>>,
) {
    if let Err(error) = ensure_microphone_access(shared) {
        let _ = ready.send(Err(error));
        return;
    }
    let device_ids = device_ids();
    let target_device = match device {
        None | Some("system-default") => default_input_device(),
        Some(uid) => match device_id_for_uid(uid) {
            Some(id) => Some(id),
            None => {
                let _ = ready.send(Err(CaptureError::DeviceNotFound(uid.to_owned())));
                return;
            }
        },
    };
    if device_ids.is_empty() {
        let _ = ready.send(Err(CaptureError::NoDevices));
        return;
    }

    let started = autoreleasepool(|_| -> Result<(), CaptureError> {
        let engine: *mut AnyObject = unsafe { msg_send![class!(AVAudioEngine), new] };
        let Some(engine) = (unsafe { Retained::from_raw(engine) }) else {
            return Err(CaptureError::Failed(
                "Could not create the macOS audio engine.".to_owned(),
            ));
        };
        let input: *mut AnyObject = unsafe { msg_send![&*engine, inputNode] };
        if input.is_null() {
            return Err(CaptureError::NoDevices);
        }
        if let Some(device_id) = target_device {
            let unit: *mut c_void = unsafe { msg_send![input, audioUnit] };
            if !unit.is_null() {
                // SAFETY: binds the input node's AudioUnit to the selected
                // CoreAudio input device before the engine starts.
                let status = unsafe {
                    AudioUnitSetProperty(
                        unit,
                        K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                        FOURCC_GLOBAL,
                        FOURCC_MAIN,
                        (&device_id as *const u32).cast::<c_void>(),
                        std::mem::size_of::<u32>() as u32,
                    )
                };
                if status != 0 {
                    return Err(CaptureError::DeviceNotFound(
                        device.unwrap_or("default").to_owned(),
                    ));
                }
            }
        }
        let format: *mut AnyObject = unsafe { msg_send![input, outputFormatForBus: 0u32] };
        if format.is_null() {
            return Err(CaptureError::Failed(
                "The selected microphone reported no audio format.".to_owned(),
            ));
        }
        let shared_for_tap = Arc::clone(shared);
        let block = RcBlock::new(move |buffer: *mut AnyObject, _when: *mut AnyObject| {
            if buffer.is_null() {
                return;
            }
            let frames: u32 = unsafe { msg_send![buffer, frameLength] };
            if frames == 0 {
                return;
            }
            let data: *const *const f32 = unsafe { msg_send![buffer, floatChannelData] };
            if data.is_null() {
                return;
            }
            let channel = unsafe { *data };
            if channel.is_null() {
                return;
            }
            let buffer_format: *mut AnyObject = unsafe { msg_send![buffer, format] };
            let rate: f64 = if buffer_format.is_null() {
                48_000.0
            } else {
                unsafe { msg_send![buffer_format, sampleRate] }
            };
            if !(rate.is_finite() && rate > 0.0) {
                return;
            }
            let slice = unsafe { std::slice::from_raw_parts(channel, frames as usize) };
            shared_for_tap.push_interleaved(slice, 1, rate as u32);
        });
        let _: () = unsafe {
            msg_send![
                input,
                installTapOnBus: 0u32,
                bufferSize: 4096u32,
                format: format,
                block: &*block
            ]
        };
        let _: bool = unsafe { msg_send![&*engine, prepare] };
        let ok: bool = unsafe {
            msg_send![
                &*engine,
                startAndReturnError: std::ptr::null_mut::<*mut AnyObject>()
            ]
        };
        if !ok {
            let _: () = unsafe { msg_send![input, removeTapOnBus: 0u32] };
            return Err(CaptureError::PermissionDenied(
                "Could not start microphone capture. Check Microphone permission in System Settings > Privacy & Security."
                    .to_owned(),
            ));
        }
        if ready.send(Ok(())).is_err() {
            let _: () = unsafe { msg_send![input, removeTapOnBus: 0u32] };
            let _: () = unsafe { msg_send![&*engine, stop] };
            return Ok(());
        }
        let mut failure: Option<CaptureError> = None;
        while !shared.should_stop() {
            std::thread::sleep(Duration::from_millis(25));
            let running: bool = unsafe { msg_send![&*engine, isRunning] };
            if !running {
                failure = Some(CaptureError::DeviceLost(
                    "the audio engine stopped".to_owned(),
                ));
                break;
            }
            if let Some(id) = target_device
                && !device_is_alive(id)
            {
                failure = Some(CaptureError::DeviceLost(
                    "the microphone was removed".to_owned(),
                ));
                break;
            }
        }
        let _: () = unsafe { msg_send![input, removeTapOnBus: 0u32] };
        let _: () = unsafe { msg_send![&*engine, stop] };
        drop(engine);
        if let Some(error) = failure
            && !shared.cancelled()
        {
            shared.fail(error);
        }
        Ok(())
    });
    if let Err(error) = started {
        let _ = ready.send(Err(error));
    }
}

//! Windows microphone capture through WASAPI shared-mode capture.
//!
//! The worker owns a multithreaded COM apartment, enumerates active capture
//! endpoints, opens the chosen endpoint and polls its capture client. Samples
//! are downmixed and resampled in memory to 16 kHz mono PCM16.

use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Duration;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceCollection, IMMDeviceEnumerator, MMDeviceEnumerator,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToStringAlloc,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{GUID, PWSTR};

use super::{CaptureError, MicrophoneDevice, RecorderShared};

const SUBTYPE_PCM: GUID = GUID::from_u128(0x0000_0001_0000_0010_8000_00aa_0038_9b71);
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x8889_0004u32 as i32;
const AUDCLNT_E_DEVICE_IN_USE: i32 = 0x8889_000Au32 as i32;
const AUDCLNT_E_UNSUPPORTED_FORMAT: i32 = 0x8889_0008u32 as i32;
const AUDCLNT_E_SERVICE_NOT_RUNNING: i32 = 0x8889_0010u32 as i32;
const E_ACCESSDENIED: i32 = 0x8007_0005u32 as i32;

struct Com {
    uninit: bool,
}

impl Com {
    fn start() -> Result<Self, CaptureError> {
        // SAFETY: balances CoUninitialize in Drop when CoInitializeEx returned
        // S_OK or S_FALSE. RPC_E_CHANGED_MODE means COM is already usable.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self { uninit: false });
        }
        if result.is_err() {
            return Err(CaptureError::Failed(
                "Windows audio (COM) could not be initialized.".to_owned(),
            ));
        }
        Ok(Self { uninit: true })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

fn pwstr_owned(value: PWSTR) -> String {
    if value.is_null() {
        return String::new();
    }
    // SAFETY: the COM API returned a NUL-terminated UTF-16 allocation.
    let text = unsafe { value.to_string() }.unwrap_or_default();
    // SAFETY: the allocation came from the COM task allocator.
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    text
}

fn prop_string(value: &PROPVARIANT) -> String {
    // SAFETY: value is a valid PROPVARIANT returned by IPropertyStore. The
    // returned PWSTR is COM task memory.
    match unsafe { PropVariantToStringAlloc(value) } {
        Ok(text) => pwstr_owned(text),
        Err(_) => String::new(),
    }
}

fn map_com_error(code: i32, action: &str) -> CaptureError {
    let message = windows::core::Error::from_hresult(windows::core::HRESULT(code)).to_string();
    if code == E_ACCESSDENIED {
        CaptureError::PermissionDenied(
            "Microphone access was denied. Allow desktop apps to use the microphone in Windows Settings > Privacy & security > Microphone."
                .to_owned(),
        )
    } else if code == AUDCLNT_E_DEVICE_IN_USE {
        CaptureError::Busy
    } else if code == AUDCLNT_E_DEVICE_INVALIDATED || code == AUDCLNT_E_SERVICE_NOT_RUNNING {
        CaptureError::DeviceLost(message)
    } else if code == AUDCLNT_E_UNSUPPORTED_FORMAT {
        CaptureError::Failed(format!(
            "The selected microphone uses an audio format ansa cannot capture ({message})."
        ))
    } else {
        CaptureError::Failed(format!("{action}: {message}"))
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator, CaptureError> {
    // SAFETY: COM is initialized on this worker thread.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|error| map_com_error(error.code().0, "Could not access Windows audio devices"))
}

fn collection(enumerator: &IMMDeviceEnumerator) -> Result<IMMDeviceCollection, CaptureError> {
    // SAFETY: enumerator is a live COM interface.
    unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }
        .map_err(|error| map_com_error(error.code().0, "Could not list microphones"))
}

fn device_identity(device: &IMMDevice) -> (String, String) {
    // SAFETY: device is a live COM interface; failure yields empty metadata.
    let id = match unsafe { device.GetId() } {
        Ok(value) => pwstr_owned(value),
        Err(_) => String::new(),
    };
    let name = (|| -> Option<String> {
        // SAFETY: reading the friendly-name property from the endpoint store.
        let store = unsafe { device.OpenPropertyStore(STGM_READ) }.ok()?;
        // SAFETY: PKEY_Device_FriendlyName is a valid property key.
        let mut value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok()?;
        let text = prop_string(&value);
        // SAFETY: clears the PROPVARIANT allocation.
        let _ = unsafe { PropVariantClear(&mut value) };
        (!text.trim().is_empty()).then(|| text.trim().to_owned())
    })()
    .unwrap_or_else(|| "Microphone".to_owned());
    (id, name)
}

pub(super) fn list_devices() -> Result<Vec<MicrophoneDevice>, CaptureError> {
    let _com = Com::start()?;
    let enumerator = enumerator()?;
    let collection = collection(&enumerator)?;
    // SAFETY: enumerator and collection are live.
    let count = unsafe { collection.GetCount() }
        .map_err(|error| map_com_error(error.code().0, "Could not count microphones"))?;
    let mut devices = Vec::new();
    for index in 0..count.min(64) {
        // SAFETY: index is within GetCount.
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        let (id, name) = device_identity(&device);
        if id.is_empty() {
            continue;
        }
        // SAFETY: the default endpoint query is read-only.
        let default_id = unsafe {
            enumerator.GetDefaultAudioEndpoint(eCapture, windows::Win32::Media::Audio::eConsole)
        }
        .ok()
        .map(|default| device_identity(&default).0)
        .unwrap_or_default();
        devices.push(MicrophoneDevice {
            is_default: !default_id.is_empty() && default_id == id,
            id,
            name,
        });
    }
    Ok(devices)
}

fn choose_device(
    enumerator: &IMMDeviceEnumerator,
    requested: Option<&str>,
) -> Result<IMMDevice, CaptureError> {
    match requested {
        None | Some("system-default") => {
            // SAFETY: default endpoint lookup on a live enumerator.
            unsafe {
                enumerator.GetDefaultAudioEndpoint(eCapture, windows::Win32::Media::Audio::eConsole)
            }
            .map_err(|error| {
                let code = error.code().0;
                if code == E_ACCESSDENIED {
                    map_com_error(code, "opening the microphone")
                } else {
                    CaptureError::NoDevices
                }
            })
        }
        Some(id) => {
            let collection = collection(enumerator)?;
            // SAFETY: collection is live.
            let count = unsafe { collection.GetCount() }.map_err(|error| {
                map_com_error(error.code().0, "Could not enumerate microphones")
            })?;
            for index in 0..count.min(64) {
                // SAFETY: index is within GetCount.
                let Ok(device) = (unsafe { collection.Item(index) }) else {
                    continue;
                };
                if device_identity(&device).0 == id {
                    return Ok(device);
                }
            }
            Err(CaptureError::DeviceNotFound(id.to_owned()))
        }
    }
}

#[derive(Clone, Copy)]
struct FormatInfo {
    channels: usize,
    rate: u32,
    block_align: usize,
    encoding: SampleEncoding,
}

#[derive(Clone, Copy)]
enum SampleEncoding {
    F32,
    I32,
    I16,
    I24,
    I8,
}

fn format_info(format: *const WAVEFORMATEX) -> Result<FormatInfo, CaptureError> {
    if format.is_null() {
        return Err(CaptureError::Failed(
            "Windows audio returned no capture format.".to_owned(),
        ));
    }
    // SAFETY: the pointer is a live WAVEFORMATEX from GetMixFormat; the packed
    // struct is read unaligned.
    let base = unsafe { std::ptr::read_unaligned(format) };
    let mut tag = base.wFormatTag;
    let mut bits = base.wBitsPerSample;
    let channels = base.nChannels as usize;
    let rate = base.nSamplesPerSec;
    let block_align = base.nBlockAlign as usize;
    if tag == 0xFFFE {
        // SAFETY: extensible format is at least sizeof(WAVEFORMATEXTENSIBLE).
        let ext = unsafe { std::ptr::read_unaligned(format.cast::<WAVEFORMATEXTENSIBLE>()) };
        // The struct is packed (1-byte alignment), so read fields through raw
        // pointers instead of creating misaligned references.
        let sub_format = unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(ext.SubFormat)) };
        let valid_bits =
            unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(ext.Samples).cast::<u16>()) };
        tag = if sub_format == SUBTYPE_IEEE_FLOAT {
            3
        } else if sub_format == SUBTYPE_PCM {
            1
        } else {
            0
        };
        if bits == 0 {
            bits = valid_bits;
        }
    }
    let encoding = match (tag, bits) {
        (3, 32) => SampleEncoding::F32,
        (1, 32) => SampleEncoding::I32,
        (1, 16) => SampleEncoding::I16,
        (1, 24) => SampleEncoding::I24,
        (1, 8) => SampleEncoding::I8,
        _ => {
            return Err(CaptureError::Failed(format!(
                "The selected microphone uses an unsupported sample format (tag {tag}, {bits}-bit)."
            )));
        }
    };
    if channels == 0 || rate == 0 || block_align == 0 {
        return Err(CaptureError::Failed(
            "Windows audio returned an invalid capture format.".to_owned(),
        ));
    }
    Ok(FormatInfo {
        channels,
        rate,
        block_align,
        encoding,
    })
}

fn decode_frames(data: *const u8, frames: usize, info: FormatInfo, out: &mut Vec<f32>) {
    if data.is_null() || frames == 0 {
        return;
    }
    // SAFETY: WASAPI guarantees frames * block_align bytes are valid for this
    // GetBuffer call.
    let bytes = unsafe { std::slice::from_raw_parts(data, frames * info.block_align) };
    let channels = info.channels;
    out.reserve(frames * channels);
    let sample_bytes = info.block_align / channels;
    for frame in bytes.chunks_exact(info.block_align) {
        for channel in 0..channels {
            let start = channel * sample_bytes;
            let slice = &frame[start..start + sample_bytes];
            let value = match info.encoding {
                SampleEncoding::F32 => {
                    if slice.len() >= 4 {
                        f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
                    } else {
                        0.0
                    }
                }
                SampleEncoding::I32 => {
                    if slice.len() >= 4 {
                        i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f32
                            / 2_147_483_648.0
                    } else {
                        0.0
                    }
                }
                SampleEncoding::I16 => {
                    if slice.len() >= 2 {
                        i16::from_le_bytes([slice[0], slice[1]]) as f32 / 32_768.0
                    } else {
                        0.0
                    }
                }
                SampleEncoding::I24 => {
                    if slice.len() >= 3 {
                        let raw = i32::from_le_bytes([0, slice[0], slice[1], slice[2]]) >> 8;
                        raw as f32 / 8_388_608.0
                    } else {
                        0.0
                    }
                }
                SampleEncoding::I8 => (slice[0] as i8) as f32 / 128.0,
            };
            out.push(value);
        }
    }
}

pub(super) fn record(
    device: Option<&str>,
    shared: &Arc<RecorderShared>,
    ready: &SyncSender<Result<(), CaptureError>>,
) {
    let result = (|| -> Result<(), CaptureError> {
        let _com = Com::start()?;
        let enumerator = enumerator()?;
        let endpoint = choose_device(&enumerator, device)?;
        // SAFETY: endpoint is a live capture device.
        let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None) }
            .map_err(|error| map_com_error(error.code().0, "Could not open the microphone"))?;
        // SAFETY: returns a COM-task-allocated mix format.
        let format = unsafe { client.GetMixFormat() }.map_err(|error| {
            map_com_error(error.code().0, "Could not read the microphone format")
        })?;
        let info = match format_info(format) {
            Ok(info) => info,
            Err(error) => {
                // SAFETY: format came from GetMixFormat.
                unsafe { CoTaskMemFree(Some(format.cast())) };
                return Err(error);
            }
        };
        // SAFETY: initializes a shared-mode capture stream with the device mix
        // format and a 100 ms buffer.
        let init =
            unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, format, None) };
        // SAFETY: format is no longer needed after Initialize.
        unsafe { CoTaskMemFree(Some(format.cast())) };
        init.map_err(|error| map_com_error(error.code().0, "Could not start microphone capture"))?;
        // SAFETY: audio client is initialized.
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|error| map_com_error(error.code().0, "Could not read microphone audio"))?;
        // SAFETY: starts the initialized capture stream.
        unsafe { client.Start() }
            .map_err(|error| map_com_error(error.code().0, "Could not start microphone capture"))?;
        if ready.send(Ok(())).is_err() {
            // SAFETY: stop the stream on abandoned startup.
            unsafe {
                let _ = client.Stop();
            }
            return Ok(());
        }

        let mut mono = Vec::new();
        while !shared.should_stop() {
            // SAFETY: capture is a live capture client.
            let mut packet = match unsafe { capture.GetNextPacketSize() } {
                Ok(size) => size,
                Err(error) => {
                    if !shared.cancelled() {
                        shared.fail(map_com_error(error.code().0, "Microphone capture failed"));
                    }
                    break;
                }
            };
            if packet == 0 {
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            let mut failed: Option<CaptureError> = None;
            while packet > 0 {
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                // SAFETY: GetBuffer writes the packet pointer and metadata.
                let got =
                    unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) };
                if let Err(error) = got {
                    failed = Some(map_com_error(error.code().0, "Microphone capture failed"));
                    break;
                }
                if frames > 0 {
                    mono.clear();
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                        mono.resize(frames as usize * info.channels, 0.0);
                    } else {
                        decode_frames(data, frames as usize, info, &mut mono);
                    }
                    shared.push_interleaved(&mono, info.channels, info.rate);
                }
                // SAFETY: releases the packet returned by GetBuffer.
                if let Err(error) = unsafe { capture.ReleaseBuffer(frames) } {
                    failed = Some(map_com_error(error.code().0, "Microphone capture failed"));
                    break;
                }
                if shared.should_stop() {
                    break;
                }
                // SAFETY: query the next packet size on the live client.
                packet = match unsafe { capture.GetNextPacketSize() } {
                    Ok(size) => size,
                    Err(error) => {
                        failed = Some(map_com_error(error.code().0, "Microphone capture failed"));
                        break;
                    }
                };
            }
            if let Some(error) = failed {
                if !shared.cancelled() {
                    shared.fail(error);
                }
                break;
            }
        }
        // SAFETY: stops the started stream before interfaces are released.
        unsafe {
            let _ = client.Stop();
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = ready.send(Err(error));
    }
}

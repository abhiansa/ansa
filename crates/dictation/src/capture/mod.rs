//! In-memory microphone capture with native backends on Windows, macOS and Linux.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

#[cfg(any(windows, target_os = "macos"))]
use crate::wav::Downsampler;
use crate::wav::{MAX_SAMPLES, SAMPLE_RATE};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// A microphone input the user can choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicrophoneDevice {
    /// Stable backend identifier used by saved settings.
    pub id: String,
    /// Friendly name shown in Settings.
    pub name: String,
    /// Whether this is the operating system's default input.
    pub is_default: bool,
}

/// Why capture could not start or continue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureError {
    Unsupported(String),
    NoDevices,
    DeviceNotFound(String),
    PermissionDenied(String),
    Busy,
    DeviceLost(String),
    Failed(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(reason) => f.write_str(reason),
            Self::NoDevices => {
                f.write_str("No microphone was found. Connect a microphone and try again.")
            }
            Self::DeviceNotFound(name) => {
                write!(f, "The selected microphone ({name}) isn't connected.")
            }
            Self::PermissionDenied(reason) => f.write_str(reason),
            Self::Busy => f.write_str("The microphone is busy in another application."),
            Self::DeviceLost(reason) => {
                write!(
                    f,
                    "The microphone was disconnected while recording ({reason})."
                )
            }
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Live recording state for the indicator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureState {
    Recording,
    Failed(String),
}

/// Snapshot polled by the recording indicator.
#[derive(Clone, Debug)]
pub struct CaptureStats {
    pub elapsed_ms: u64,
    pub level: f32,
    pub state: CaptureState,
    pub limit_reached: bool,
}

/// A finished, in-memory 16 kHz mono clip.
#[derive(Clone, Debug)]
pub struct Recording {
    pub samples: Vec<i16>,
    pub duration_ms: u64,
}

impl Recording {
    pub fn zeroize(&mut self) {
        self.samples.fill(0);
        self.samples.clear();
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.samples.fill(0);
    }
}

pub(super) struct RecorderShared {
    cancel: AtomicBool,
    stop: AtomicBool,
    limit_reached: AtomicBool,
    started: Instant,
    samples: Mutex<Vec<i16>>,
    #[cfg(any(windows, target_os = "macos"))]
    resampler: Mutex<Option<Downsampler>>,
    level_bits: AtomicU32,
    failure: Mutex<Option<String>>,
}

impl RecorderShared {
    fn new() -> Self {
        Self {
            cancel: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            limit_reached: AtomicBool::new(false),
            started: Instant::now(),
            samples: Mutex::new(Vec::with_capacity(SAMPLE_RATE as usize * 4)),
            #[cfg(any(windows, target_os = "macos"))]
            resampler: Mutex::new(None),
            level_bits: AtomicU32::new(0),
            failure: Mutex::new(None),
        }
    }

    pub(super) fn should_stop(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub(super) fn fail(&self, error: CaptureError) {
        if let Ok(mut failure) = self.failure.lock()
            && failure.is_none()
        {
            *failure = Some(error.to_string());
        }
        self.stop.store(true, Ordering::Relaxed);
    }

    fn record_level(&self, chunk: &[i16]) {
        let mut peak = 0i32;
        for &sample in chunk {
            peak = peak.max(i32::from(sample).abs());
        }
        let level = (peak.min(32767) as f32 / 32767.0).clamp(0.0, 1.0);
        self.level_bits.store(level.to_bits(), Ordering::Relaxed);
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn push_interleaved(&self, frames: &[f32], channels: usize, sample_rate: u32) {
        if frames.is_empty() {
            return;
        }
        let mut converted = Vec::new();
        {
            let Ok(mut guard) = self.resampler.lock() else {
                return;
            };
            let resampler = guard.get_or_insert_with(|| Downsampler::new(sample_rate));
            if resampler.source_rate() != sample_rate {
                *resampler = Downsampler::new(sample_rate);
            }
            resampler.push_interleaved(frames, channels, &mut converted);
        }
        self.push_pcm16(&converted);
    }

    pub(super) fn push_pcm16(&self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        self.record_level(samples);
        let Ok(mut buffer) = self.samples.lock() else {
            return;
        };
        let room = MAX_SAMPLES.saturating_sub(buffer.len());
        if room == 0 {
            self.limit_reached.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
            return;
        }
        let take = room.min(samples.len());
        buffer.extend_from_slice(&samples[..take]);
        if take < samples.len() {
            self.limit_reached.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    fn stats(&self) -> CaptureStats {
        let failure = self.failure.lock().ok().and_then(|guard| guard.clone());
        let state = match failure {
            Some(message) => CaptureState::Failed(message),
            None => CaptureState::Recording,
        };
        CaptureStats {
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            level: f32::from_bits(self.level_bits.load(Ordering::Relaxed)),
            state,
            limit_reached: self.limit_reached.load(Ordering::Relaxed),
        }
    }

    fn finish(&self) -> Result<Recording, CaptureError> {
        if let Ok(mut failure) = self.failure.lock()
            && let Some(message) = failure.take()
        {
            return Err(CaptureError::DeviceLost(message));
        }
        let samples = self
            .samples
            .lock()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default();
        let duration_ms = (samples.len() as u64 * 1000) / u64::from(SAMPLE_RATE);
        Ok(Recording {
            samples,
            duration_ms,
        })
    }
}

/// An active recording session. Dropping it discards the audio.
pub struct Recorder {
    shared: Arc<RecorderShared>,
    thread: Option<JoinHandle<()>>,
    finished: bool,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder")
            .field("finished", &self.finished)
            .finish()
    }
}

/// Lists capture devices for the current platform. The caller adds the
/// synthetic "System default" entry.
pub fn list_devices() -> Result<Vec<MicrophoneDevice>, CaptureError> {
    #[cfg(windows)]
    {
        windows::list_devices()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list_devices()
    }
    #[cfg(target_os = "linux")]
    {
        linux::list_devices()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        Err(CaptureError::Unsupported(
            "Dictation microphone capture is not implemented for this platform.".to_owned(),
        ))
    }
}

impl Recorder {
    /// Opens the selected microphone (or the system default when `device` is
    /// `None` or `"system-default"`) and starts capturing into memory.
    pub fn start(device: Option<&str>) -> Result<Self, CaptureError> {
        let selected = device
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != "system-default")
            .map(str::to_owned);
        let shared = Arc::new(RecorderShared::new());
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("ansa-dictation-capture".into())
            .spawn(move || {
                backend_record(selected.as_deref(), &worker_shared, &ready_tx);
            })
            .map_err(|error| {
                CaptureError::Failed(format!("Could not start microphone capture: {error}"))
            })?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(8)) {
            Ok(Ok(())) => Ok(Self {
                shared,
                thread: Some(thread),
                finished: false,
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                // Ask the worker to stop, but do not block the UI on a pending
                // OS permission dialog. The worker owns its Arc and exits as
                // soon as the system answers.
                shared.stop.store(true, Ordering::Relaxed);
                drop(thread);
                Err(CaptureError::Failed(
                    "The microphone did not start in time.".to_owned(),
                ))
            }
        }
    }

    /// Live timing and input level for the recording indicator.
    pub fn stats(&self) -> CaptureStats {
        self.shared.stats()
    }

    /// Stops recording and returns the in-memory clip.
    pub fn stop(mut self) -> Result<Recording, CaptureError> {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.finished = true;
        self.shared.finish()
    }

    /// Discards the clip without returning its audio.
    pub fn cancel(mut self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.finished = true;
        if let Ok(mut samples) = self.shared.samples.lock() {
            samples.fill(0);
            samples.clear();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.shared.cancel.store(true, Ordering::Relaxed);
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Ok(mut samples) = self.shared.samples.lock() {
            samples.fill(0);
            samples.clear();
        }
    }
}

fn backend_record(
    device: Option<&str>,
    shared: &Arc<RecorderShared>,
    ready: &SyncSender<Result<(), CaptureError>>,
) {
    #[cfg(windows)]
    {
        // The backend owns the ready signal so it can report after the stream starts.
        windows::record(device, shared, ready);
    }
    #[cfg(target_os = "macos")]
    {
        macos::record(device, shared, ready);
    }
    #[cfg(target_os = "linux")]
    {
        linux::record(device, shared, ready);
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = device;
        let _ = shared;
        let _ = ready.send(Err(CaptureError::Unsupported(
            "Dictation microphone capture is not implemented for this platform.".to_owned(),
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_selected_microphone_is_reported() {
        let result = Recorder::start(Some("ansa-test-device-that-does-not-exist"));
        match result {
            Err(CaptureError::DeviceNotFound(_)) | Err(CaptureError::NoDevices) => {}
            other => panic!("expected missing device error, got {other:?}"),
        }
    }

    #[test]
    #[ignore = "requires a physical or virtual microphone"]
    fn native_capture_lists_devices_and_records_in_memory() {
        let devices = list_devices().expect("device list");
        assert!(!devices.is_empty(), "expected at least one input device");
        let recorder = Recorder::start(None).expect("open default microphone");
        std::thread::sleep(std::time::Duration::from_millis(600));
        let stats = recorder.stats();
        assert!(stats.elapsed_ms >= 500, "{stats:?}");
        let recording = recorder.stop().expect("stop recording");
        assert!(recording.duration_ms >= 400, "{recording:?}");
        assert!(!recording.samples.is_empty());
    }
}

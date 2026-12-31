//! Offline dictation for Ansa.
//!
//! Ansa owns microphone capture (WASAPI, AVAudioEngine/CoreAudio, ALSA), keeps
//! 16 kHz mono PCM16 audio in memory, and runs local inference on a background
//! worker. Transcripts are
//! delivered to the clipboard or the previous application; optional history is
//! sealed in the local vault. No audio leaves the process or touches disk.

pub mod capture;
pub mod engine;
pub mod history;
pub mod model;
mod tiny_asr;
pub mod wav;

pub use capture::{
    CaptureError, CaptureState, CaptureStats, MicrophoneDevice, Recorder, Recording, list_devices,
};
pub use engine::{TranscribeError, Transcript, transcribe};
pub use history::{
    DictationEntry, HistoryError, HistoryStore, next_entry_id, now_ms, prune_entries,
};
pub use model::{
    DEFAULT_MODEL_ID, DownloadProgress, MODELS, ModelEngine, ModelError, ModelInfo, ModelVendor,
    NO_MODEL, TINYASR_LANGUAGES, find_model, format_size, hex_digest, model_file_present,
    model_installed, model_partial_path, model_path, model_url, models_dir, remove_model,
};

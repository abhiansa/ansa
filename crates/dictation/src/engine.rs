//! Local batch speech recognition through TinyASR or whisper.cpp.
//!
//! Recognition runs on a background worker thread against a local
//! model file. Audio is converted to mono `f32` samples in memory; no audio
//! file is written and no network request is made.

use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::c_char;
use std::path::Path;

use crate::model::{ModelEngine, ModelInfo};

/// A failure loading a model or transcribing a clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscribeError {
    ModelMissing,
    LoadFailed(String),
    Failed(String),
    NoSpeech,
    Cancelled,
}

impl fmt::Display for TranscribeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModelMissing => f.write_str(
                "The speech model isn't installed. Download it in Settings \u{2192} Models.",
            ),
            Self::LoadFailed(message) | Self::Failed(message) => f.write_str(message),
            Self::NoSpeech => {
                f.write_str("No speech was detected. Check the microphone input and try again.")
            }
            Self::Cancelled => f.write_str("Dictation cancelled."),
        }
    }
}

impl std::error::Error for TranscribeError {}

/// Result of one local transcription, with a language when available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transcript {
    pub text: String,
    pub language: Option<String>,
}

unsafe extern "C" {
    fn ansa_whisper_transcribe(
        model_path: *const c_char,
        samples: *const f32,
        n_samples: i32,
        language: *const c_char,
        initial_prompt: *const c_char,
        out_text: *mut *mut c_char,
        out_language: *mut *mut c_char,
    ) -> i32;
    fn ansa_parakeet_transcribe(
        model_path: *const c_char,
        samples: *const f32,
        n_samples: i32,
        out_text: *mut *mut c_char,
        out_language: *mut *mut c_char,
    ) -> i32;
    fn ansa_asr_free_string(value: *mut c_char);
}

fn take_string(pointer: *mut c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: the shim returns either null or a leaked C string allocated by
    // the shim; ownership moves back here and is released with free_string.
    let text = unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned();
    unsafe { ansa_asr_free_string(pointer) };
    text
}

/// Transcribe 16 kHz mono PCM16 samples with the selected local model.
///
/// `language` is a language code (`"en"`, `"de"`, ...) or `"auto"`.
/// TinyASR uses a supported language from its pack, Parakeet detects the language,
/// and `initial_prompt` is an optional vocabulary hint used by Whisper.
pub fn transcribe(
    model: &ModelInfo,
    model_path: &Path,
    samples: &[i16],
    language: &str,
    initial_prompt: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Transcript, TranscribeError> {
    use std::sync::atomic::Ordering;
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscribeError::Cancelled);
    }
    if samples.is_empty() {
        return Err(TranscribeError::NoSpeech);
    }
    let language = model.effective_language(language);
    if model.engine == ModelEngine::TinyAsr {
        return crate::tiny_asr::transcribe(model, model_path, samples, language, cancel);
    }
    let path = model_path.to_str().ok_or_else(|| {
        TranscribeError::LoadFailed(format!(
            "The speech model path isn't valid UTF-8: {}",
            model_path.display()
        ))
    })?;
    let path = CString::new(path)
        .map_err(|_| TranscribeError::LoadFailed("Invalid speech model path.".to_owned()))?;
    let pcm: Vec<f32> = samples
        .iter()
        .map(|&sample| f32::from(sample) / 32_768.0)
        .collect();
    let n_samples = i32::try_from(pcm.len())
        .map_err(|_| TranscribeError::Failed("The recording is too long.".to_owned()))?;

    let mut out_text: *mut c_char = std::ptr::null_mut();
    let mut out_language: *mut c_char = std::ptr::null_mut();
    // SAFETY: all pointers stay valid for the call; out pointers are written
    // by the shim and released by take_string.
    let code = unsafe {
        match model.engine {
            ModelEngine::TinyAsr => unreachable!("TinyASR is handled above"),
            ModelEngine::Whisper => {
                let language = CString::new(if language.trim().is_empty() {
                    "auto"
                } else {
                    language.trim()
                })
                .map_err(|_| TranscribeError::Failed("Invalid language code.".to_owned()))?;
                let prompt = CString::new(initial_prompt.trim())
                    .map_err(|_| TranscribeError::Failed("Invalid prompt.".to_owned()))?;
                ansa_whisper_transcribe(
                    path.as_ptr(),
                    pcm.as_ptr(),
                    n_samples,
                    language.as_ptr(),
                    prompt.as_ptr(),
                    &mut out_text,
                    &mut out_language,
                )
            }
            ModelEngine::Parakeet => ansa_parakeet_transcribe(
                path.as_ptr(),
                pcm.as_ptr(),
                n_samples,
                &mut out_text,
                &mut out_language,
            ),
        }
    };
    let mut text = take_string(out_text);
    let detected = take_string(out_language);
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscribeError::Cancelled);
    }
    match code {
        0 => {
            text = text.trim().to_owned();
            if text.is_empty() {
                return Err(TranscribeError::NoSpeech);
            }
            Ok(Transcript {
                text,
                language: (!detected.trim().is_empty()).then(|| detected.trim().to_owned()),
            })
        }
        1 => Err(TranscribeError::LoadFailed(format!(
            "The local speech model couldn't be loaded. Re-download it in Settings \u{2192} Models. ({})",
            model.name
        ))),
        3 => Err(TranscribeError::Failed(
            "The recording could not be sent to the speech model.".to_owned(),
        )),
        _ => Err(TranscribeError::Failed(
            "The local speech model could not transcribe this recording.".to_owned(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::find_model;

    #[test]
    fn missing_model_file_reports_load_failure_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let model = find_model("whisper-small.en-q5_1").unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let error = transcribe(
            model,
            &dir.path().join("missing.bin"),
            &[0i16; 16_000],
            "auto",
            "",
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(error, TranscribeError::LoadFailed(_)));
    }

    #[test]
    fn empty_audio_is_no_speech() {
        let dir = tempfile::tempdir().unwrap();
        let model = find_model("parakeet-tdt-0.6b-v3-q8_0").unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let error = transcribe(
            model,
            &dir.path().join("missing.bin"),
            &[],
            "auto",
            "",
            &cancel,
        )
        .unwrap_err();
        assert_eq!(error, TranscribeError::NoSpeech);
    }

    #[test]
    #[ignore = "requires ANSA_DICTATION_MODEL_ID, ANSA_DICTATION_MODEL_PATH and a 16 kHz ANSA_DICTATION_TEST_WAV"]
    fn local_model_transcribes_test_wav() {
        let id = std::env::var("ANSA_DICTATION_MODEL_ID")
            .unwrap_or_else(|_| crate::model::DEFAULT_MODEL_ID.to_owned());
        let model = find_model(&id).expect("known model id");
        let model_path = std::env::var("ANSA_DICTATION_MODEL_PATH").expect("model path");
        let wav_path = std::env::var("ANSA_DICTATION_TEST_WAV").expect("test wav");
        let bytes = std::fs::read(&wav_path).expect("read test wav");
        assert_eq!(&bytes[..4], b"RIFF");
        let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        assert_eq!(rate, 16_000);
        let samples: Vec<i16> = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes(*chunk))
            .collect();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let transcript =
            transcribe(model, Path::new(&model_path), &samples, "en", "", &cancel).unwrap();
        println!(
            "model={id} language={:?} text={:?}",
            transcript.language, transcript.text
        );
        assert!(!transcript.text.trim().is_empty());
    }
}

//! Batch decoding with the lightweight TinyASR model.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

use crate::engine::{TranscribeError, Transcript};
use crate::model::{ModelInfo, hex_digest};

fn unpack(path: &Path, file: &ModelInfo, limit: u64) -> Result<Vec<u8>, TranscribeError> {
    let error = || {
        TranscribeError::LoadFailed(format!(
            "Couldn't load {}. Remove TinyASR and download it again in Settings → Models.",
            file.name
        ))
    };
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|source| source.take(file.size + 1).read_to_end(&mut bytes))
        .map_err(|_| error())?;
    if bytes.len() as u64 != file.size || hex_digest(&Sha256::digest(&bytes)) != file.sha256 {
        return Err(error());
    }
    let mut unpacked = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .take(limit + 1)
        .read_to_end(&mut unpacked)
        .map_err(|_| error())?;
    if unpacked.len() as u64 > limit {
        return Err(error());
    }
    Ok(unpacked)
}

pub(crate) fn transcribe(
    model: &ModelInfo,
    path: &Path,
    samples: &[i16],
    language: &str,
    cancel: &AtomicBool,
) -> Result<Transcript, TranscribeError> {
    let vad = model
        .required_asset()
        .ok_or(TranscribeError::ModelMissing)?;
    let mut models = {
        let asr = unpack(path, model, 128 * 1024 * 1024)?;
        let vad = unpack(&path.with_file_name(vad.file), vad, 8 * 1024 * 1024)?;
        tinyasr::Models::load(tinyasr::Files {
            asr: &asr,
            vad: &vad,
        })
        .map_err(|_| {
            TranscribeError::LoadFailed(
                "Couldn't open TinyASR. Download it again in Settings → Models.".to_owned(),
            )
        })?
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscribeError::Cancelled);
    }
    models.set_threads(std::thread::available_parallelism().map_or(1, |count| count.get().min(4)));
    let mut decoder = tinyasr::Transcription::new(&models, language, tinyasr::DEFAULT_BEAM)
        .map_err(|_| {
            TranscribeError::Failed("TinyASR doesn't support this language.".to_owned())
        })?;
    let mut text = String::new();
    let mut append = |piece: Vec<tinyasr::Word>| {
        for word in piece {
            if !word.join && !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&word.text);
        }
    };
    let mut pcm = [0.0; tinyasr::SAMPLE_RATE as usize];
    for chunk in samples.chunks(pcm.len()) {
        if cancel.load(Ordering::Relaxed) {
            return Err(TranscribeError::Cancelled);
        }
        for (dst, &sample) in pcm.iter_mut().zip(chunk) {
            *dst = f32::from(sample) / 32_768.0;
        }
        decoder.push(&pcm[..chunk.len()]);
        pcm[..chunk.len()].fill(0.0);
        for piece in decoder.by_ref() {
            if cancel.load(Ordering::Relaxed) {
                return Err(TranscribeError::Cancelled);
            }
            append(piece);
        }
    }
    decoder.finish();
    for piece in decoder {
        if cancel.load(Ordering::Relaxed) {
            return Err(TranscribeError::Cancelled);
        }
        append(piece);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscribeError::Cancelled);
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(TranscribeError::NoSpeech);
    }
    Ok(Transcript {
        text: text.to_owned(),
        language: Some(language.to_owned()),
    })
}

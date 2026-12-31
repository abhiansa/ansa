//! Downloadable local transcription models.
//!
//! TinyASR is the default, alongside the Whisper and Parakeet models from
//! Vicinae's catalogue. Files are pinned to a revision, size and SHA-256 digest
//! and stored under `<data_dir>/models/`. The desktop UI owns the HTTPS download.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

pub const NO_MODEL: &str = "none";
pub const DEFAULT_MODEL_ID: &str = "tinyasr-en-es-it-pt";
pub const TINYASR_LANGUAGES: &[&str] = &["en", "es", "it", "pt"];

const TINYASR_REPO: &str = "TelegramMessenger/TinyASR";
const TINYASR_REVISION: &str = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239";
const WHISPER_REPO: &str = "ggerganov/whisper.cpp";
const WHISPER_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";
const PARAKEET_REPO: &str = "ggml-org/parakeet-GGUF";
const PARAKEET_REVISION: &str = "35156454d1a39de06863303dd209fd2bed6ee079";

/// Inference family used for a local model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelEngine {
    TinyAsr,
    Whisper,
    Parakeet,
}

/// Publisher shown as an icon badge in the model list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelVendor {
    TinyAsr,
    OpenAi,
    Nvidia,
}

/// One local transcription model Ansa can download and run itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub languages: &'static str,
    pub engine: ModelEngine,
    pub vendor: ModelVendor,
    pub repo: &'static str,
    pub revision: &'static str,
    pub file: &'static str,
    pub quantization: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

impl ModelInfo {
    /// Upstream URL on the default Hugging Face endpoint.
    pub fn url(&self) -> String {
        model_url("https://huggingface.co", self)
    }

    pub fn size_label(&self) -> String {
        format_size(self.download_size())
    }

    pub fn download_size(&self) -> u64 {
        self.size + self.required_asset().map_or(0, |asset| asset.size)
    }

    pub fn required_asset(&self) -> Option<&'static ModelInfo> {
        (self.id == DEFAULT_MODEL_ID).then_some(&TINYASR_VAD)
    }

    pub fn effective_language<'a>(&self, language: &'a str) -> &'a str {
        match self.engine {
            ModelEngine::TinyAsr if !TINYASR_LANGUAGES.contains(&language) => "en",
            ModelEngine::Whisper if self.id == "whisper-small.en-q5_1" => "en",
            ModelEngine::Parakeet => "auto",
            _ => language,
        }
    }

    /// Compact metadata line shown under the model description.
    pub fn meta_label(&self) -> String {
        format!(
            "{} \u{b7} {} \u{b7} {}",
            self.languages,
            self.size_label(),
            self.quantization
        )
    }
}

/// Build a Hugging Face resolve URL for a model at an arbitrary endpoint.
pub fn model_url(endpoint: &str, model: &ModelInfo) -> String {
    let directory = match model.engine {
        ModelEngine::TinyAsr => "models/",
        ModelEngine::Whisper | ModelEngine::Parakeet => "",
    };
    format!(
        "{}/{}/resolve/{}/{}{}",
        endpoint.trim_end_matches('/'),
        model.repo,
        model.revision,
        directory,
        model.file
    )
}

pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{} MB", bytes / 1_000_000)
    } else {
        format!("{} KB", bytes.div_ceil(1_000))
    }
}

const TINYASR_VAD: ModelInfo = ModelInfo {
    id: "tinyasr-vad",
    name: "TinyASR voice detection",
    description: "",
    languages: "",
    engine: ModelEngine::TinyAsr,
    vendor: ModelVendor::TinyAsr,
    repo: TINYASR_REPO,
    revision: TINYASR_REVISION,
    file: "silero_vad.onnx.gz",
    quantization: "",
    size: 1_936_861,
    sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
};

/// Local models offered in the download page, in display order.
pub const MODELS: [ModelInfo; 8] = [
    ModelInfo {
        id: DEFAULT_MODEL_ID,
        name: "TinyASR",
        description: "Recommended for quick, lightweight local dictation. Choose a spoken language in Dictation settings.",
        languages: "English, Spanish, Italian, Portuguese",
        engine: ModelEngine::TinyAsr,
        vendor: ModelVendor::TinyAsr,
        repo: TINYASR_REPO,
        revision: TINYASR_REVISION,
        file: "en-es-it-pt.tzf.gz",
        quantization: "INT4",
        size: 32_201_841,
        sha256: "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
    },
    ModelInfo {
        id: "whisper-large-v3-turbo-q5_0",
        name: "Whisper Large v3 Turbo (compact)",
        description: "Near large-v3 accuracy in about 100 languages, several times faster than the full model.",
        languages: "About 100 languages",
        engine: ModelEngine::Whisper,
        vendor: ModelVendor::OpenAi,
        repo: WHISPER_REPO,
        revision: WHISPER_REVISION,
        file: "ggml-large-v3-turbo-q5_0.bin",
        quantization: "q5_0",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
    ModelInfo {
        id: "whisper-large-v3-turbo",
        name: "Whisper Large v3 Turbo",
        description: "Full-precision turbo. Slightly more accurate than the compact file at about three times the size.",
        languages: "About 100 languages",
        engine: ModelEngine::Whisper,
        vendor: ModelVendor::OpenAi,
        repo: WHISPER_REPO,
        revision: WHISPER_REVISION,
        file: "ggml-large-v3-turbo.bin",
        quantization: "f16",
        size: 1_624_555_275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    },
    ModelInfo {
        id: "whisper-large-v3-q5_0",
        name: "Whisper Large v3",
        description: "Higher accuracy outside English at the cost of slower transcription on CPU.",
        languages: "About 100 languages",
        engine: ModelEngine::Whisper,
        vendor: ModelVendor::OpenAi,
        repo: WHISPER_REPO,
        revision: WHISPER_REVISION,
        file: "ggml-large-v3-q5_0.bin",
        quantization: "q5_0",
        size: 1_081_140_203,
        sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
    },
    ModelInfo {
        id: "whisper-small-q5_1",
        name: "Whisper Small",
        description: "Lightweight multilingual model. Usable on CPU-only machines with a good microphone.",
        languages: "About 100 languages",
        engine: ModelEngine::Whisper,
        vendor: ModelVendor::OpenAi,
        repo: WHISPER_REPO,
        revision: WHISPER_REVISION,
        file: "ggml-small-q5_1.bin",
        quantization: "q5_1",
        size: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    },
    ModelInfo {
        id: "whisper-small.en-q5_1",
        name: "Whisper Small (English)",
        description: "Lightweight English-only model. Slightly more accurate than multilingual small for English.",
        languages: "English",
        engine: ModelEngine::Whisper,
        vendor: ModelVendor::OpenAi,
        repo: WHISPER_REPO,
        revision: WHISPER_REVISION,
        file: "ggml-small.en-q5_1.bin",
        quantization: "q5_1",
        size: 190_098_681,
        sha256: "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30",
    },
    ModelInfo {
        id: "parakeet-tdt-0.6b-v3-q8_0",
        name: "Parakeet v3",
        description: "Very fast and comfortable on CPU. English and 24 other European languages, detected automatically.",
        languages: "English and 24 European languages",
        engine: ModelEngine::Parakeet,
        vendor: ModelVendor::Nvidia,
        repo: PARAKEET_REPO,
        revision: PARAKEET_REVISION,
        file: "ggml-parakeet-tdt-0.6b-v3-q8_0.bin",
        quantization: "q8_0",
        size: 668_757_119,
        sha256: "4d64e9e96c2792186d072fde0034df0ad670cf680a2f53069052ead827fd600e",
    },
    ModelInfo {
        id: "parakeet-tdt-0.6b-v3-f16",
        name: "Parakeet v3 (full precision)",
        description: "Full-precision Parakeet. Same language coverage, about twice the size of the compact file.",
        languages: "English and 24 European languages",
        engine: ModelEngine::Parakeet,
        vendor: ModelVendor::Nvidia,
        repo: PARAKEET_REPO,
        revision: PARAKEET_REVISION,
        file: "ggml-parakeet-tdt-0.6b-v3-f16.bin",
        quantization: "f16",
        size: 1_255_897_319,
        sha256: "833bffc9513b2cae867ee9e51633cfd11e4d51aaa5597c8ac02159385a2b426f",
    },
];

/// Look up a model by its stable id.
pub fn find_model(id: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|model| model.id == id)
}

/// Directory holding downloaded model files for a profile.
pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

/// Final path of a model file.
pub fn model_path(data_dir: &Path, model: &ModelInfo) -> PathBuf {
    models_dir(data_dir).join(model.file)
}

/// Partial download path (used for resumable downloads).
pub fn model_partial_path(data_dir: &Path, model: &ModelInfo) -> PathBuf {
    models_dir(data_dir).join(format!("{}.part", model.file))
}

/// A model is installed when its file exists and matches the pinned byte size.
/// The SHA-256 digest is verified when a download is committed.
pub fn model_installed(data_dir: &Path, model: &ModelInfo) -> bool {
    model_file_present(data_dir, model)
        && model
            .required_asset()
            .is_none_or(|asset| model_file_present(data_dir, asset))
}

pub fn model_file_present(data_dir: &Path, model: &ModelInfo) -> bool {
    fs::metadata(model_path(data_dir, model))
        .is_ok_and(|meta| meta.is_file() && meta.len() == model.size)
}

/// Remove an installed model and any partial download for it.
pub fn remove_model(data_dir: &Path, model: &ModelInfo) -> Result<(), ModelError> {
    for file in std::iter::once(model).chain(model.required_asset()) {
        for path in [
            model_path(data_dir, file),
            model_partial_path(data_dir, file),
        ] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(ModelError::Io(format!(
                        "couldn't remove {}: {error}",
                        path.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Format bytes as lowercase hexadecimal for model digest comparison.
pub fn hex_digest(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
}

impl DownloadProgress {
    pub fn percent(&self) -> u8 {
        (self.downloaded.min(self.total) * 100)
            .checked_div(self.total)
            .unwrap_or(0)
            .min(100) as u8
    }

    pub fn megabytes(&self) -> (u64, u64) {
        (self.downloaded / 1_000_000, self.total.div_ceil(1_000_000))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    Cancelled,
    Network(String),
    Io(String),
    Checksum { file: String },
    Size { file: String },
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Model download cancelled."),
            Self::Network(message) | Self::Io(message) => f.write_str(message),
            Self::Checksum { file } => write!(
                f,
                "The downloaded {file} failed its SHA-256 check and was removed."
            ),
            Self::Size { file } => {
                write!(f, "The downloaded {file} was incomplete and was removed.")
            }
        }
    }
}

impl std::error::Error for ModelError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_unique_ids_files_sizes_and_hashes() {
        for (index, model) in MODELS.iter().enumerate() {
            assert!(!model.id.is_empty());
            assert_eq!(model.sha256.len(), 64);
            assert!(model.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert!(model.size > 0);
            assert!(model.url().ends_with(model.file));
            assert!(model.meta_label().contains(model.languages));
            assert!(
                MODELS[index + 1..]
                    .iter()
                    .all(|other| other.id != model.id && other.file != model.file)
            );
        }
        assert!(find_model("whisper-large-v3-turbo-q5_0").is_some());
        assert!(find_model(NO_MODEL).is_none());
    }

    #[test]
    fn install_check_uses_pinned_size_and_remove_cleans_partial() {
        let dir = tempfile::tempdir().unwrap();
        let model = find_model("whisper-large-v3-turbo-q5_0").unwrap();
        let models = models_dir(dir.path());
        fs::create_dir_all(&models).unwrap();
        assert!(!model_installed(dir.path(), model));
        let file = fs::File::create(model_path(dir.path(), model)).unwrap();
        file.set_len(model.size).unwrap();
        fs::write(model_partial_path(dir.path(), model), b"partial").unwrap();
        assert!(model_installed(dir.path(), model));
        remove_model(dir.path(), model).unwrap();
        assert!(!model_installed(dir.path(), model));
        assert!(!model_partial_path(dir.path(), model).exists());
    }

    #[test]
    fn tinyasr_requires_both_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let model = find_model(DEFAULT_MODEL_ID).unwrap();
        let vad = model.required_asset().unwrap();
        fs::create_dir_all(models_dir(dir.path())).unwrap();
        for file in [model, vad] {
            assert!(!model_installed(dir.path(), model));
            assert!(file.url().ends_with(&format!("/models/{}", file.file)));
            fs::File::create(model_path(dir.path(), file))
                .unwrap()
                .set_len(file.size)
                .unwrap();
        }
        assert!(model_installed(dir.path(), model));
        remove_model(dir.path(), model).unwrap();
        assert!(!model_path(dir.path(), model).exists());
        assert!(!model_path(dir.path(), vad).exists());
    }

    #[test]
    fn download_progress_bounds_and_units() {
        let progress = DownloadProgress {
            downloaded: 50_000_000,
            total: 100_000_000,
        };
        assert_eq!(progress.percent(), 50);
        assert_eq!(progress.megabytes(), (50, 100));
        let zero = DownloadProgress {
            downloaded: 0,
            total: 0,
        };
        assert_eq!(zero.percent(), 0);
    }

    #[test]
    fn size_labels_are_readable() {
        assert_eq!(format_size(574_041_195), "574 MB");
        assert_eq!(format_size(1_624_555_275), "1.62 GB");
    }
}

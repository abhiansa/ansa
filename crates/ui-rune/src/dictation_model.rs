//! Explicit, checksum-verified local model downloads for dictation.
//!
//! Stores model files under `<data_dir>/models/` with resumable `.part` downloads,
//! optional
//! `HF_ENDPOINT` / `HF_TOKEN` environment overrides, and SHA-256 verification
//! before the partial file is atomically renamed into place.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ansa_dictation::{
    DownloadProgress, ModelError, ModelInfo, hex_digest, model_file_present, model_partial_path,
    model_path, model_url, models_dir,
};
use sha2::{Digest, Sha256};
use zed_reqwest::blocking::Client;

fn endpoint() -> String {
    std::env::var("HF_ENDPOINT")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "https://huggingface.co".to_owned())
}

fn token() -> String {
    std::env::var("HF_TOKEN")
        .ok()
        .map(|value| value.trim().to_owned())
        .unwrap_or_default()
}

fn sha256_file(path: &Path) -> Result<String, ModelError> {
    let mut file = File::open(path)
        .map_err(|error| ModelError::Io(format!("couldn't read {}: {error}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            ModelError::Io(format!("couldn't read {}: {error}", path.display()))
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_digest(&hasher.finalize()))
}

/// Download, resume, verify and install all files for one model.
///
/// The `.part` file is kept on cancellation or network interruption so the
/// next attempt resumes with an HTTP Range request. A completed download is
/// only renamed into place after its byte size and SHA-256 digest match the
/// model catalogue entry.
pub(crate) fn download_model(
    data_dir: &Path,
    model: &ModelInfo,
    cancel: &AtomicBool,
    mut progress: impl FnMut(DownloadProgress),
) -> Result<(), ModelError> {
    let total = model.download_size();
    let mut finished = 0;
    for file in std::iter::once(model).chain(model.required_asset()) {
        download_file(data_dir, file, cancel, |part| {
            progress(DownloadProgress {
                downloaded: finished + part.downloaded,
                total,
            });
        })?;
        finished += file.size;
    }
    Ok(())
}

fn download_file(
    data_dir: &Path,
    model: &ModelInfo,
    cancel: &AtomicBool,
    mut progress: impl FnMut(DownloadProgress),
) -> Result<(), ModelError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ModelError::Cancelled);
    }
    if model_file_present(data_dir, model) {
        progress(DownloadProgress {
            downloaded: model.size,
            total: model.size,
        });
        return Ok(());
    }
    let directory = models_dir(data_dir);
    fs::create_dir_all(&directory)
        .map_err(|error| ModelError::Io(format!("couldn't create the model folder: {error}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&directory, fs::Permissions::from_mode(0o700));
    }
    let target = model_path(data_dir, model);
    let part = model_partial_path(data_dir, model);
    if target.exists() {
        let _ = fs::remove_file(&target);
    }

    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&part)
        .map_err(|error| ModelError::Io(format!("couldn't open {}: {error}", part.display())))?;
    let mut offset = file
        .metadata()
        .map_err(|error| ModelError::Io(format!("couldn't inspect {}: {error}", part.display())))?
        .len();
    if offset > model.size {
        file.set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|error| {
                ModelError::Io(format!("couldn't reset {}: {error}", part.display()))
            })?;
        offset = 0;
    }
    let total = model.size;
    if offset > 0 {
        progress(DownloadProgress {
            downloaded: offset,
            total,
        });
    }

    if offset < total {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(180))
            .user_agent("Ansa/0.1 dictation-model (local)")
            .build()
            .map_err(|error| {
                ModelError::Network(format!("couldn't start the model download: {error}"))
            })?;
        let url = model_url(&endpoint(), model);
        let token = token();
        let mut restarted = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ModelError::Cancelled);
            }
            let mut request = client.get(&url);
            if offset > 0 {
                request = request.header("Range", format!("bytes={offset}-"));
            }
            if !token.is_empty() {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
            let mut response = request.send().map_err(|error| {
                ModelError::Network(format!("couldn't download {}: {error}", model.file))
            })?;
            let status = response.status().as_u16();
            if status == 416 && offset == total {
                break;
            }
            if offset > 0 && status == 200 {
                // The server ignored the Range request; restart from scratch.
                file.set_len(0)
                    .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
                    .map_err(|error| {
                        ModelError::Io(format!("couldn't reset {}: {error}", part.display()))
                    })?;
                offset = 0;
            } else if status != 200 && status != 206 {
                return Err(ModelError::Network(format!(
                    "couldn't download {}: server answered HTTP {status}",
                    model.file
                )));
            }
            if status == 206 && offset > 0 {
                file.seek(SeekFrom::End(0)).map_err(|error| {
                    ModelError::Io(format!("couldn't seek {}: {error}", part.display()))
                })?;
            }
            let mut buffer = [0u8; 64 * 1024];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = file.flush();
                    return Err(ModelError::Cancelled);
                }
                let read = match response.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) => {
                        let _ = file.flush();
                        return Err(ModelError::Network(format!(
                            "download of {} failed: {error}",
                            model.name
                        )));
                    }
                };
                if offset + read as u64 > total {
                    let _ = file.set_len(0);
                    return Err(ModelError::Size {
                        file: model.file.to_owned(),
                    });
                }
                if let Err(error) = file.write_all(&buffer[..read]) {
                    return Err(ModelError::Io(format!(
                        "couldn't save {}: {error}",
                        model.file
                    )));
                }
                offset += read as u64;
                progress(DownloadProgress {
                    downloaded: offset,
                    total,
                });
            }
            if let Err(error) = file.flush() {
                return Err(ModelError::Io(format!(
                    "couldn't finish {}: {error}",
                    model.file
                )));
            }
            if offset >= total {
                break;
            }
            if restarted {
                return Err(ModelError::Network(format!(
                    "download of {} ended before the whole file arrived",
                    model.name
                )));
            }
            restarted = true;
        }
    }

    drop(file);
    if offset != total {
        return Err(ModelError::Size {
            file: model.file.to_owned(),
        });
    }
    progress(DownloadProgress {
        downloaded: total,
        total,
    });
    if cancel.load(Ordering::Relaxed) {
        return Err(ModelError::Cancelled);
    }
    let digest = sha256_file(&part)?;
    if digest != model.sha256 {
        let _ = fs::remove_file(&part);
        return Err(ModelError::Checksum {
            file: model.file.to_owned(),
        });
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ModelError::Cancelled);
    }
    fs::rename(&part, &target)
        .map_err(|error| ModelError::Io(format!("couldn't install {}: {error}", model.file)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ansa_dictation::{DEFAULT_MODEL_ID, find_model, model_installed, remove_model};

    #[test]
    fn cancelled_download_keeps_partial_for_resume_and_remove_cleans_it() {
        let dir = tempfile::tempdir().unwrap();
        let model = find_model("whisper-small-q5_1").unwrap();
        fs::create_dir_all(models_dir(dir.path())).unwrap();
        fs::write(model_partial_path(dir.path(), model), b"partial").unwrap();
        let cancel = AtomicBool::new(true);
        let result = download_model(dir.path(), model, &cancel, |_| {});
        assert_eq!(result, Err(ModelError::Cancelled));
        assert_eq!(
            fs::read(model_partial_path(dir.path(), model)).unwrap(),
            b"partial"
        );
        assert!(!model_installed(dir.path(), model));
        remove_model(dir.path(), model).unwrap();
        assert!(!model_partial_path(dir.path(), model).exists());
    }

    #[test]
    #[ignore = "requires network access to Hugging Face and downloads about 34 MB"]
    fn online_download_resumes_cancelled_partial_and_verifies_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let model = find_model(DEFAULT_MODEL_ID).unwrap();
        let cancel = AtomicBool::new(false);
        let result = download_model(dir.path(), model, &cancel, |progress| {
            if progress.downloaded > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(result, Err(ModelError::Cancelled));
        let partial = model_partial_path(dir.path(), model);
        let partial_len = fs::metadata(&partial).unwrap().len();
        assert!(partial_len > 0 && partial_len < model.size);

        let cancel = AtomicBool::new(false);
        let mut progress = None;
        let result = download_model(dir.path(), model, &cancel, |update| progress = Some(update));
        assert_eq!(result, Ok(()));
        assert!(model_installed(dir.path(), model));
        let last = progress.unwrap();
        assert_eq!(last.downloaded, model.download_size());
        assert_eq!(last.total, model.download_size());
        assert!(!partial.exists());
        remove_model(dir.path(), model).unwrap();
        assert!(!model_installed(dir.path(), model));
    }
}

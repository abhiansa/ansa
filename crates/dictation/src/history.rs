//! Opt-in local transcript history, sealed with Ansa's vault.
//!
//! Only transcript text and timestamps are stored; audio is never retained.
//! History is off by default, has a bounded entry count, and is pruned to the
//! configured retention window on load and append.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use ansa_vault::{SealedPayload, Vault};
use serde::{Deserialize, Serialize};

const CONTEXT: &str = "dictation-history";
/// Upper bound so the sealed history always fits the vault's 1 MiB payload.
pub const MAX_HISTORY_ENTRIES: usize = 500;
const MAX_HISTORY_BYTES: usize = 1024 * 1024;

/// One saved transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictationEntry {
    pub id: u64,
    pub text: String,
    /// Unix epoch milliseconds.
    pub created_at_ms: u64,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryError {
    Vault(String),
    Io(String),
    Corrupt(String),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vault(message) | Self::Io(message) | Self::Corrupt(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for HistoryError {}

/// Vault-backed store for `<data_dir>/dictation/history.sealed.json`.
pub struct HistoryStore {
    data_dir: PathBuf,
    vault: Vault,
}

impl fmt::Debug for HistoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryStore")
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

impl HistoryStore {
    /// Open the profile's existing vault, creating it if necessary.
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, HistoryError> {
        let data_dir = data_dir.as_ref().to_path_buf();
        let vault_dir = data_dir.join("vault");
        let vault = Vault::open_existing(&vault_dir, false)
            .or_else(|_| Vault::open(&vault_dir))
            .map_err(|error| {
                HistoryError::Vault(format!("History vault is unavailable: {error}"))
            })?;
        Ok(Self { data_dir, vault })
    }

    /// Memory-only vault for tests and disposable sessions.
    pub fn open_memory(data_dir: impl AsRef<Path>) -> Result<Self, HistoryError> {
        let vault = Vault::memory_only()
            .map_err(|error| HistoryError::Vault(format!("History vault failed: {error}")))?;
        Ok(Self {
            data_dir: data_dir.as_ref().to_path_buf(),
            vault,
        })
    }

    fn path(&self) -> PathBuf {
        self.data_dir.join("dictation").join("history.sealed.json")
    }

    /// Load all saved transcripts in newest-first order.
    pub fn load(&self) -> Result<Vec<DictationEntry>, HistoryError> {
        let path = self.path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(HistoryError::Io(format!(
                    "Could not read dictation history: {error}"
                )));
            }
        };
        if bytes.len() > 3 * 1024 * 1024 {
            return Err(HistoryError::Corrupt(
                "Dictation history file is too large.".to_owned(),
            ));
        }
        let payload: SealedPayload = serde_json::from_slice(&bytes)
            .map_err(|_| HistoryError::Corrupt("Dictation history is unreadable.".to_owned()))?;
        let plain = self
            .vault
            .open_payload(&payload, CONTEXT)
            .map_err(|error| {
                HistoryError::Vault(format!("Could not unseal dictation history: {error}"))
            })?;
        if plain.len() > MAX_HISTORY_BYTES {
            return Err(HistoryError::Corrupt(
                "Dictation history payload is too large.".to_owned(),
            ));
        }
        let mut entries: Vec<DictationEntry> = serde_json::from_slice(&plain).map_err(|_| {
            HistoryError::Corrupt("Dictation history contents are unreadable.".to_owned())
        })?;
        entries.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms).then(b.id.cmp(&a.id)));
        entries.truncate(MAX_HISTORY_ENTRIES);
        Ok(entries)
    }

    /// Seal and atomically save the given transcripts (newest first).
    pub fn save(&self, entries: &[DictationEntry]) -> Result<(), HistoryError> {
        let trimmed: Vec<&DictationEntry> = entries.iter().take(MAX_HISTORY_ENTRIES).collect();
        let bytes = serde_json::to_vec(&trimmed).map_err(|error| {
            HistoryError::Io(format!("Could not encode dictation history: {error}"))
        })?;
        if bytes.len() > MAX_HISTORY_BYTES {
            return Err(HistoryError::Io(
                "Dictation history is full; clear it or lower retention.".to_owned(),
            ));
        }
        let payload = self.vault.seal(&bytes, CONTEXT).map_err(|error| {
            HistoryError::Vault(format!("Could not seal dictation history: {error}"))
        })?;
        let encoded = serde_json::to_vec(&payload)
            .map_err(|error| HistoryError::Io(format!("Could not encode history file: {error}")))?;
        let path = self.path();
        let directory = path.parent().unwrap_or(&self.data_dir);
        fs::create_dir_all(directory).map_err(|error| {
            HistoryError::Io(format!("Could not create history folder: {error}"))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(directory, fs::Permissions::from_mode(0o700));
        }
        let temp = directory.join(format!(
            ".history-{}-{}.tmp",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        fs::write(&temp, encoded).map_err(|error| {
            HistoryError::Io(format!("Could not write dictation history: {error}"))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o600));
        }
        if let Err(error) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            return Err(HistoryError::Io(format!(
                "Could not replace dictation history: {error}"
            )));
        }
        Ok(())
    }
}

/// Remove entries older than `retention_days` and enforce the entry cap.
pub fn prune_entries(entries: &mut Vec<DictationEntry>, retention_days: u32, now_ms: u64) {
    let retention_ms = u64::from(retention_days.max(1)) * 24 * 60 * 60 * 1000;
    let cutoff = now_ms.saturating_sub(retention_ms);
    entries.retain(|entry| entry.created_at_ms >= cutoff);
    entries.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms).then(b.id.cmp(&a.id)));
    entries.truncate(MAX_HISTORY_ENTRIES);
}

/// Current wall-clock time in Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

/// Next monotonic entry id given existing entries and the current time.
pub fn next_entry_id(entries: &[DictationEntry], now_ms: u64) -> u64 {
    let highest = entries.iter().map(|entry| entry.id).max().unwrap_or(0);
    now_ms.max(highest.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_history_round_trips_without_plaintext_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStore::open_memory(dir.path()).unwrap();
        let entries = vec![DictationEntry {
            id: 2,
            text: "the secret transcript".into(),
            created_at_ms: 2_000,
            duration_ms: 1_500,
        }];
        store.save(&entries).unwrap();
        let raw = fs::read(store.path()).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("secret transcript"));
        assert_eq!(store.load().unwrap(), entries);
    }

    #[test]
    fn prune_applies_retention_and_cap() {
        let now = 10 * 24 * 60 * 60 * 1000u64;
        let mut entries = vec![
            DictationEntry {
                id: 1,
                text: "old".into(),
                created_at_ms: now - 8 * 24 * 60 * 60 * 1000,
                duration_ms: 1,
            },
            DictationEntry {
                id: 2,
                text: "new".into(),
                created_at_ms: now - 1000,
                duration_ms: 1,
            },
        ];
        prune_entries(&mut entries, 7, now);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "new");
    }

    #[test]
    fn missing_history_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = HistoryStore::open_memory(dir.path()).unwrap();
        assert!(store.load().unwrap().is_empty());
    }

    #[test]
    fn entry_ids_stay_unique_with_same_millisecond() {
        let entries = vec![DictationEntry {
            id: 100,
            text: "a".into(),
            created_at_ms: 100,
            duration_ms: 1,
        }];
        assert_eq!(next_entry_id(&entries, 100), 101);
        assert_eq!(next_entry_id(&entries, 200), 200);
    }
}

use std::ffi::OsString;
use std::path::PathBuf;

/// Environment variable that overrides the per-user data directory.
pub const DATA_DIR_ENV: &str = "ANSA_DATA_DIR";

/// Resolves the data directory using an injectable environment lookup.
///
/// An explicit override takes precedence over the platform per-user
/// application data directory and the fallback for unusual environments.
pub fn resolve_data_dir(env: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let nonblank = |key: &str| env(key).filter(|value| !value.to_string_lossy().trim().is_empty());
    if let Some(value) = nonblank(DATA_DIR_ENV) {
        return PathBuf::from(value);
    }
    platform_data_dir(&nonblank).unwrap_or_else(|| PathBuf::from(".ansa-alpha"))
}

/// Resolves the data directory from the real process environment.
pub fn default_data_dir() -> PathBuf {
    resolve_data_dir(|key| std::env::var_os(key))
}

#[cfg(windows)]
fn platform_data_dir(env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    env("LOCALAPPDATA").map(|value| PathBuf::from(value).join("Ansa").join("alpha"))
}

#[cfg(target_os = "macos")]
fn platform_data_dir(env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    env("HOME").map(|value| PathBuf::from(value).join("Library/Application Support/Ansa/alpha"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_data_dir(env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(path) = env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(path.join("Ansa/alpha"));
    }
    env("HOME").map(|value| PathBuf::from(value).join(".local/share/Ansa/alpha"))
}

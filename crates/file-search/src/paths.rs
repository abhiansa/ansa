use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::Error;

pub(crate) const CACHE_DIRECTORY: &str = "file-search";
pub(crate) const DATABASE_FILE: &str = "index.sqlite";
pub(crate) const MAX_DEPTH: usize = 256;

/// The directory roots and excluded paths of a file index.
#[derive(Clone, Debug)]
pub struct Scope {
    pub(crate) roots: Vec<PathBuf>,
    pub(crate) exclusions: Vec<PathBuf>,
    pub(crate) include_hidden: bool,
    pub(crate) patterns: Vec<String>,
    name_ignores: GlobSet,
    path_ignores: GlobSet,
}

impl PartialEq for Scope {
    fn eq(&self, other: &Self) -> bool {
        self.roots == other.roots
            && self.exclusions == other.exclusions
            && self.include_hidden == other.include_hidden
            && self.patterns == other.patterns
    }
}

impl Eq for Scope {}

impl Scope {
    /// Resolves existing roots and exclusions to absolute paths. Overlapping
    /// roots are allowed, for example when explicitly including a Unix mount.
    pub fn new(roots: &[PathBuf], exclusions: &[PathBuf]) -> Result<Self, Error> {
        Self::resolve(roots, exclusions, true, false)
    }

    /// Builds a persisted desktop scope. Retains unavailable absolute paths
    /// so other roots still work when a drive is disconnected.
    pub fn configured(
        roots: &[PathBuf],
        exclusions: &[PathBuf],
        include_hidden: bool,
    ) -> Result<Self, Error> {
        Self::resolve(roots, exclusions, include_hidden, true)
    }

    fn resolve(
        roots: &[PathBuf],
        exclusions: &[PathBuf],
        include_hidden: bool,
        allow_unavailable: bool,
    ) -> Result<Self, Error> {
        if roots.is_empty() {
            return Err(Error::NoRoots);
        }
        let canonical = |path: &PathBuf| match path.canonicalize() {
            Ok(path) => Ok(path),
            Err(_)
                if allow_unavailable
                    && path.is_absolute()
                    && !path
                        .components()
                        .any(|part| matches!(part, Component::ParentDir)) =>
            {
                Ok(path.clone())
            }
            Err(error) => Err(Error::InvalidPath(path.clone(), error)),
        };
        let roots = roots.iter().map(canonical).collect::<Result<Vec<_>, _>>()?;
        let exclusions = exclusions
            .iter()
            .map(canonical)
            .collect::<Result<Vec<_>, _>>()?;
        let scope = Self::from_saved(roots, exclusions, include_hidden, Vec::new())?;
        for root in &scope.roots {
            let valid = match fs::symlink_metadata(root) {
                Ok(meta) => meta.is_dir() && !is_link(&meta),
                Err(_) => allow_unavailable,
            };
            if !valid || (!allow_unavailable && scope.excludes(root)) {
                return Err(Error::InvalidRoot(root.clone()));
            }
        }
        Ok(scope)
    }

    /// Adds globs to ignore. A glob containing `/` matches a root-relative
    /// path; other globs match any filename or folder name.
    pub fn with_ignore_patterns(mut self, patterns: &[String]) -> Result<Self, Error> {
        (self.patterns, self.name_ignores, self.path_ignores) = compile_patterns(patterns)?;
        Ok(self)
    }

    /// Validates a list of globs before committing it to settings.
    pub fn validate_ignore_patterns(patterns: &[String]) -> Result<(), Error> {
        compile_patterns(patterns).map(|_| ())
    }

    pub(crate) fn from_saved(
        mut roots: Vec<PathBuf>,
        mut exclusions: Vec<PathBuf>,
        include_hidden: bool,
        patterns: Vec<String>,
    ) -> Result<Self, Error> {
        roots.sort_unstable();
        roots.dedup();
        exclusions.sort_unstable();
        exclusions.dedup();
        Self {
            roots,
            exclusions,
            include_hidden,
            patterns: Vec::new(),
            name_ignores: GlobSet::empty(),
            path_ignores: GlobSet::empty(),
        }
        .with_ignore_patterns(&patterns)
    }

    /// Absolute, resolved directories included in the index.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Absolute, resolved paths omitted from every root.
    pub fn exclusions(&self) -> &[PathBuf] {
        &self.exclusions
    }

    pub(crate) fn excludes(&self, path: &Path) -> bool {
        self.exclusions
            .iter()
            .any(|excluded| path.starts_with(excluded))
    }

    pub(crate) fn containing_root(&self, path: &Path) -> Option<&Path> {
        // Roots are sorted; a descendant sorts after its ancestors.
        self.roots
            .iter()
            .rfind(|root| path.starts_with(root))
            .map(PathBuf::as_path)
    }

    pub(crate) fn ignores(&self, root: &Path, path: &Path) -> bool {
        if self.patterns.is_empty() || path == root {
            return false;
        }
        path.file_name()
            .is_some_and(|name| self.name_ignores.is_match(name))
            || path
                .strip_prefix(root)
                .is_ok_and(|relative| self.path_ignores.is_match(relative))
    }

    pub(crate) fn accepts_event(&self, path: &Path) -> bool {
        path.is_absolute()
            && !path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
            && !self.excludes(path)
            && self.containing_root(path).is_some()
    }
}

fn compile_patterns(patterns: &[String]) -> Result<(Vec<String>, GlobSet, GlobSet), Error> {
    if patterns.len() > 128 {
        return Err(Error::InvalidPattern("add at most 128 patterns".to_owned()));
    }
    let mut names = GlobSetBuilder::new();
    let mut paths = GlobSetBuilder::new();
    let mut patterns = patterns.to_vec();
    patterns.sort_unstable();
    patterns.dedup();
    for pattern in &patterns {
        if pattern.is_empty() || pattern.len() > 512 || pattern.chars().any(char::is_control) {
            return Err(Error::InvalidPattern(
                "use 1–512 bytes without control characters".to_owned(),
            ));
        }
        let builder = if pattern.contains('/') {
            &mut paths
        } else {
            &mut names
        };
        // A trailing `/**` also excludes the named directory itself, so a
        // common rule can prune a large tree without opening it.
        let pattern = pattern
            .strip_suffix("/**")
            .filter(|base| !base.is_empty())
            .unwrap_or(pattern);
        builder.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .case_insensitive(cfg!(windows))
                .build()
                .map_err(|error| Error::InvalidPattern(error.to_string()))?,
        );
    }
    let build = |builder: GlobSetBuilder| {
        builder
            .build()
            .map_err(|error| Error::InvalidPattern(error.to_string()))
    };
    Ok((patterns, build(names)?, build(paths)?))
}
pub(crate) fn is_dotfile(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

pub(crate) fn is_hidden(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x2 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

pub(crate) fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes directory junctions and offline/cloud reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(crate) fn is_cloud_file(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // OFFLINE, RECALL_ON_OPEN or RECALL_ON_DATA_ACCESS. Allow metadata
        // for these regular leaves, never traversal into a reparse directory.
        meta.is_file() && meta.file_attributes() & 0x0044_1000 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

pub(crate) fn same_volume(a: &Metadata, b: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev()
    }
    // On Windows the crawler already skips volume mount-point reparse records.
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        true
    }
}

pub(crate) fn checked_target(
    root: &Path,
    target: &Path,
    include_hidden: bool,
) -> io::Result<(Metadata, Metadata)> {
    // Win32's prefix-only ancestors (such as `\\?\C:`) are not directories.
    // Recheck top-down so a replaced ancestor is not followed as a link.
    let ancestors: Vec<_> = target
        .ancestors()
        .filter(|path| path.is_absolute())
        .collect();
    let mut volume = None;
    for path in ancestors.into_iter().rev() {
        let meta = fs::symlink_metadata(path)?;
        if (is_link(&meta) && !(path == target && path != root && is_cloud_file(&meta)))
            || ((path == root || path != target) && !meta.is_dir())
            || volume
                .as_ref()
                .is_some_and(|root| !same_volume(root, &meta))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "linked or out-of-volume path",
            ));
        }
        if volume.is_some() && !include_hidden && (is_dotfile(path) || is_hidden(&meta)) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        if path == root {
            volume = Some(meta.clone());
        }
        if path == target
            && let Some(volume) = volume
        {
            return Ok((volume, meta));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "path outside index root",
    ))
}

// A BLOB preserves native paths, including an invalid UTF-8 name on Unix or
// unpaired surrogates on Windows. Its ordering also supports subtree deletes.
#[cfg(unix)]
pub(crate) fn encode(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
pub(crate) fn decode(bytes: Vec<u8>) -> Result<PathBuf, Error> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes).into())
}

#[cfg(windows)]
pub(crate) fn encode(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    if let Some(utf8) = path.to_str() {
        return utf8.as_bytes().to_vec();
    }
    // Most Windows paths fit in UTF-8. Escape isolated UTF-16 surrogates so
    // the B-tree key stays compact and both encodings share directory prefixes.
    let mut bytes = Vec::new();
    for scalar in char::decode_utf16(path.as_os_str().encode_wide()) {
        match scalar {
            Ok(ch) => bytes.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(error) => {
                bytes.push(0xff);
                bytes.extend(error.unpaired_surrogate().to_le_bytes());
            }
        }
    }
    bytes
}

#[cfg(windows)]
pub(crate) fn decode(bytes: Vec<u8>) -> Result<PathBuf, Error> {
    use std::os::windows::ffi::OsStringExt;
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return Ok(text.into()),
        Err(error) => error.into_bytes(),
    };
    let mut wide = Vec::new();
    let mut remaining = bytes.as_slice();
    while let Some(marker) = remaining.iter().position(|byte| *byte == 0xff) {
        let (utf8, escaped) = remaining.split_at(marker);
        let [0xff, low, high, rest @ ..] = escaped else {
            return Err(Error::IncompatibleIndex);
        };
        let word = u16::from_le_bytes([*low, *high]);
        if !(0xd800..=0xdfff).contains(&word) {
            return Err(Error::IncompatibleIndex);
        }
        wide.extend(
            std::str::from_utf8(utf8)
                .map_err(|_| Error::IncompatibleIndex)?
                .encode_utf16(),
        );
        wide.push(word);
        remaining = rest;
    }
    wide.extend(
        std::str::from_utf8(remaining)
            .map_err(|_| Error::IncompatibleIndex)?
            .encode_utf16(),
    );
    Ok(OsString::from_wide(&wide).into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;

    #[test]
    fn windows_path_key_round_trips_unpaired_surrogates_and_keeps_parent_prefix() {
        let parent = Path::new(r"C:\files");
        let native = OsString::from_wide(&[0xd8ff, 0x41, 0xdc00]);
        let child = parent.join(native);
        let key = encode(&child);
        let (start, end) = subtree_range(parent, encode(parent));
        assert!(key >= start && key < end);
        assert_eq!(decode(key).unwrap(), child);
    }
}

pub(crate) fn subtree_range(path: &Path, mut start: Vec<u8>) -> (Vec<u8>, Vec<u8>) {
    let separator = encode(Path::new(std::path::MAIN_SEPARATOR_STR));
    if !path.has_root() || !start.ends_with(&separator) {
        start.extend(separator);
    }
    let mut end = start.clone();
    *end.last_mut().expect("the directory separator is present") += 1;
    (start, end)
}

pub(crate) fn path_text(text: &str) -> std::borrow::Cow<'_, str> {
    #[cfg(windows)]
    {
        let text = text.replace('\\', "/");
        if let Some(unc) = text.strip_prefix("//?/UNC/") {
            return format!("//{unc}").into();
        }
        if let Some(disk_path) = text.strip_prefix("//?/") {
            return disk_path.to_owned().into();
        }
        text.into()
    }
    #[cfg(not(windows))]
    {
        text.into()
    }
}

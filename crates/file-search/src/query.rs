use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::{Error, paths};

/// Maximum number of rows returned by one query.
pub const MAX_RESULTS: usize = 1_000;
const MAX_INPUT_BYTES: usize = 1_024;

/// A regular file or directory. Links and special filesystem nodes are omitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
}

/// Extension-based file groups; classification does not read file contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCategory {
    /// Common raster and vector image formats.
    Images,
    /// Text, office documents, and PDFs.
    Documents,
    /// Common audio and video formats.
    Media,
    /// Compressed archives.
    Archives,
}

impl FileCategory {
    /// Category names accepted by frontends.
    pub const ALL: [Self; 4] = [Self::Images, Self::Documents, Self::Media, Self::Archives];

    /// Lowercase category name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Images => "images",
            Self::Documents => "documents",
            Self::Media => "media",
            Self::Archives => "archives",
        }
    }

    fn predicate(self) -> &'static str {
        match self {
            Self::Images => {
                "extension IN ('png','jpg','jpeg','gif','webp','bmp','ico','svg','avif','heic','tif','tiff')"
            }
            Self::Documents => {
                "extension IN ('txt','md','pdf','doc','docx','odt','rtf','csv','xls','xlsx','ods','ppt','pptx','odp','epub')"
            }
            Self::Media => {
                "extension IN ('mp3','aac','flac','ogg','opus','wav','m4a','mp4','mov','avi','mkv','webm','m4v','wmv')"
            }
            Self::Archives => "extension IN ('zip','7z','rar','tar','gz','bz2','xz','zst','tgz')",
        }
    }
}

/// Whole seconds since the Unix epoch, rounded down.
pub fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs().try_into().unwrap_or(i64::MAX),
        Err(error) => {
            let duration = error.duration();
            let seconds = duration
                .as_secs()
                .saturating_add(u64::from(duration.subsec_nanos() != 0));
            -i64::try_from(seconds).unwrap_or(i64::MAX)
        }
    }
}

/// Sort order for direct folder listings, with folders first.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum FolderSort {
    /// Alphabetical filename order.
    #[default]
    Name,
    /// Newest modification date first.
    Modified,
    /// Newest creation date first; unknown dates are sorted last.
    Created,
}

impl FolderSort {
    /// Sort orders supported by the file browser.
    pub const ALL: [Self; 3] = [Self::Name, Self::Modified, Self::Created];

    /// The name of the sort option.
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Modified => "Date Modified",
            Self::Created => "Date Created",
        }
    }
}

/// A case-insensitive query over cached names and full paths.
#[derive(Clone, Debug)]
pub struct FileQuery<'a> {
    /// Whitespace-separated literal terms (AND). If all terms are shorter
    /// than three characters, this acts as a filename prefix.
    pub text: &'a str,
    /// Optional final extension, with or without its leading dot.
    pub extension: Option<&'a str>,
    /// Return only regular files or only directories.
    pub kind: Option<FileKind>,
    /// Optional group of extensions.
    pub category: Option<FileCategory>,
    /// Inclusive lower bound on modification time, in Unix seconds.
    pub modified_since: Option<i64>,
    /// Limit results to direct children of an indexed directory.
    pub folder: Option<&'a Path>,
    /// Order of direct children when a folder is supplied.
    pub folder_sort: FolderSort,
    /// Return recently modified files first when no text is supplied.
    pub recent: bool,
    /// Restrict results to a list of exact native paths.
    pub paths: Option<&'a [PathBuf]>,
    /// Maximum results; clamped to [`MAX_RESULTS`].
    pub limit: usize,
}

impl<'a> FileQuery<'a> {
    /// Creates a name/path query with a 100-result limit.
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            extension: None,
            kind: None,
            category: None,
            modified_since: None,
            folder: None,
            folder_sort: FolderSort::Name,
            recent: false,
            paths: None,
            limit: 100,
        }
    }
}

/// An indexed path, kept in the host's native representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileResult {
    /// Absolute path as recorded by the indexer.
    pub path: PathBuf,
    /// What kind of entry the indexer observed.
    pub kind: FileKind,
}

impl FileResult {
    /// Checks that this path is still an ordinary file or directory of the
    /// indexed kind, without traversing a replaced symlink or reparse point.
    pub fn is_current(&self) -> bool {
        self.metadata().is_some()
    }

    /// Reads metadata without following symlinks or reparse directories.
    pub fn metadata(&self) -> Option<Metadata> {
        let ancestors: Vec<_> = self
            .path
            .ancestors()
            .take_while(|path| path.is_absolute())
            .collect();
        for path in ancestors.into_iter().rev() {
            let meta = path.symlink_metadata().ok()?;
            if paths::is_link(&meta) && !(path == self.path && paths::is_cloud_file(&meta)) {
                return None;
            }
            if path == self.path {
                let same_kind = match self.kind {
                    FileKind::File => meta.is_file(),
                    FileKind::Directory => meta.is_dir(),
                };
                return same_kind.then_some(meta);
            }
            if !meta.is_dir() {
                return None;
            }
        }
        None
    }
}

pub(crate) fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.to_lowercase().nfc().collect()
    }
}

fn folded_path(ctx: &Context<'_>) -> rusqlite::Result<String> {
    let path = paths::decode(ctx.get(0)?)
        .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))?;
    Ok(fold(&paths::path_text(&path.to_string_lossy())))
}

pub(crate) fn install_writer(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "ansa_fold_path",
        1,
        FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS,
        folded_path,
    )
}

pub(crate) fn install_reader(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "ansa_path_matches",
        2,
        FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS,
        |ctx| {
            let path = folded_path(ctx)?;
            let query = ctx.get_raw(1).as_str()?;
            Ok(query.split_whitespace().all(|term| path.contains(term)))
        },
    )
}

pub(crate) fn search(conn: &Connection, query: &FileQuery<'_>) -> Result<Vec<FileResult>, Error> {
    if query.text.len() > MAX_INPUT_BYTES || query.text.contains('\0') {
        return Err(Error::InvalidQuery);
    }
    let extension = query
        .extension
        .map(|ext| ext.strip_prefix('.').unwrap_or(ext));
    if extension
        .is_some_and(|ext| ext.is_empty() || ext.len() > MAX_INPUT_BYTES || ext.contains('\0'))
    {
        return Err(Error::InvalidQuery);
    }
    let extension = extension.map(fold);
    if (query.recent || query.modified_since.is_some() || query.folder.is_some())
        && crate::index::identity(conn)?.1 < 3
    {
        return Err(Error::NeedsRefresh);
    }
    if let Some(folder) = query.folder {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM entries WHERE path = ? AND is_directory = 1)",
            [paths::encode(folder)],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(Error::FolderOutsideIndex(folder.to_owned()));
        }
    }

    let text = fold(&paths::path_text(query.text.trim()));
    let limit = query.limit.min(MAX_RESULTS);
    let mut results = Vec::new();
    if limit == 0 || query.paths.is_some_and(|paths| paths.is_empty()) {
        return Ok(results);
    }

    // Exact and prefix matches come first, straight from a B-tree. Empty text
    // is also handled here, including queries containing only a filter.
    let base = Selection::new(extension.as_deref(), query)?;
    if query.folder.is_some() {
        let order = match query.folder_sort {
            FolderSort::Name => "is_directory DESC, name, id",
            FolderSort::Modified => "is_directory DESC, modified DESC, name, id",
            FolderSort::Created if crate::index::identity(conn)?.1 >= 4 => {
                "is_directory DESC, created DESC, name, id"
            }
            FolderSort::Created => "is_directory DESC, name, id",
        };
        let mut children = base;
        if !text.is_empty() {
            if candidate_grams(&text).is_empty() {
                children.predicate("instr(name, ?) = 1", Value::Text(text));
            } else {
                children
                    .conditions
                    .push("(instr(name, ?) = 1 OR ansa_path_matches(path, ?))".into());
                children
                    .values
                    .extend([Value::Text(text.clone()), Value::Text(text)]);
            }
        }
        children.collect(conn, "entries", order, limit, &mut results)?;
        return Ok(results);
    }
    let mut prefix = base.clone();
    let order = if text.is_empty() && query.recent {
        "modified DESC, id"
    } else {
        "name, id"
    };
    if !text.is_empty() {
        prefix.predicate("name >= ?", Value::Text(text.clone()));
        if let Some(upper) = prefix_end(&text) {
            prefix.predicate("name < ?", Value::Text(upper));
        }
    }
    prefix.collect(conn, "entries", order, limit, &mut results)?;

    let remaining = limit - results.len();
    if remaining == 0 {
        return Ok(results);
    }
    let grams = candidate_grams(&text);
    if grams.is_empty() {
        return Ok(results);
    }
    let mut rest = base;
    let small_filter = if rest.conditions.is_empty() {
        false
    } else {
        match rest.filter_count(conn)? {
            0 => return Ok(results),
            1..=512 => true,
            _ => false,
        }
    };
    rest.predicate("instr(name, ?) != 1", Value::Text(text.clone()));
    rest.predicate("ansa_path_matches(path, ?)", Value::Text(text));
    if small_filter {
        rest.collect(conn, "entries", "name, id", remaining, &mut results)?;
    } else {
        rest.predicate("path_fts MATCH ?", Value::Text(grams.join(" AND ")));
        // Stream candidates in FTS rowid order so a common directory name
        // does not require sorting millions of matches before returning any.
        rest.collect(
            conn,
            "path_fts JOIN entries ON entries.id = path_fts.rowid",
            "path_fts.rowid",
            remaining,
            &mut results,
        )?;
    }
    Ok(results)
}

fn candidate_grams(text: &str) -> Vec<String> {
    // The compact FTS table stores trigram membership without positions. Use
    // a bounded set of trigrams to narrow candidates, then check literal terms
    // against the full native path. Long pasted queries stay within FTS limits.
    let mut grams = BTreeSet::new();
    for term in text.split_whitespace() {
        let mut offsets: Vec<_> = term.char_indices().map(|(offset, _)| offset).collect();
        offsets.push(term.len());
        if let Some(last) = offsets.len().checked_sub(4) {
            for start in [0, last / 2, last] {
                let gram = &term[offsets[start]..offsets[start + 3]];
                grams.insert(gram);
            }
        }
        if grams.len() >= 64 {
            break;
        }
    }
    grams
        .into_iter()
        .map(|gram| format!("\"{}\"", gram.replace('"', "\"\"")))
        .collect()
}

fn prefix_end(prefix: &str) -> Option<String> {
    // SQLite's binary TEXT collation orders UTF-8 in code-point order.
    for (offset, ch) in prefix.char_indices().rev() {
        let next = match ch as u32 {
            0x10ffff => continue,
            0xd7ff => '\u{e000}',
            value => char::from_u32(value + 1).expect("a scalar below Unicode's maximum"),
        };
        let mut result = prefix[..offset].to_owned();
        result.push(next);
        return Some(result);
    }
    None
}

#[derive(Clone)]
struct Selection {
    conditions: Vec<Cow<'static, str>>,
    values: Vec<Value>,
}

impl Selection {
    fn new(extension: Option<&str>, query: &FileQuery<'_>) -> Result<Self, Error> {
        let mut selection = Self {
            conditions: Vec::new(),
            values: Vec::new(),
        };
        if let Some(ext) = extension {
            selection.predicate("extension = ?", Value::Text(ext.to_owned()));
        }
        if let Some(kind) = query.kind {
            selection.predicate(
                "is_directory = ?",
                Value::Integer(i64::from(kind == FileKind::Directory)),
            );
        }
        if let Some(category) = query.category {
            selection.conditions.push(category.predicate().into());
        }
        if let Some(since) = query.modified_since {
            selection.predicate("modified >= ?", Value::Integer(since));
        }
        if let Some(folder) = query.folder {
            selection.predicate("parent = ?", Value::Blob(paths::encode(folder)));
        }
        if query.recent && query.text.trim().is_empty() {
            selection.conditions.push("is_directory = 0".into());
            selection.conditions.push("modified IS NOT NULL".into());
        }
        if let Some(paths) = query.paths {
            if paths.len() > MAX_RESULTS {
                return Err(Error::InvalidQuery);
            }
            let arguments = vec!["?"; paths.len()].join(", ");
            selection
                .conditions
                .push(format!("path IN ({arguments})").into());
            selection.values.extend(
                paths
                    .iter()
                    .map(|path| Value::Blob(crate::paths::encode(path))),
            );
        }
        Ok(selection)
    }

    fn predicate(&mut self, sql: &'static str, value: Value) {
        self.conditions.push(sql.into());
        self.values.push(value);
    }

    fn filter_count(&self, conn: &Connection) -> rusqlite::Result<u64> {
        let sql = format!(
            "SELECT count(*) FROM (SELECT 1 FROM entries WHERE {} LIMIT 513)",
            self.conditions.join(" AND ")
        );
        conn.prepare_cached(&sql)?
            .query_row(params_from_iter(&self.values), |row| row.get(0))
    }

    fn collect(
        mut self,
        conn: &Connection,
        table: &str,
        order: &str,
        limit: usize,
        results: &mut Vec<FileResult>,
    ) -> Result<(), Error> {
        let mut sql = format!("SELECT path, is_directory FROM {table}");
        if !self.conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&self.conditions.join(" AND "));
        }
        sql.push_str(&format!(" ORDER BY {order} LIMIT ?"));
        self.values.push(Value::Integer(limit as i64));
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(self.values))?;
        while let Some(row) = rows.next()? {
            results.push(FileResult {
                path: paths::decode(row.get(0)?)?,
                kind: if row.get(1)? {
                    FileKind::Directory
                } else {
                    FileKind::File
                },
            });
        }
        Ok(())
    }
}

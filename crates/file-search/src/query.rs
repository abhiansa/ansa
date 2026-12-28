use std::collections::BTreeSet;
use std::path::PathBuf;

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};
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
        let ancestors: Vec<_> = self
            .path
            .ancestors()
            .take_while(|path| path.is_absolute())
            .collect();
        for path in ancestors.into_iter().rev() {
            let Ok(meta) = path.symlink_metadata() else {
                return false;
            };
            if paths::is_link(&meta) {
                return false;
            }
            if path == self.path {
                return match self.kind {
                    FileKind::File => meta.is_file(),
                    FileKind::Directory => meta.is_dir(),
                };
            }
            if !meta.is_dir() {
                return false;
            }
        }
        false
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

    let text = fold(&paths::path_text(query.text.trim()));
    let limit = query.limit.min(MAX_RESULTS);
    let mut results = Vec::new();
    if limit == 0 {
        return Ok(results);
    }

    // Exact and prefix matches come first, straight from a B-tree. Empty text
    // is also handled here, including queries containing only a filter.
    let mut prefix = Selection::new(extension.as_deref(), query.kind);
    if !text.is_empty() {
        prefix.predicate("name >= ?", Value::Text(text.clone()));
        if let Some(upper) = prefix_end(&text) {
            prefix.predicate("name < ?", Value::Text(upper));
        }
    }
    prefix.collect(conn, "entries", "name, id", limit, &mut results)?;

    let remaining = limit - results.len();
    if remaining == 0 {
        return Ok(results);
    }
    let grams = candidate_grams(&text);
    if grams.is_empty() {
        return Ok(results);
    }
    let mut rest = Selection::new(extension.as_deref(), query.kind);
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

struct Selection {
    conditions: Vec<&'static str>,
    values: Vec<Value>,
}

impl Selection {
    fn new(extension: Option<&str>, kind: Option<FileKind>) -> Self {
        let mut selection = Self {
            conditions: Vec::new(),
            values: Vec::new(),
        };
        if let Some(ext) = extension {
            selection.predicate("extension = ?", Value::Text(ext.to_owned()));
        }
        if let Some(kind) = kind {
            selection.predicate(
                "is_directory = ?",
                Value::Integer(i64::from(kind == FileKind::Directory)),
            );
        }
        selection
    }

    fn predicate(&mut self, sql: &'static str, value: Value) {
        self.conditions.push(sql);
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

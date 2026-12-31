//! Local filename and path search over explicitly selected roots.
//!
//! [`Indexer`] writes a rebuildable SQLite index. Run [`Indexer::watch`] on a
//! background thread to keep it current; [`FileIndex`] readers use a separate
//! connection and see the last committed snapshot even during a rebuild.
//! Queries do not touch the indexed filesystem. Results may be stale, so a
//! caller should use the exact native path and handle disappearance on use.

#![forbid(unsafe_code)]

mod index;
mod paths;
mod query;
mod watch;

pub use index::{FileIndex, IndexReport, Indexer};
pub use paths::Scope;
pub use query::{
    FileCategory, FileKind, FileQuery, FileResult, FolderSort, MAX_RESULTS, unix_seconds,
};
pub use watch::{WatchReport, WatchUpdate};

use std::fmt;
use std::io;
use std::path::PathBuf;

/// An index, scope, or query operation could not be completed.
#[derive(Debug)]
pub enum Error {
    /// The index has no committed scan yet.
    NotIndexed,
    /// The cache is not a supported Ansa file index.
    IncompatibleIndex,
    /// Additional metadata requires a refresh of an older index.
    NeedsRefresh,
    /// The directory is not present in the current index.
    FolderOutsideIndex(PathBuf),
    /// At least one directory root is required.
    NoRoots,
    /// A requested root or exclusion could not be resolved.
    InvalidPath(PathBuf, io::Error),
    /// A root is not a directory, or is entirely covered by an exclusion.
    InvalidRoot(PathBuf),
    /// Query text or the extension filter exceeds the input bounds.
    InvalidQuery,
    /// An exclusion glob is too large or could not be compiled.
    InvalidPattern(String),
    /// A cancellation request prevented committing a scan.
    Cancelled,
    /// Another indexer committed a new scope while this watcher was running.
    Superseded,
    /// Filesystem operation on the cache failed.
    Io(io::Error),
    /// SQLite could not complete an index operation.
    Database(rusqlite::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotIndexed => write!(fmt, "no file index yet; run `ansa files index <root>`"),
            Self::IncompatibleIndex => write!(fmt, "unsupported file index; rebuild its cache"),
            Self::NeedsRefresh => write!(
                fmt,
                "refresh the file index to enable browsing and date filters"
            ),
            Self::FolderOutsideIndex(path) => {
                write!(fmt, "folder is not indexed: {}", path.display())
            }
            Self::NoRoots => write!(fmt, "select at least one directory to index"),
            Self::InvalidPath(path, error) => write!(fmt, "{}: {error}", path.display()),
            Self::InvalidRoot(path) => write!(fmt, "invalid index root: {}", path.display()),
            Self::InvalidQuery => write!(fmt, "file search query or extension filter is invalid"),
            Self::InvalidPattern(reason) => write!(fmt, "invalid ignore pattern: {reason}"),
            Self::Cancelled => write!(fmt, "file indexing cancelled"),
            Self::Superseded => write!(fmt, "another process replaced the file index scope"),
            Self::Io(error) => write!(fmt, "file index I/O: {error}"),
            Self::Database(error) => write!(fmt, "file index database: {error}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

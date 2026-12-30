use std::collections::HashSet;
use std::fs::{self, Metadata, ReadDir};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Statement, Transaction, TransactionBehavior, params};

use crate::Error;
use crate::paths::{self, CACHE_DIRECTORY, DATABASE_FILE, MAX_DEPTH, Scope};
use crate::query::{self, FileQuery, FileResult, fold};

const APPLICATION_ID: i64 = 0x4146_494c; // AFIL
const VERSION: i64 = 4;

const ADD_BROWSE_COLUMNS: &str = "
    ALTER TABLE entries ADD COLUMN parent BLOB;
    ALTER TABLE entries ADD COLUMN modified INTEGER;
    CREATE INDEX entries_by_parent ON entries(parent, is_directory DESC, name);
    CREATE INDEX entries_by_modified ON entries(is_directory, modified DESC, id);";

const SCHEMA: &str = "
    CREATE TABLE state (generation INTEGER NOT NULL, include_hidden INTEGER NOT NULL);
    INSERT INTO state VALUES (0, 1);
    CREATE TABLE scope (is_root INTEGER NOT NULL, path BLOB NOT NULL);
    CREATE TABLE ignore_patterns (pattern TEXT PRIMARY KEY);
    CREATE TABLE entries (
        id INTEGER PRIMARY KEY,
        path BLOB NOT NULL UNIQUE,
        name TEXT NOT NULL,
        extension TEXT NOT NULL,
        is_directory INTEGER NOT NULL,
        parent BLOB,
        modified INTEGER,
        created INTEGER
    );
    CREATE INDEX entries_by_name ON entries(name);
    CREATE INDEX entries_by_extension ON entries(extension, name);
    CREATE INDEX entries_by_kind ON entries(is_directory, name);
    CREATE INDEX entries_by_parent ON entries(parent, is_directory DESC, name);
    CREATE INDEX entries_by_modified ON entries(is_directory, modified DESC, id);
    CREATE VIRTUAL TABLE path_fts USING fts5(
        search_path, content='', contentless_delete=1, detail=none,
        tokenize='trigram case_sensitive 1'
    );
    CREATE TRIGGER entries_insert AFTER INSERT ON entries BEGIN
        INSERT INTO path_fts(rowid, search_path) VALUES (new.id, ansa_fold_path(new.path));
    END;
    CREATE TRIGGER entries_delete AFTER DELETE ON entries BEGIN
        DELETE FROM path_fts WHERE rowid = old.id;
    END;";

/// Counts from a committed full scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexReport {
    /// Unique indexed files and directories.
    pub indexed: u64,
    /// Indexed directories; the remaining entries are regular files.
    pub directories: u64,
    /// Allocated size of the index database, excluding its transient WAL.
    pub bytes: u64,
    /// Filesystem errors encountered during enumeration, including access denials.
    pub skipped: u64,
}

/// Read-only connection to a committed file search index.
#[derive(Debug)]
pub struct FileIndex(Connection);

impl FileIndex {
    /// Opens the existing index under `data_dir/file-search` read-only.
    pub fn open(data_dir: &Path) -> Result<Self, Error> {
        let db = data_dir.join(CACHE_DIRECTORY).join(DATABASE_FILE);
        if !db.try_exists()? {
            return Err(Error::NotIndexed);
        }
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        check_version(&conn)?;
        if generation(&conn)? == 0 {
            return Err(Error::NotIndexed);
        }
        query::install_reader(&conn)?;
        Ok(Self(conn))
    }

    /// Searches a consistent snapshot without scanning or opening indexed files.
    pub fn search(&self, query: &FileQuery<'_>) -> Result<Vec<FileResult>, Error> {
        let snapshot = self.0.unchecked_transaction()?;
        query::search(&snapshot, query)
    }

    /// Returns the configured directory roots from the requested snapshot.
    pub fn roots_at(&self, revision: i64) -> Result<Vec<FileResult>, Error> {
        let snapshot = self.0.unchecked_transaction()?;
        if revision == 0 || revision != generation(&snapshot)? {
            return Err(Error::Superseded);
        }
        let mut stmt = snapshot.prepare(
            "SELECT scope.path FROM scope JOIN entries ON entries.path = scope.path
             WHERE scope.is_root = 1 AND entries.is_directory = 1 ORDER BY scope.path",
        )?;
        let mut rows = stmt.query([])?;
        let mut roots = Vec::new();
        while let Some(row) = rows.next()? {
            roots.push(FileResult {
                path: paths::decode(row.get(0)?)?,
                kind: crate::FileKind::Directory,
            });
        }
        Ok(roots)
    }

    /// Searches only if the same scope is still committed. Useful for hosts
    /// that have applied a specific policy alongside a separate index writer.
    pub fn search_at(
        &self,
        revision: i64,
        query: &FileQuery<'_>,
    ) -> Result<Vec<FileResult>, Error> {
        let snapshot = self.0.unchecked_transaction()?;
        if revision == 0 || revision != generation(&snapshot)? {
            return Err(Error::Superseded);
        }
        query::search(&snapshot, query)
    }
}

/// Writer for a single profile's rebuildable file-search index.
#[derive(Debug)]
pub struct Indexer {
    conn: Connection,
    cache_dir: PathBuf,
}

impl Indexer {
    /// Creates or opens the cache under `data_dir/file-search`.
    pub fn open(data_dir: &Path) -> Result<Self, Error> {
        let cache_dir = data_dir.join(CACHE_DIRECTORY);
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&cache_dir)?;
        let cache_dir = cache_dir.canonicalize()?;
        let mut conn = Connection::open(cache_dir.join(DATABASE_FILE))?;
        query::install_writer(&conn)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match identity(&tx)? {
            (0, 0) => {
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "application_id", APPLICATION_ID)?;
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            (APPLICATION_ID, version @ (1..=3)) => {
                if version == 1 {
                    tx.execute_batch(
                        "ALTER TABLE state ADD COLUMN include_hidden INTEGER NOT NULL DEFAULT 1;
                         CREATE TABLE ignore_patterns (pattern TEXT PRIMARY KEY);",
                    )?;
                }
                if version < 3 {
                    tx.execute_batch(ADD_BROWSE_COLUMNS)?;
                }
                tx.execute_batch("ALTER TABLE entries ADD COLUMN created INTEGER;")?;
                tx.pragma_update(None, "user_version", VERSION)?;
            }
            (APPLICATION_ID, VERSION) => (),
            _ => return Err(Error::IncompatibleIndex),
        }
        tx.commit()?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch("CREATE TEMP TABLE seen (id INTEGER PRIMARY KEY)")?;
        Ok(Self { conn, cache_dir })
    }

    /// Atomically replaces the indexed scope and refreshes its index. A
    /// cancelled or failed scan leaves the previous committed snapshot intact.
    pub fn rebuild(&mut self, scope: &Scope, cancel: &AtomicBool) -> Result<IndexReport, Error> {
        let effective_scope = self.effective_scope(scope)?;
        self.full_scan(&effective_scope, Some(scope), None, cancel)
            .map(|(report, _)| report)
    }

    pub(crate) fn saved_scope(&self) -> Result<(Scope, i64), Error> {
        let tx = self.conn.unchecked_transaction()?;
        let epoch = generation(&tx)?;
        if epoch == 0 {
            return Err(Error::NotIndexed);
        }
        let mut roots = Vec::new();
        let mut exclusions = Vec::new();
        let include_hidden =
            tx.query_row("SELECT include_hidden FROM state", [], |row| row.get(0))?;
        let mut stmt = tx.prepare("SELECT is_root, path FROM scope ORDER BY path")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let path = paths::decode(row.get(1)?)?;
            if row.get(0)? {
                roots.push(path);
            } else {
                exclusions.push(path);
            }
        }
        let mut patterns = tx.prepare("SELECT pattern FROM ignore_patterns")?;
        let patterns = patterns
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok((
            Scope::from_saved(roots, exclusions, include_hidden, patterns)?,
            epoch,
        ))
    }

    pub(crate) fn effective_scope(&self, scope: &Scope) -> Result<Scope, Error> {
        let mut scope = scope.clone();
        if let Some(root) = scope
            .roots
            .iter()
            .find(|root| root.starts_with(&self.cache_dir))
        {
            return Err(Error::InvalidRoot(root.clone()));
        }
        scope.exclusions.push(self.cache_dir.clone());
        Ok(scope)
    }

    pub(crate) fn full_scan(
        &mut self,
        effective_scope: &Scope,
        new_scope: Option<&Scope>,
        epoch: Option<i64>,
        cancel: &AtomicBool,
    ) -> Result<(IndexReport, i64), Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = generation(&tx)?;
        if epoch.is_some_and(|expected| expected != current) {
            return Err(Error::Superseded);
        }
        let first_scan = current == 0;
        let mut scan = Scan::new(&tx, cancel, !first_scan)?;
        for root in &effective_scope.roots {
            scan.tree(effective_scope, root, root)?;
        }
        let skipped = scan.skipped;
        drop(scan);
        if !first_scan {
            tx.execute_batch(
                "DELETE FROM entries WHERE id NOT IN (SELECT id FROM seen); DELETE FROM seen;",
            )?;
        }
        let indexed = tx.query_row("SELECT count(*) FROM entries", [], |row| row.get(0))?;
        let directories = tx.query_row(
            "SELECT count(*) FROM entries WHERE is_directory = 1",
            [],
            |row| row.get(0),
        )?;
        let page_count: u64 = tx.pragma_query_value(None, "page_count", |row| row.get(0))?;
        let page_size: u64 = tx.pragma_query_value(None, "page_size", |row| row.get(0))?;

        if let Some(scope) = new_scope {
            store_scope(&tx, scope)?;
        }
        let epoch = generation(&tx)?;
        check_cancel(cancel)?;
        tx.commit()?;
        Ok((
            IndexReport {
                indexed,
                directories,
                bytes: page_count * page_size,
                skipped,
            },
            epoch,
        ))
    }

    pub(crate) fn reconcile(
        &mut self,
        scope: &Scope,
        epoch: i64,
        paths: &HashSet<PathBuf>,
        cancel: &AtomicBool,
    ) -> Result<(), Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if generation(&tx)? != epoch {
            return Err(Error::Superseded);
        }
        let mut scan = Scan::new(&tx, cancel, true)?;
        let mut cleanup = tx.prepare_cached(
            "DELETE FROM entries WHERE (path = ?1 OR (path >= ?2 AND path < ?3))
             AND id NOT IN (SELECT id FROM seen)",
        )?;
        for path in paths {
            if path
                .ancestors()
                .skip(1)
                .any(|ancestor| paths.contains(ancestor))
            {
                continue;
            }
            if let Some(root) = scope.containing_root(path) {
                scan.tree(scope, root, path)?;
            }
            // An explicit mount root below an affected parent is scanned
            // separately because traversal does not cross volume boundaries.
            for root in scope
                .roots
                .iter()
                .filter(|root| *root != path && root.starts_with(path))
            {
                scan.tree(scope, root, root)?;
            }
            let key = paths::encode(path);
            let (start, end) = paths::subtree_range(path, key.clone());
            cleanup.execute(params![key, start, end])?;
            tx.execute("DELETE FROM seen", [])?;
        }
        drop((scan, cleanup));
        check_cancel(cancel)?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn identity(conn: &Connection) -> Result<(i64, i64), Error> {
    Ok((
        conn.pragma_query_value(None, "application_id", |row| row.get(0))?,
        conn.pragma_query_value(None, "user_version", |row| row.get(0))?,
    ))
}

fn check_version(conn: &Connection) -> Result<(), Error> {
    if matches!(identity(conn)?, (APPLICATION_ID, 1..=VERSION)) {
        Ok(())
    } else {
        Err(Error::IncompatibleIndex)
    }
}

fn generation(conn: &Connection) -> Result<i64, Error> {
    Ok(conn.query_row("SELECT generation FROM state", [], |row| row.get(0))?)
}

fn store_scope(tx: &Transaction<'_>, scope: &Scope) -> Result<(), Error> {
    tx.execute_batch("DELETE FROM scope; DELETE FROM ignore_patterns;")?;
    tx.execute(
        "UPDATE state SET generation = generation + 1, include_hidden = ?",
        [scope.include_hidden],
    )?;
    let mut insert = tx.prepare("INSERT INTO scope (is_root, path) VALUES (?, ?)")?;
    for (is_root, paths) in [(true, &scope.roots), (false, &scope.exclusions)] {
        for path in paths {
            insert.execute(params![is_root, paths::encode(path)])?;
        }
    }
    let mut insert = tx.prepare("INSERT INTO ignore_patterns VALUES (?)")?;
    for pattern in &scope.patterns {
        insert.execute([pattern])?;
    }
    Ok(())
}

pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

struct Scan<'a> {
    insert: Statement<'a>,
    seen: Option<Statement<'a>>,
    cancel: &'a AtomicBool,
    visited: usize,
    skipped: u64,
}

impl<'a> Scan<'a> {
    fn new(
        tx: &'a Transaction<'_>,
        cancel: &'a AtomicBool,
        track_seen: bool,
    ) -> Result<Self, Error> {
        check_cancel(cancel)?;
        Ok(Self {
            insert: tx.prepare(
                "INSERT INTO entries(path, name, extension, is_directory, parent, modified, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(path) DO UPDATE SET
                     is_directory = excluded.is_directory, extension = excluded.extension,
                     parent = excluded.parent, modified = excluded.modified, created = excluded.created
                 WHERE entries.is_directory != excluded.is_directory
                    OR entries.parent IS NOT excluded.parent
                    OR entries.modified IS NOT excluded.modified
                    OR entries.created IS NOT excluded.created",
            )?,
            seen: track_seen
                .then(|| {
                    tx.prepare("INSERT OR IGNORE INTO seen SELECT id FROM entries WHERE path = ?")
                })
                .transpose()?,
            cancel,
            visited: 0,
            skipped: 0,
        })
    }

    fn tree(&mut self, scope: &Scope, root: &Path, start: &Path) -> Result<(), Error> {
        let depth = start
            .strip_prefix(root)
            .expect("start is within root")
            .components()
            .count();
        if depth > MAX_DEPTH || scope.excludes(start) {
            return Ok(());
        }
        if start
            .ancestors()
            .take(depth)
            .any(|path| scope.ignores(root, path))
        {
            return Ok(());
        }
        let Some((volume, target)) = self.filesystem(
            paths::checked_target(root, start, scope.include_hidden),
            start == root,
        ) else {
            return Ok(());
        };
        #[cfg(windows)]
        if start != root
            && !paths::is_cloud_file(&target)
            && start.canonicalize().is_ok_and(|actual| {
                paths::path_text(&actual.to_string_lossy())
                    != paths::path_text(&start.to_string_lossy())
            })
        {
            // After a case-only rename the old spelling may still resolve.
            // Keep its row deleted; the new spelling arrives as a separate path.
            return Ok(());
        }
        self.record(start, &target)?;
        let mut dirs = Vec::<(usize, ReadDir)>::new();
        if target.is_dir()
            && depth < MAX_DEPTH
            && let Some(dir) = self.filesystem(fs::read_dir(start), true)
        {
            dirs.push((depth + 1, dir));
        }
        while let Some((depth, entries)) = dirs.last_mut() {
            check_cancel(self.cancel)?;
            let depth = *depth;
            let Some(entry) = entries.next() else {
                dirs.pop();
                continue;
            };
            let Some(entry) = self.filesystem(entry, true) else {
                continue;
            };
            let path = entry.path();
            if scope.roots.len() > 1 && scope.roots.binary_search(&path).is_ok() {
                // A nested scope uses its own relative glob paths and volume.
                continue;
            }
            if scope.excludes(&path)
                || scope.ignores(root, &path)
                || (!scope.include_hidden && paths::is_dotfile(&path))
            {
                continue;
            }
            let Some(kind) = self.filesystem(entry.file_type(), false) else {
                continue;
            };
            if !(kind.is_dir() || kind.is_file()) {
                continue;
            }
            let Some(meta) = self.filesystem(entry.metadata(), false) else {
                continue;
            };
            if (paths::is_link(&meta) && !paths::is_cloud_file(&meta))
                || (meta.is_dir() && !paths::same_volume(&volume, &meta))
                || (!scope.include_hidden && paths::is_hidden(&meta))
            {
                continue;
            }
            self.record(&path, &meta)?;
            if meta.is_dir()
                && depth < MAX_DEPTH
                && let Some(dir) = self.filesystem(fs::read_dir(&path), false)
            {
                dirs.push((depth + 1, dir));
            }
        }
        check_cancel(self.cancel)
    }

    fn record(&mut self, path: &Path, meta: &Metadata) -> Result<(), Error> {
        let kind = meta.file_type();
        if !(kind.is_dir() || kind.is_file()) {
            return Ok(());
        }
        let name = fold(
            &path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy(),
        );
        let extension = path
            .extension()
            .filter(|_| kind.is_file())
            .map(|ext| fold(&ext.to_string_lossy()))
            .unwrap_or_default();
        let key = paths::encode(path);
        self.insert.execute(params![
            key,
            name,
            extension,
            kind.is_dir(),
            path.parent().map(paths::encode),
            meta.modified().ok().map(query::unix_seconds),
            meta.created().ok().map(query::unix_seconds)
        ])?;
        if let Some(seen) = &mut self.seen {
            seen.execute([key])?;
        }
        self.visited += 1;
        if self.visited.is_multiple_of(4_096) {
            // Give foreground IO a chance to run during a large crawl.
            thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    fn filesystem<T>(&mut self, result: io::Result<T>, count_missing: bool) -> Option<T> {
        result
            .inspect_err(|error| {
                if count_missing || error.kind() != io::ErrorKind::NotFound {
                    self.skipped += 1;
                }
            })
            .ok()
    }
}

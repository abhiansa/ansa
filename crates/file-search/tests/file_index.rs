use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use ansa_file_search::{
    Error, FileCategory, FileIndex, FileKind, FileQuery, FolderSort, Indexer, Scope, WatchUpdate,
};

fn names(index: &FileIndex, text: &str) -> Vec<String> {
    index
        .search(&FileQuery::new(text))
        .unwrap()
        .into_iter()
        .map(|result| {
            result
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn scope(root: &Path) -> Scope {
    Scope::new(&[root.to_owned()], &[]).unwrap()
}

#[test]
fn browsing_and_filters_apply_before_the_result_limit() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    for (file, seconds) in [
        (root.join("a-old.txt"), 1_000_000),
        (root.join("b-new.png"), 1_500_000),
        (root.join("c-new.txt"), 1_400_000),
        (nested.join("newest.txt"), 1_600_000),
    ] {
        fs::File::create(file)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    Indexer::open(profile.path())
        .unwrap()
        .rebuild(&scope(&root), &AtomicBool::new(false))
        .unwrap();
    let index = FileIndex::open(profile.path()).unwrap();
    let hits = index
        .search(&FileQuery {
            folder: Some(&root),
            category: Some(FileCategory::Documents),
            modified_since: Some(1_300_000),
            extension: Some(".TXT"),
            limit: 1,
            ..FileQuery::new("")
        })
        .unwrap();
    assert_eq!(hits[0].path, root.join("c-new.txt"));
    let newest_docs = index
        .search(&FileQuery {
            folder: Some(&root),
            folder_sort: FolderSort::Modified,
            category: Some(FileCategory::Documents),
            limit: 1,
            ..FileQuery::new("txt")
        })
        .unwrap();
    assert_eq!(newest_docs[0].path, root.join("c-new.txt"));

    let recent = index
        .search(&FileQuery {
            recent: true,
            limit: 2,
            ..FileQuery::new("")
        })
        .unwrap();
    assert_eq!(recent[0].path, nested.join("newest.txt"));
    assert_eq!(recent[1].path, root.join("b-new.png"));
    assert!(matches!(
        index.search(&FileQuery {
            folder: Some(profile.path()),
            ..FileQuery::new("")
        }),
        Err(Error::FolderOutsideIndex(_)),
    ));
}

#[test]
fn an_existing_browse_index_can_be_read_and_upgraded_for_creation_sort() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let scope = scope(root.path());
    fs::write(root.path().join("keep.txt"), []).unwrap();
    let cancel = AtomicBool::new(false);
    Indexer::open(profile.path())
        .unwrap()
        .rebuild(&scope, &cancel)
        .unwrap();
    let database = profile.path().join("file-search").join("index.sqlite");
    let legacy = rusqlite::Connection::open(&database).unwrap();
    legacy
        .execute_batch("ALTER TABLE entries DROP COLUMN created; PRAGMA user_version = 3;")
        .unwrap();
    drop(legacy);
    let query = FileQuery {
        folder: Some(&scope.roots()[0]),
        folder_sort: FolderSort::Created,
        ..FileQuery::new("")
    };
    let previous = FileIndex::open(profile.path())
        .unwrap()
        .search(&query)
        .unwrap();
    assert_eq!(previous.len(), 1);
    Indexer::open(profile.path())
        .unwrap()
        .rebuild(&scope, &cancel)
        .unwrap();
    assert_eq!(
        FileIndex::open(profile.path())
            .unwrap()
            .search(&query)
            .unwrap(),
        previous
    );
}

#[test]
fn persistent_name_and_path_search_obeys_scope_and_filters() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("library");
    let work = root.join("work");
    let personal = root.join("personal");
    let excluded = root.join("excluded");
    for dir in [&work, &personal, &excluded] {
        fs::create_dir_all(dir).unwrap();
    }
    // The cache is itself inside the selected root, and must never index itself.
    let profile = &root;
    for file in [
        work.join("Café 预算.txt"),
        work.join("Report.md"),
        personal.join("report.txt"),
        personal.join("vendor-report.txt"),
        excluded.join("ignored.txt"),
    ] {
        fs::write(file, []).unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, work.join("loop")).unwrap();
        std::os::unix::fs::symlink(&excluded, work.join("outside")).unwrap();
    }
    let scope = Scope::new(&[root.clone(), work], &[excluded]).unwrap();
    assert!(matches!(FileIndex::open(profile), Err(Error::NotIndexed)));
    let report = Indexer::open(profile)
        .unwrap()
        .rebuild(&scope, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(report.indexed, 7);
    assert_eq!(report.skipped, 0);

    let index = FileIndex::open(profile).unwrap();
    assert_eq!(names(&index, "CAFE\u{301} 预算"), ["Café 预算.txt"]);
    assert_eq!(names(&index, "personal/report"), ["report.txt"]);
    #[cfg(windows)]
    assert_eq!(names(&index, r"personal\report"), ["report.txt"]);
    assert_eq!(names(&index, "re"), ["Report.md", "report.txt"]);
    assert_eq!(
        names(&index, "report"),
        ["Report.md", "report.txt", "vendor-report.txt"]
    );
    assert!(names(&index, "ignored").is_empty());
    assert!(names(&index, "index.sqlite").is_empty());
    assert!(names(&index, r#"report " OR"#).is_empty());

    let hits = index
        .search(&FileQuery {
            text: "report",
            extension: Some(".TXT"),
            kind: Some(FileKind::File),
            limit: 1,
            ..FileQuery::new("report")
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].path,
        personal.canonicalize().unwrap().join("report.txt")
    );
    let dirs = index
        .search(&FileQuery {
            kind: Some(FileKind::Directory),
            ..FileQuery::new("")
        })
        .unwrap();
    assert_eq!(dirs.len(), 3);
}

#[test]
fn cancelled_rebuild_keeps_previous_snapshot_and_a_new_scope_removes_old_rows() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    fs::write(old.path().join("original.txt"), []).unwrap();
    fs::write(new.path().join("replacement.txt"), []).unwrap();
    let mut writer = Indexer::open(profile.path()).unwrap();
    let cancel = AtomicBool::new(false);
    writer.rebuild(&scope(old.path()), &cancel).unwrap();
    let reader = FileIndex::open(profile.path()).unwrap();
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        writer.rebuild(&scope(new.path()), &cancel),
        Err(Error::Cancelled)
    ));
    assert_eq!(names(&reader, "original"), ["original.txt"]);
    cancel.store(false, Ordering::Relaxed);
    writer.rebuild(&scope(new.path()), &cancel).unwrap();
    assert!(names(&reader, "original").is_empty());
    assert_eq!(names(&reader, "replacement"), ["replacement.txt"]);
}

#[test]
fn live_scans_keep_the_same_hidden_and_glob_policy_and_validate_the_scope_revision() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let hidden = root.path().join(".hidden");
    let ignored = root.path().join("workspace").join("node_modules");
    fs::create_dir_all(&hidden).unwrap();
    fs::create_dir_all(&ignored).unwrap();
    fs::write(hidden.join("secret-hidden.txt"), []).unwrap();
    fs::write(ignored.join("ignored-before.txt"), []).unwrap();
    let scope = Scope::configured(&[root.path().to_owned()], &[], false)
        .unwrap()
        .with_ignore_patterns(&["*.tmp".into(), "**/node_modules/**".into()])
        .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = Arc::clone(&cancel);
    let (ready, status) = mpsc::channel();
    let profile_path = profile.path().to_owned();
    let worker = thread::spawn(move || {
        Indexer::open(&profile_path).unwrap().watch_updates(
            Some(&scope),
            &thread_cancel,
            |update| {
                if let WatchUpdate::Scanned(revision, _) = update {
                    let _ = ready.send(revision);
                }
            },
        )
    });
    let revision = status.recv_timeout(Duration::from_secs(10)).unwrap();
    let index = FileIndex::open(profile.path()).unwrap();
    fs::write(ignored.join("ignored-live.txt"), []).unwrap();
    fs::write(root.path().join("ignored-live.tmp"), []).unwrap();
    fs::write(root.path().join("visible-live.txt"), []).unwrap();
    let live = wait_for(&index, "visible-live", true);
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(worker.join().unwrap(), Err(Error::Cancelled)));
    live.unwrap();
    assert!(names(&index, "ignored").is_empty());
    assert!(names(&index, "secret-hidden").is_empty());
    assert_eq!(
        index
            .search_at(revision, &FileQuery::new("visible-live"))
            .unwrap()
            .len(),
        1
    );

    Indexer::open(profile.path())
        .unwrap()
        .rebuild(&self::scope(root.path()), &AtomicBool::new(false))
        .unwrap();
    assert!(matches!(
        index.search_at(revision, &FileQuery::new("ignored")),
        Err(Error::Superseded)
    ));
}

// APFS rejects non-UTF-8 filenames with EILSEQ, so exercise arbitrary native
// bytes on Linux where the filesystem accepts them.
#[cfg(target_os = "linux")]
#[test]
fn results_retain_non_unicode_native_filenames() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let name = OsString::from_vec(b"native-\xff.txt".to_vec());
    fs::write(root.path().join(&name), []).unwrap();
    Indexer::open(profile.path())
        .unwrap()
        .rebuild(&scope(root.path()), &AtomicBool::new(false))
        .unwrap();
    let hits = FileIndex::open(profile.path())
        .unwrap()
        .search(&FileQuery::new("native"))
        .unwrap();
    assert_eq!(hits[0].path.file_name().unwrap(), name);
}

#[test]
fn native_watch_reconciles_creates_renames_and_directory_deletes() {
    let root = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let mut writer = Indexer::open(profile.path()).unwrap();
    writer
        .rebuild(&scope(root.path()), &AtomicBool::new(false))
        .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = Arc::clone(&cancel);
    let (ready, status) = mpsc::channel();
    let worker = thread::spawn(move || {
        writer.watch(None, &thread_cancel, |report| {
            let _ = ready.send(report);
        })
    });
    let outcome = (|| {
        let report = status.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(report.unwatched_roots, 0);
        let index = FileIndex::open(profile.path()).unwrap();
        let before = root.path().join("before");
        let after = root.path().join("after");
        fs::create_dir(&before).unwrap();
        fs::write(before.join("needle.txt"), []).unwrap();
        wait_for(&index, "before/needle", true)?;

        fs::rename(&before, &after).unwrap();
        wait_for(&index, "before/needle", false)?;
        wait_for(&index, "after/needle", true)?;

        fs::create_dir(&before).unwrap();
        fs::write(before.join("another.txt"), []).unwrap();
        fs::remove_dir_all(&after).unwrap();
        wait_for(&index, "after/needle", false)?;
        wait_for(&index, "before/another", true)
    })();
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(worker.join().unwrap(), Err(Error::Cancelled)));
    outcome.unwrap();
}

fn wait_for(index: &FileIndex, query: &str, expected: bool) -> Result<(), String> {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if names(index, query).is_empty() != expected {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(format!(
        "watch did not reconcile {query:?} (expected match: {expected})"
    ))
}

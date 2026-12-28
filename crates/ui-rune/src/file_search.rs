//! File search is a low-priority, transient launcher provider. Its workers
//! keep filesystem scans and SQLite queries off the launcher event thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ansa_alpha::{DailyDriver, FeatureRecordKind};
use ansa_core::query::{QueryRoute, route_query};
use ansa_domain::{Command, CommandId, CommandKind};
use ansa_file_search::{
    Error, FileIndex, FileQuery, FileResult, Indexer, Scope, WatchReport, WatchUpdate,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Launcher;
use crate::views::launcher::MAX_SEARCH_RESULTS;

pub(crate) const NAMESPACE: &str = "file-search";
const RECORD: &str = "settings";
const KIND: FeatureRecordKind = FeatureRecordKind::FileSearch;
const FILE_SLOTS: usize = 6;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) enabled: bool,
    pub(crate) roots: Vec<PathBuf>,
    pub(crate) exclusions: Vec<PathBuf>,
    pub(crate) patterns: Vec<String>,
    pub(crate) include_hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SearchRequest {
    text: String,
    revision: i64,
    change: u64,
}

struct FileRow {
    command: Command,
    result: FileResult,
}

#[derive(Default)]
pub(crate) struct FileSearch {
    pub(crate) prefs: Preferences,
    pub(crate) stats: Option<WatchReport>,
    pub(crate) settings_error: Option<String>,
    pub(crate) index_error: Option<String>,
    storage_revision: Option<u64>,
    watcher: Option<Arc<AtomicBool>>,
    revision: Option<i64>,
    change: u64,
    searching: bool,
    matches: Option<(SearchRequest, Vec<FileRow>)>,
}

impl Drop for FileSearch {
    fn drop(&mut self) {
        if let Some(watcher) = &self.watcher {
            watcher.store(true, Ordering::Relaxed);
        }
    }
}

impl Launcher {
    pub(crate) fn load_file_search(&mut self) {
        let Some(driver) = &self.driver else { return };
        match load_preferences(driver) {
            Ok((prefs, revision)) => {
                self.files.prefs = prefs;
                self.files.storage_revision = revision;
                self.start_file_watcher();
            }
            Err(error) => self.files.settings_error = Some(error),
        }
    }

    pub(crate) fn update_file_search(&mut self, prefs: Preferences) {
        self.files.settings_error = None;
        if prefs == self.files.prefs {
            return;
        }
        if prefs.patterns != self.files.prefs.patterns
            && let Err(error) = Scope::validate_ignore_patterns(&prefs.patterns)
        {
            self.files.settings_error = Some(error.to_string());
            return;
        }
        let Some(driver) = &self.driver else {
            self.files.settings_error = Some("The Ansa profile is unavailable.".into());
            return;
        };
        match save_preferences(driver, &prefs, self.files.storage_revision) {
            Ok(revision) => {
                self.files.prefs = prefs;
                self.files.storage_revision = Some(revision);
                self.restart_file_watcher();
            }
            Err(error) => self.files.settings_error = Some(error),
        }
    }

    pub(crate) fn restart_file_watcher(&mut self) {
        self.files.matches = None;
        self.files.revision = None;
        self.files.stats = None;
        self.files.index_error = None;
        if let Some(watcher) = &self.files.watcher {
            // Start the replacement when this writer has finished rollback.
            watcher.store(true, Ordering::Relaxed);
        } else {
            self.start_file_watcher();
        }
        self.refresh_provider_results(self.engine.query_token());
    }

    fn start_file_watcher(&mut self) {
        let prefs = self.files.prefs.clone();
        if !prefs.enabled || prefs.roots.is_empty() || self.fixture_run() {
            return;
        }
        let data_dir = self.data_dir.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.files.watcher = Some(Arc::clone(&cancel));
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let run = || {
                let scope =
                    Scope::configured(&prefs.roots, &prefs.exclusions, prefs.include_hidden)?
                        .with_ignore_patterns(&prefs.patterns)?;
                let mut indexer = Indexer::open(&data_dir)?;
                indexer.watch_updates(Some(&scope), &cancel, |event| {
                    let running = Arc::clone(&cancel);
                    handle.update(move |s, _tx| {
                        if !running.load(Ordering::Relaxed) {
                            s.on_file_index_update(event);
                        }
                    });
                })
            };
            let result = run();
            handle.update(move |s, _tx| {
                let restart = cancel.load(Ordering::Relaxed);
                s.files.watcher = None;
                if restart {
                    s.start_file_watcher();
                } else if let Err(error) = result {
                    s.files.index_error = Some(error.to_string());
                    if matches!(error, Error::Superseded) {
                        s.files.revision = None;
                        s.files.matches = None;
                    }
                    s.refresh_provider_results(s.engine.query_token());
                }
            });
        });
    }

    fn on_file_index_update(&mut self, event: WatchUpdate) {
        match event {
            WatchUpdate::Cached(revision) => self.files.revision = Some(revision),
            WatchUpdate::Scanned(revision, stats) => {
                self.files.revision = Some(revision);
                self.files.stats = Some(stats);
            }
            WatchUpdate::Changed => (),
        }
        self.files.change = self.files.change.wrapping_add(1);
        self.queue_file_query();
    }

    fn file_context(&self) -> Option<(&str, i64)> {
        let text = self.engine.query().trim();
        if text.is_empty()
            || !self.visible
            || !self.files.prefs.enabled
            || self.setup.is_some()
            || self.local.mode.is_some()
            || self.form_open()
            || self.emoji_query.is_some()
            || self.ai.quick.open
            || self.query.text.trim() != text
            || !matches!(route_query(text), QueryRoute::Search)
        {
            return None;
        }
        Some((text, self.files.revision?))
    }

    fn queue_file_query(&mut self) {
        if self.files.searching {
            return;
        }
        let Some((text, revision)) = self.file_context() else {
            return;
        };
        let request = SearchRequest {
            text: text.to_owned(),
            revision,
            change: self.files.change,
        };
        if self
            .files
            .matches
            .as_ref()
            .is_some_and(|(previous, _)| previous == &request)
        {
            return;
        }
        self.files.searching = true;
        let data_dir = self.data_dir.clone();
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            // Only one query per launcher is in flight. Edits while it runs
            // coalesce into the newest query when the worker returns.
            std::thread::sleep(Duration::from_millis(20));
            let mut query = FileQuery::new(&request.text);
            query.limit = MAX_SEARCH_RESULTS;
            let results = FileIndex::open(&data_dir)
                .and_then(|index| index.search_at(request.revision, &query));
            handle.update(move |s, _tx| {
                s.files.searching = false;
                if s.file_context().is_some_and(|(text, revision)| {
                    revision == request.revision && text == request.text
                }) {
                    let rows = match results {
                        Ok(results) => results.into_iter().map(file_row).collect(),
                        Err(Error::Superseded) => {
                            s.files.revision = None;
                            s.files.index_error = Some(Error::Superseded.to_string());
                            Vec::new()
                        }
                        Err(_) => Vec::new(),
                    };
                    s.files.matches = Some((request, rows));
                    s.refresh_provider_results(s.engine.query_token());
                } else {
                    s.queue_file_query();
                }
            });
        });
    }

    pub(crate) fn append_file_results(&mut self, commands: &mut Vec<Command>) {
        self.queue_file_query();
        let Some((text, revision)) = self.file_context() else {
            return;
        };
        let Some((previous, rows)) = &self.files.matches else {
            return;
        };
        if previous.text == text && previous.revision == revision {
            append_files(commands, rows);
        }
    }

    pub(crate) fn resume_file_search(&mut self) {
        if self.files.prefs.enabled {
            self.refresh_provider_results(self.engine.query_token());
        }
    }

    pub(crate) fn indexed_file(&self, id: &CommandId) -> Option<&FileResult> {
        if id.namespace() != NAMESPACE {
            return None;
        }
        let (text, revision) = self.file_context()?;
        let (previous, rows) = self.files.matches.as_ref()?;
        if previous.text != text || previous.revision != revision {
            return None;
        }
        rows.iter()
            .find(|row| &row.command.id == id)
            .map(|row| &row.result)
    }

    pub(crate) fn open_indexed_file(&mut self, command: &Command, reveal: bool) {
        let Some(hit) = self.indexed_file(&command.id) else {
            return;
        };
        let Some(path) = hit.path.to_str() else {
            self.status = "The file manager cannot open this path as Unicode.".into();
            return;
        };
        let outcome = if self.demo {
            Ok(())
        } else if !hit.is_current() {
            Err("The indexed item was moved, replaced, or is unavailable.".to_owned())
        } else if reveal {
            ansa_platform_api::reveal_in_file_manager(path)
        } else {
            ansa_platform_api::open_path(path)
        };
        match outcome {
            Ok(()) => {
                self.status = format!("Opened {}", command.title);
                self.dismiss(true);
            }
            Err(error) => self.status = error,
        }
    }
}

fn file_row(result: FileResult) -> FileRow {
    let id = format!(
        "{NAMESPACE}:{:x}",
        Sha256::digest(result.path.as_os_str().as_encoded_bytes())
    );
    let title = result
        .path
        .file_name()
        .unwrap_or(result.path.as_os_str())
        .to_string_lossy();
    let command = Command::new(
        CommandId::parse(&id).expect("file search uses a namespaced digest"),
        title,
        CommandKind::Feature {
            namespace: NAMESPACE.into(),
        },
    )
    .with_subtitle(display_path(&result.path));
    FileRow { command, result }
}

fn append_files(commands: &mut Vec<Command>, rows: &[FileRow]) {
    let reserved = rows.len().min(FILE_SLOTS);
    if reserved == 0 {
        return;
    }
    commands.truncate(MAX_SEARCH_RESULTS - reserved);
    commands.extend(
        rows.iter()
            .take(MAX_SEARCH_RESULTS - commands.len())
            .map(|row| row.command.clone()),
    );
}

pub(crate) fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(disk) = text.strip_prefix(r"\\?\") {
            return disk.into();
        }
    }
    text.into_owned()
}

fn load_preferences(driver: &DailyDriver) -> Result<(Preferences, Option<u64>), String> {
    let record = driver
        .get_feature_record(KIND, RECORD)
        .map_err(|error| error.to_string())?;
    match record {
        None => Ok((Preferences::default(), None)),
        Some(record) => Ok((
            serde_json::from_str(&record.payload_json).map_err(|error| error.to_string())?,
            Some(record.revision),
        )),
    }
}

fn save_preferences(
    driver: &DailyDriver,
    prefs: &Preferences,
    revision: Option<u64>,
) -> Result<u64, String> {
    let payload = serde_json::to_string(prefs).map_err(|error| error.to_string())?;
    let record = match revision {
        Some(revision) => driver.update_feature_record(KIND, RECORD, &payload, revision),
        None => driver.create_feature_record(KIND, RECORD, &payload),
    }
    .map_err(|error| error.to_string())?;
    Ok(record.revision)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Instant;

    use super::*;
    use crate::{app, settings};

    #[test]
    fn launcher_indexes_only_after_opt_in_and_lists_files_below_commands() {
        let profile = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("settings fixture.txt"), []).unwrap();
        std::fs::write(root.path().join("settings ignored.tmp"), []).unwrap();
        let args = app::LaunchArgs {
            data_dir: profile.path().to_owned(),
            data_dir_overridden: false,
            demo: false,
            light: true,
            glass: false,
            startup_smoke: false,
            interaction_smoke: false,
            a11y_fixture: false,
            setup_requested: false,
            fixture_run: true,
        };
        let app = rune::App::new(app::main_spec());
        let handle = app.handle();
        let init = handle.clone();
        let mut runtime = app
            .init(move || Launcher::new(init, args, Arc::new(Mutex::new(None))))
            .headless_runtime((1000.0, 650.0), rune::Env::new(true, 1.25));

        let scope = root.path().to_owned();
        handle.update(move |s, tx| {
            assert!(!s.files.prefs.enabled);
            assert!(!s.data_dir.join("file-search").exists());
            s.setup = None;
            s.local.clipboard_settings.enabled = false;
            s.settings.section = settings::FILE_SEARCH_SECTION_INDEX;
            s.show_settings(tx);
            s.update_file_search(Preferences {
                roots: vec![scope],
                patterns: vec!["*.tmp".to_owned()],
                ..Preferences::default()
            });
            assert!(!s.data_dir.join("file-search").exists());
        });
        runtime.frame(0.0);
        runtime
            .with_window("settings", |window| {
                window.frame(0.0);
                let elements = window.elements();
                for key in [
                    "settings-nav-file-search",
                    "files-enabled",
                    "files-add-scope",
                    "files-pattern-input",
                ] {
                    assert!(
                        elements
                            .iter()
                            .any(|element| element.key.as_deref() == Some(key)),
                        "missing {key}"
                    );
                }
                window.update(|s, tx| {
                    let mut prefs = s.files.prefs.clone();
                    prefs.enabled = true;
                    s.update_file_search(prefs);
                    tx.close_window();
                });
                window.frame(0.0);
            })
            .expect("File Search settings opens");

        handle.update(|s, tx| {
            s.query = rune::TextEdit::new("settings");
            s.on_query_changed(tx);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            runtime.frame(1.0 / 60.0);
            if runtime
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("file-result-heading"))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "file results did not reach the launcher"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        let elements = runtime.elements();
        let width = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect[2]
        };
        assert!((width("list") - width("body-slot")).abs() < 1.0);
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("preview-pane"))
        );

        handle.update(|s, tx| {
            let rows = s.engine.results();
            let (last, commands) = rows.split_last().unwrap();
            assert!(!commands.is_empty());
            assert!(
                commands
                    .iter()
                    .all(|command| command.id.namespace() != NAMESPACE)
            );
            assert_eq!(last.title, "settings fixture.txt");
            let file = last.id.clone();
            s.engine.select_index(commands.len());
            crate::input::toggle_actions(s, tx);
            assert!(
                s.panel
                    .as_ref()
                    .unwrap()
                    .visible_entries()
                    .iter()
                    .any(|entry| entry.id == ansa_core::action_panel::ActionId::RevealFile)
            );
            assert!(s.indexed_file(&file).is_some());
            s.update_file_search(Preferences::default());
            assert!(s.indexed_file(&file).is_none());
            assert!(
                s.engine
                    .results()
                    .iter()
                    .all(|command| command.id.namespace() != NAMESPACE)
            );
            assert_eq!(
                load_preferences(s.driver.as_ref().unwrap()).unwrap().0,
                Preferences::default()
            );
        });
        runtime.frame(1.0 / 60.0);
    }
}

use std::collections::{BTreeMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ansa_alpha::{DailyDriver, FeatureRecordKind};
use ansa_clipboard::ClipboardContent;
use ansa_core::action_panel::{ActionEntry, ActionId};
use ansa_file_search::{
    FileCategory, FileIndex, FileKind, FileQuery, FileResult, FolderSort, MAX_RESULTS, unix_seconds,
};
use ansa_quicklinks::{
    OpenPolicy, Opener, Quicklink, QuicklinkId, StaticOpenerProbe, Template, resolve_target,
};
use rune::{TextEdit, Tx};
use serde::{Deserialize, Serialize};

use crate::Launcher;
use crate::features::{FeatureKind, FeatureMode};
use crate::file_search::display_path;
use crate::views::launcher::MAX_SEARCH_RESULTS;

const PIN_RECORD: &str = "browser-pins";
const HISTORY_RECORD: &str = "browser-history";
const PIN_LIMIT: usize = 200;
const HISTORY_LIMIT: usize = 80;
const TEXT_BYTES: u64 = 8 * 1024;
const IMAGE_BYTES: u64 = 12 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Location {
    #[default]
    Recent,
    Roots,
    Folder(PathBuf),
    Pinned,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TypeFilter {
    #[default]
    Any,
    Files,
    Folders,
    Category(FileCategory),
}

impl TypeFilter {
    pub(crate) const ALL: [Self; 7] = [
        Self::Any,
        Self::Files,
        Self::Folders,
        Self::Category(FileCategory::Images),
        Self::Category(FileCategory::Documents),
        Self::Category(FileCategory::Media),
        Self::Category(FileCategory::Archives),
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Any => "All Types",
            Self::Files => "Files",
            Self::Folders => "Folders",
            Self::Category(FileCategory::Images) => "Images",
            Self::Category(FileCategory::Documents) => "Documents",
            Self::Category(FileCategory::Media) => "Media",
            Self::Category(FileCategory::Archives) => "Archives",
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct FileBrowser {
    pub(crate) location: Location,
    pub(crate) filter: TypeFilter,
    pub(crate) days: u32,
    pub(crate) rows: Vec<FileResult>,
    pub(crate) selected: usize,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    pub(crate) query: String,
    pub(crate) menu: Option<BrowserMenu>,
    pub(crate) menu_query: TextEdit,
    pub(crate) menu_selected: usize,
    pub(crate) showing_used: bool,
    pub(crate) return_search: Option<String>,
    focus: Option<PathBuf>,
    unavailable_pins: HashSet<PathBuf>,
    resolved_folder: Option<PathBuf>,
    roots: Vec<FileResult>,
    complete: Option<BrowserRequest>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserMenu {
    Filters,
    Sort,
}

impl FileBrowser {
    pub(crate) fn set_query(&mut self, query: &str) {
        let query = query.trim();
        if self.query != query {
            self.query = query.to_owned();
            self.focus = None;
            self.invalidate();
        }
    }

    fn invalidate(&mut self) {
        self.rows.clear();
        self.unavailable_pins.clear();
        self.selected = 0;
        self.error = None;
        self.complete = None;
    }

    pub(crate) fn select(&mut self, delta: i32) {
        self.select_index(self.selected.saturating_add_signed(delta as isize));
    }

    pub(crate) fn select_index(&mut self, index: usize) {
        self.focus = None;
        self.selected = index.min(self.rows.len().saturating_sub(1));
    }

    pub(crate) fn selected(&self) -> Option<&FileResult> {
        self.rows.get(self.selected)
    }

    pub(crate) fn typed_path(&self) -> Option<PathBuf> {
        crate::file_search::typed_path(&self.query)
    }

    pub(crate) fn page_start(&self) -> usize {
        self.selected / MAX_SEARCH_RESULTS * MAX_SEARCH_RESULTS
    }

    pub(crate) fn folder(&self) -> Option<&Path> {
        self.resolved_folder.as_deref().or(match &self.location {
            Location::Folder(path) => Some(path.as_path()),
            _ => None,
        })
    }

    pub(crate) fn parent(&self) -> Option<Location> {
        let parent = self.folder()?.parent();
        Some(match parent {
            Some(parent) if self.roots.iter().any(|root| parent.starts_with(&root.path)) => {
                Location::Folder(parent.to_owned())
            }
            _ => Location::Roots,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BrowserRequest {
    revision: (i64, u64),
    location: Location,
    query: String,
    filter: TypeFilter,
    days: u32,
    pins: Vec<Pin>,
    recent: Vec<PathBuf>,
    sort: FolderSort,
    focus: Option<PathBuf>,
}

struct BrowserRows {
    rows: Vec<FileResult>,
    roots: Vec<FileResult>,
    folder: Option<PathBuf>,
    unavailable_pins: HashSet<PathBuf>,
    showing_used: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Pin {
    path: PathBuf,
    directory: bool,
}

impl Pin {
    fn file(&self) -> FileResult {
        FileResult {
            path: self.path.clone(),
            kind: if self.directory {
                FileKind::Directory
            } else {
                FileKind::File
            },
        }
    }
}

impl BrowserRequest {
    fn run(&self, data_dir: &Path) -> Result<BrowserRows, String> {
        let index = FileIndex::open(data_dir).map_err(|error| error.to_string())?;
        let revision = self.revision.0;
        let roots = index
            .roots_at(revision)
            .map_err(|error| error.to_string())?;
        if self.location == Location::Roots && self.query.is_empty() {
            return Ok(BrowserRows {
                rows: roots.clone(),
                roots,
                folder: None,
                unavailable_pins: HashSet::new(),
                showing_used: false,
            });
        }
        let folder = if let Location::Folder(path) = &self.location {
            Some(
                path.canonicalize()
                    .map_err(|error| format!("{}: {error}", display_path(path)))?,
            )
        } else {
            None
        };
        let extension = self.query.strip_prefix('.').filter(|ext| {
            !ext.is_empty() && ext.len() <= 12 && ext.bytes().all(|ch| ch.is_ascii_alphanumeric())
        });
        let mut query = FileQuery::new(if extension.is_some() { "" } else { &self.query });
        query.extension = extension;
        query.folder = folder.as_deref();
        query.folder_sort = self.sort;
        query.recent = self.location == Location::Recent
            && extension.is_none()
            && self.filter != TypeFilter::Folders;
        query.limit = MAX_RESULTS;
        let filter = if self.location == Location::Roots {
            TypeFilter::Folders
        } else {
            self.filter
        };
        match filter {
            TypeFilter::Any => {}
            TypeFilter::Files => query.kind = Some(FileKind::File),
            TypeFilter::Folders => query.kind = Some(FileKind::Directory),
            TypeFilter::Category(category) => query.category = Some(category),
        }
        if self.days != 0 && self.location != Location::Roots {
            query.modified_since =
                Some(unix_seconds(SystemTime::now()) - i64::from(self.days) * 86_400);
        }
        let paths: Vec<_> = self.pins.iter().map(|pin| pin.path.clone()).collect();
        if self.location == Location::Pinned {
            query.paths = Some(&paths);
        }
        let mut showing_used = false;
        let mut rows = match index.search_at(revision, &query) {
            Ok(rows) => rows,
            Err(ansa_file_search::Error::FolderOutsideIndex(_)) if self.focus.is_some() => {
                Vec::new()
            }
            Err(error) => return Err(error.to_string()),
        };
        if query.recent && query.text.is_empty() && !self.recent.is_empty() {
            let used_query = FileQuery {
                paths: Some(&self.recent),
                ..query
            };
            let mut used = index
                .search_at(revision, &used_query)
                .map_err(|error| error.to_string())?;
            used.retain(FileResult::is_current);
            if !used.is_empty() {
                used.sort_by_key(|file| self.recent.iter().position(|path| *path == file.path));
                rows = used;
                showing_used = true;
            }
        }
        if let Some(path) = &self.focus
            && !rows.iter().any(|row| row.path == *path)
        {
            let exact = FileQuery {
                paths: Some(std::slice::from_ref(path)),
                ..FileQuery::new("")
            };
            rows.splice(
                0..0,
                index
                    .search_at(revision, &exact)
                    .map_err(|error| error.to_string())?,
            );
            rows.truncate(MAX_RESULTS);
        }
        let mut unavailable_pins = HashSet::new();
        if self.location == Location::Pinned
            && self.query.is_empty()
            && self.filter == TypeFilter::Any
            && self.days == 0
        {
            let indexed: HashSet<_> = rows.iter().map(|file| file.path.as_path()).collect();
            let missing: Vec<_> = self
                .pins
                .iter()
                .filter(|pin| !indexed.contains(pin.path.as_path()))
                .map(Pin::file)
                .collect();
            unavailable_pins.extend(missing.iter().map(|file| file.path.clone()));
            rows.extend(missing);
        }
        Ok(BrowserRows {
            rows,
            roots,
            folder,
            unavailable_pins,
            showing_used,
        })
    }
}

#[derive(Default)]
pub(crate) struct BrowserServices {
    reading: bool,
    previewing: bool,
    preview: Option<(PreviewKey, FilePreview)>,
    pins: Vec<Pin>,
    pin_revision: Option<u64>,
    pub(crate) pin_error: Option<String>,
    pub(crate) feedback: Option<String>,
    pub(crate) confirm_trash: Option<FileResult>,
    pub(crate) trash_confirm_focused: bool,
    pub(crate) quick_look: bool,
    history: BrowserHistory,
    trashing: bool,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(default)]
struct BrowserHistory {
    sort: FolderSort,
    opened: Vec<PathBuf>,
}

impl BrowserServices {
    pub(crate) fn has_pins(&self) -> bool {
        !self.pins.is_empty()
    }

    pub(crate) fn load_pins(&mut self, driver: &DailyDriver) {
        let loaded = (|| -> Result<_, String> {
            let record = driver
                .get_feature_record(FeatureRecordKind::FileSearch, PIN_RECORD)
                .map_err(|error| error.to_string())?;
            if let Some(record) = record {
                let pins: Vec<Pin> = serde_json::from_str(&record.payload_json)
                    .map_err(|error| error.to_string())?;
                return Ok((pins, Some(record.revision)));
            }
            Ok((Vec::new(), None))
        })();
        match loaded {
            Ok((pins, revision)) => {
                self.pins = pins;
                self.pin_revision = revision;
                self.pin_error = None;
            }
            Err(error) => self.pin_error = Some(error),
        }
    }

    pub(crate) fn load_history(&mut self, driver: &DailyDriver) {
        if let Ok((history, _)) = read_history(driver) {
            self.history = history;
        }
    }

    fn save_history(
        &mut self,
        driver: &DailyDriver,
        edit: impl FnOnce(&mut BrowserHistory),
    ) -> Result<(), String> {
        let (mut history, revision) = read_history(driver)?;
        edit(&mut history);
        let json = serde_json::to_string(&history).map_err(|error| error.to_string())?;
        let kind = FeatureRecordKind::FileSearch;
        match revision {
            Some(revision) => driver.update_feature_record(kind, HISTORY_RECORD, &json, revision),
            None => driver.create_feature_record(kind, HISTORY_RECORD, &json),
        }
        .map_err(|error| error.to_string())?;
        self.history = history;
        Ok(())
    }
}

fn read_history(driver: &DailyDriver) -> Result<(BrowserHistory, Option<u64>), String> {
    let record = driver
        .get_feature_record(FeatureRecordKind::FileSearch, HISTORY_RECORD)
        .map_err(|error| error.to_string())?;
    if let Some(record) = record {
        let history =
            serde_json::from_str(&record.payload_json).map_err(|error| error.to_string())?;
        Ok((history, Some(record.revision)))
    } else {
        Ok((BrowserHistory::default(), None))
    }
}

#[derive(PartialEq, Eq)]
struct PreviewKey {
    file: FileResult,
    revision: (i64, u64),
}

pub(crate) struct FilePreview {
    pub(crate) size: Option<u64>,
    pub(crate) created: Option<SystemTime>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) content: PreviewContent,
}

pub(crate) enum PreviewContent {
    Text(String),
    Image(rune::Pixels),
    Message(&'static str),
}

impl FilePreview {
    fn load(file: &FileResult) -> Self {
        let metadata = file.metadata();
        let size = metadata
            .as_ref()
            .filter(|meta| meta.is_file())
            .map(|meta| meta.len());
        let modified = metadata.as_ref().and_then(|meta| meta.modified().ok());
        let created = metadata.as_ref().and_then(|meta| meta.created().ok());
        let content = match metadata {
            None => PreviewContent::Message("This item was moved or is unavailable."),
            Some(meta) if meta.is_dir() => {
                PreviewContent::Message("Open this folder to browse its contents.")
            }
            Some(_) => preview_content(&file.path, size.unwrap_or_default()),
        };
        Self {
            size,
            created,
            modified,
            content,
        }
    }
}

fn preview_content(path: &Path, size: u64) -> PreviewContent {
    use PreviewContent::Message;
    match ansa_platform_api::file_actions::preview_needs_local_copy(path) {
        Ok(true) => {
            return Message(if cfg!(target_os = "linux") {
                "Preview needs a local copy of this file."
            } else {
                "Cloud-only file. Make it available offline to preview it."
            });
        }
        Ok(false) => {}
        Err(_) => return Message("The file metadata is unavailable."),
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let image =
        image::ImageFormat::from_extension(&extension).filter(|format| format.reading_enabled());
    let text = matches!(
        extension.as_str(),
        "txt"
            | "md"
            | "csv"
            | "tsv"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "log"
            | "ini"
            | "rs"
            | "py"
            | "js"
            | "ts"
            | "css"
            | "html"
            | "sh"
    );
    if image.is_none() && !text {
        return Message("No preview for this format.");
    }
    if image.is_some() && size > IMAGE_BYTES {
        return Message("This image is too large to preview.");
    }
    let limit = if image.is_some() {
        IMAGE_BYTES
    } else {
        TEXT_BYTES
    };
    let mut bytes = match ansa_platform_api::file_actions::read_preview(path, limit + 1) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Message("This file is not available for a local preview."),
        Err(_) => return Message("This file could not be read for preview."),
    };
    let truncated = bytes.len() as u64 > limit;
    if let Some(format) = image {
        if truncated {
            return Message("This image is too large to preview.");
        }
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(72 * 1024 * 1024);
        reader.limits(limits);
        return match reader.decode() {
            Ok(image) => {
                let rgba = image.thumbnail(640, 480).into_rgba8();
                PreviewContent::Image(rune::Pixels::from_rgba(
                    rgba.width(),
                    rgba.height(),
                    rgba.into_raw(),
                ))
            }
            Err(_) => Message("This image could not be decoded for preview."),
        };
    }
    if truncated {
        bytes.truncate(TEXT_BYTES as usize);
    }
    let value = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = match std::str::from_utf8(value) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&value[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return Message("Preview is available for UTF-8 text files."),
    };
    if text.contains('\0') {
        return Message("No preview for this format.");
    }
    let mut output = text.replace('\t', "    ");
    if truncated {
        output.push_str("\n…");
    }
    PreviewContent::Text(output)
}

fn shell_path(path: &Path) -> Result<String, String> {
    let raw = path
        .to_str()
        .ok_or("This action requires a Unicode path.")?;
    let display = display_path(path);
    // Windows shell APIs require Win32 spelling. Ensure normalization does
    // not resolve to a different item (for example, a stripped trailing dot).
    if raw != display
        && !Path::new(&display)
            .canonicalize()
            .is_ok_and(|actual| actual == path)
    {
        return Err("The file manager cannot address this path unambiguously.".into());
    }
    Ok(display)
}

impl Launcher {
    pub(crate) fn file_is_pinned(&self, path: &Path) -> bool {
        self.files.browser.pins.iter().any(|pin| pin.path == path)
    }

    pub(crate) fn file_pin_is_unavailable(&self, path: &Path) -> bool {
        self.browser_mode()
            .is_some_and(|mode| mode.unavailable_pins.contains(path))
    }

    pub(crate) fn browser_mode(&self) -> Option<&FileBrowser> {
        match self.local.mode.as_ref()? {
            FeatureMode::Files(mode) => Some(mode),
            _ => None,
        }
    }

    pub(crate) fn browser_mode_mut(&mut self) -> Option<&mut FileBrowser> {
        match self.local.mode.as_mut()? {
            FeatureMode::Files(mode) => Some(mode),
            _ => None,
        }
    }

    pub(crate) fn go_to_files(&mut self, location: Location, tx: &mut Tx) {
        if self.browser_mode().is_none() {
            let origin = self.query.text.clone();
            self.enter_feature(FeatureKind::Files, "", tx);
            if !origin.is_empty()
                && let Some(mode) = self.browser_mode_mut()
            {
                mode.return_search = Some(origin);
            }
        }
        let Some(mode) = self.browser_mode_mut() else {
            return;
        };
        mode.location = location;
        mode.resolved_folder = None;
        mode.focus = None;
        mode.menu = None;
        mode.query.clear();
        mode.invalidate();
        self.feature_edit = TextEdit::new("");
        self.files.browser.feedback = None;
        tx.focus("feature-search", false);
        self.refresh_file_browser();
        self.sync_window_height(tx);
        tx.animated();
    }

    pub(crate) fn filter_files(&mut self, filter: TypeFilter, days: u32, tx: &mut Tx) {
        if let Some(mode) = self.browser_mode_mut() {
            mode.menu = None;
            if mode.location == Location::Roots {
                mode.location = Location::Recent;
            }
            mode.filter = filter;
            mode.days = days;
            mode.focus = None;
            mode.invalidate();
        }
        self.refresh_file_browser();
        tx.focus("feature-search", false);
        self.sync_window_height(tx);
        tx.animated();
    }

    pub(crate) fn folder_sort(&self) -> FolderSort {
        self.files.browser.history.sort
    }

    pub(crate) fn toggle_files_menu(&mut self, menu: BrowserMenu, tx: &mut Tx) -> bool {
        let Some(mode) = self.browser_mode_mut() else {
            return false;
        };
        if menu == BrowserMenu::Sort && mode.folder().is_none() {
            return false;
        }
        if mode.menu == Some(menu) {
            mode.menu = None;
            tx.focus("feature-search", false);
        } else {
            self.panel = None;
            let mode = self.browser_mode_mut().expect("browser is open");
            mode.menu = Some(menu);
            mode.menu_query = TextEdit::new("");
            mode.menu_selected = 0;
            tx.focus("files-menu-search", false);
        }
        tx.animated();
        true
    }

    pub(crate) fn set_folder_sort(&mut self, sort: FolderSort, tx: &mut Tx) {
        if let Some(mode) = self.browser_mode_mut() {
            mode.menu = None;
            mode.focus = mode.selected().map(|file| file.path.clone());
        }
        if let Some(driver) = &self.driver
            && let Err(error) = self
                .files
                .browser
                .save_history(driver, |history| history.sort = sort)
        {
            self.files.browser.history.sort = sort;
            self.file_feedback(format!("Sort preference could not be saved: {error}"));
        } else {
            self.files.browser.history.sort = sort;
        }
        self.refresh_file_browser();
        tx.focus("feature-search", false);
        tx.animated();
    }

    fn remember_open_file(&mut self, file: &FileResult) {
        if let Some(driver) = &self.driver
            && file.kind == FileKind::File
            && file.path.to_str().is_some()
        {
            let path = file.path.clone();
            let _ = self.files.browser.save_history(driver, |history| {
                history.opened.retain(|entry| entry != &path);
                history.opened.insert(0, path);
                history.opened.truncate(HISTORY_LIMIT);
            });
        }
    }

    pub(crate) fn file_page(&mut self, delta: i32, tx: &mut Tx) {
        if let Some(mode) = self.browser_mode() {
            let next = mode
                .page_start()
                .saturating_add_signed(delta as isize * MAX_SEARCH_RESULTS as isize);
            if next < mode.rows.len() {
                self.select_feature_row(next);
                tx.scroll_into_view_in("list", format!("file-row-{next}"));
            }
            tx.focus("feature-search", false);
        }
    }

    pub(crate) fn refresh_file_browser(&mut self) {
        let Some(revision) = self.browser_revision() else {
            if let Some(mode) = self.browser_mode_mut() {
                mode.invalidate();
                mode.loading = false;
            }
            return;
        };
        let Some(mode) = self.browser_mode() else {
            return;
        };
        if mode.typed_path().is_some() {
            self.browser_mode_mut()
                .expect("file browser is open")
                .loading = false;
            return;
        }
        let request = BrowserRequest {
            revision,
            location: mode.location.clone(),
            query: mode.query.clone(),
            filter: mode.filter,
            days: mode.days,
            sort: self.folder_sort(),
            focus: mode.focus.clone(),
            recent: if mode.location == Location::Recent && mode.query.is_empty() {
                self.files.browser.history.opened.clone()
            } else {
                Vec::new()
            },
            pins: if mode.location == Location::Pinned {
                self.files.browser.pins.clone()
            } else {
                Vec::new()
            },
        };
        if mode.complete.as_ref() == Some(&request) {
            return;
        }
        self.browser_mode_mut()
            .expect("file browser is open")
            .loading = true;
        if self.files.browser.reading {
            return;
        }
        self.files.browser.reading = true;
        let data_dir = self.data_dir.clone();
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let results = request.run(&data_dir);
            handle.update(move |s, tx| {
                s.files.browser.reading = false;
                let revision = s.browser_revision();
                let pins_ready =
                    request.location != Location::Pinned || request.pins == s.files.browser.pins;
                let sort = s.folder_sort();
                if let Some(mode) = s.browser_mode_mut()
                    && revision == Some(request.revision)
                    && mode.location == request.location
                    && mode.query == request.query
                    && mode.filter == request.filter
                    && mode.days == request.days
                    && mode.focus == request.focus
                    && sort == request.sort
                    && pins_ready
                {
                    mode.loading = false;
                    mode.complete = Some(request);
                    match results {
                        Ok(results) => {
                            let selected_path = mode
                                .focus
                                .as_ref()
                                .or_else(|| mode.selected().map(|file| &file.path));
                            let selected = selected_path.and_then(|path| {
                                results.rows.iter().position(|file| file.path == *path)
                            });
                            mode.rows = results.rows;
                            mode.unavailable_pins = results.unavailable_pins;
                            mode.selected = selected.unwrap_or(0);
                            mode.roots = results.roots;
                            mode.resolved_folder = results.folder;
                            mode.showing_used = results.showing_used;
                            mode.error = None;
                            if selected.is_some() {
                                tx.scroll_into_view_in(
                                    "list",
                                    format!("file-row-{}", mode.selected),
                                );
                            }
                        }
                        Err(error) => {
                            mode.rows.clear();
                            mode.unavailable_pins.clear();
                            mode.selected = 0;
                            mode.error = Some(error);
                        }
                    }
                }
                s.refresh_file_browser();
                s.refresh_file_preview();
                s.sync_window_height(tx);
                tx.animated();
            });
        });
    }

    pub(crate) fn selected_file(&self) -> Option<&FileResult> {
        if !self.visible {
            return None;
        }
        if let Some(mode) = self.browser_mode() {
            return mode.selected();
        }
        if self.calculator.selected && self.calculator.card_visible(&self.query.text) {
            return None;
        }
        self.indexed_file(&self.engine.selected()?.id)
    }

    pub(crate) fn refresh_file_preview(&mut self) {
        if self.files.browser.previewing {
            return;
        }
        let Some(file) = self.selected_file() else {
            self.files.browser.preview = None;
            return;
        };
        if (self.local.mode.is_none() && !self.files.browser.quick_look)
            || self.selected_file_is_direct()
            || self.file_pin_is_unavailable(&file.path)
        {
            self.files.browser.preview = None;
            return;
        }
        let Some(revision) = self.browser_revision() else {
            return;
        };
        let key = PreviewKey {
            file: file.clone(),
            revision,
        };
        if self
            .files
            .browser
            .preview
            .as_ref()
            .is_some_and(|(current, _)| *current == key)
        {
            return;
        }
        self.files.browser.previewing = true;
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let preview = FilePreview::load(&key.file);
            handle.update(move |s, _tx| {
                s.files.browser.previewing = false;
                if s.selected_file() == Some(&key.file)
                    && s.browser_revision() == Some(key.revision)
                {
                    s.files.browser.preview = Some((key, preview));
                }
                s.refresh_file_preview();
            });
        });
    }

    pub(crate) fn current_file_preview(&self, file: &FileResult) -> Option<&FilePreview> {
        let (key, preview) = self.files.browser.preview.as_ref()?;
        (key.file == *file && self.browser_revision() == Some(key.revision)).then_some(preview)
    }

    pub(crate) fn activate_file_row(&mut self, tx: &mut Tx) {
        if let Some(path) = self.browser_mode().and_then(FileBrowser::typed_path) {
            self.go_to_files(Location::Folder(path), tx);
        } else if let Some(file) = self.selected_file().cloned() {
            if self.file_pin_is_unavailable(&file.path) {
                self.file_feedback(
                    "This pin is outside the current index or is unavailable.".into(),
                );
            } else if file.kind == FileKind::Directory {
                self.go_to_files(Location::Folder(file.path), tx);
            } else {
                self.run_file_action(file, ActionId::OpenFile, tx);
            }
        }
    }

    pub(crate) fn toggle_file_quick_look(&mut self, tx: &mut Tx) -> bool {
        if !self.files.browser.quick_look
            && (self
                .selected_file()
                .is_none_or(|file| self.file_pin_is_unavailable(&file.path))
                || self.selected_file_is_direct())
        {
            return false;
        }
        self.files.browser.quick_look = !self.files.browser.quick_look;
        if self.files.browser.quick_look {
            self.refresh_file_preview();
            tx.focus("file-preview-close", false);
        } else {
            tx.focus(
                if self.browser_mode().is_some() {
                    "feature-search"
                } else {
                    "search"
                },
                false,
            );
        }
        self.sync_window_height(tx);
        tx.animated();
        true
    }

    pub(crate) fn file_browser_up(&mut self, tx: &mut Tx) -> bool {
        let Some(parent) = self.browser_mode().and_then(FileBrowser::parent) else {
            return false;
        };
        self.go_to_files(parent, tx);
        true
    }

    pub(crate) fn file_actions(&self, file: &FileResult) -> Vec<ActionEntry> {
        let pinned = self.file_is_pinned(&file.path);
        if self.selected_file_is_direct() {
            return vec![
                ActionEntry::new(ActionId::OpenFileLocation, "Open in File Manager"),
                ActionEntry::new(ActionId::CopyFilePath, "Copy Path"),
                ActionEntry::new(ActionId::CopyFileName, "Copy Name"),
                ActionEntry::new(ActionId::SaveFileQuicklink, "Save as Quicklink"),
            ];
        }
        if self.file_pin_is_unavailable(&file.path) {
            return vec![
                ActionEntry::new(ActionId::ToggleFilePin, "Unpin"),
                ActionEntry::new(ActionId::CopyFilePath, "Copy Path"),
            ];
        }
        let mut actions = vec![
            ActionEntry::new(ActionId::OpenFile, "Open"),
            ActionEntry::new(ActionId::QuickLookFile, "Quick Look").with_shortcut("Ctrl+Y"),
            ActionEntry::new(
                ActionId::BrowseFileFolder,
                if file.kind == FileKind::Directory {
                    "Browse Folder"
                } else {
                    "Browse Containing Folder"
                },
            ),
            ActionEntry::new(ActionId::RevealFile, "Reveal in File Manager"),
            ActionEntry::new(ActionId::CopyFilePath, "Copy Path"),
            ActionEntry::new(ActionId::CopyFileName, "Copy Name"),
            ActionEntry::new(ActionId::SaveFileQuicklink, "Save as Quicklink"),
            ActionEntry::new(
                ActionId::ToggleFilePin,
                if pinned { "Unpin" } else { "Pin" },
            ),
        ];
        if self.browser_mode().is_none() {
            actions.insert(
                1,
                ActionEntry::new(ActionId::ShowFileDetails, "Show Details in File Search"),
            );
        }
        if cfg!(any(windows, target_os = "macos")) {
            actions.push(ActionEntry::new(ActionId::ShareFile, "Share…"));
        } else if cfg!(target_os = "linux") && file.kind == FileKind::File {
            actions.push(ActionEntry::new(ActionId::ShareFile, "Share via Email…"));
        }
        actions.push(ActionEntry::new(ActionId::PasteAsFile, "Paste as File"));
        if cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            actions.push(ActionEntry::new(ActionId::TrashFile, "Move to Trash…"));
        }
        actions
    }

    pub(crate) fn run_file_action(&mut self, file: FileResult, action: ActionId, tx: &mut Tx) {
        self.files.browser.feedback = None;
        if let Err(error) = self.try_file_action(&file, action, tx) {
            self.file_feedback(error);
        }
        if self.visible {
            self.sync_window_height(tx);
        }
    }

    fn try_file_action(
        &mut self,
        file: &FileResult,
        action: ActionId,
        tx: &mut Tx,
    ) -> Result<(), String> {
        if action == ActionId::QuickLookFile {
            self.toggle_file_quick_look(tx);
            return Ok(());
        }
        if action == ActionId::ShowFileDetails {
            let folder = file.path.parent().unwrap_or(&file.path).to_owned();
            self.go_to_files(Location::Folder(folder), tx);
            if let Some(mode) = self.browser_mode_mut() {
                mode.focus = Some(file.path.clone());
            }
            self.refresh_file_browser();
            return Ok(());
        }
        if action == ActionId::BrowseFileFolder {
            let result = if file.kind == FileKind::Directory {
                Some(file.path.as_path())
            } else {
                file.path.parent()
            };
            if let Some(folder) = result {
                self.go_to_files(Location::Folder(folder.to_owned()), tx);
            }
            return Ok(());
        }
        if action == ActionId::ToggleFilePin {
            return self.toggle_file_pin(file);
        }
        if action == ActionId::CopyFilePath {
            if file.path.to_str().is_none() {
                return Err("This path cannot be copied as Unicode text.".into());
            }
            self.copy_text(&display_path(&file.path))?;
            self.file_feedback("Copied path".into());
            return Ok(());
        }
        if action == ActionId::CopyFileName {
            let name = file
                .path
                .file_name()
                .unwrap_or(file.path.as_os_str())
                .to_str()
                .ok_or("This name cannot be copied as Unicode text.")?;
            self.copy_text(name)?;
            self.file_feedback("Copied name".into());
            return Ok(());
        }
        if self.demo {
            self.file_feedback("File actions are disabled in demo mode.".into());
            return Ok(());
        }
        if !file.is_current() {
            return Err("This item was moved, replaced, or is unavailable.".into());
        }
        let path = shell_path(&file.path)?;
        match action {
            ActionId::SaveFileQuicklink => self.save_file_quicklink(file, &path)?,
            ActionId::OpenFile | ActionId::RevealFile | ActionId::OpenFileLocation => {
                if action == ActionId::OpenFile
                    || (action == ActionId::OpenFileLocation && file.kind == FileKind::Directory)
                {
                    ansa_platform_api::open_path(&path)?;
                    if action == ActionId::OpenFile {
                        self.remember_open_file(file);
                    }
                } else {
                    ansa_platform_api::reveal_in_file_manager(&path)?;
                }
                self.dismiss(true);
            }
            ActionId::PasteAsFile => self.paste_file(path)?,
            ActionId::ShareFile => self.share_file(&path, file.kind == FileKind::Directory)?,
            ActionId::TrashFile if !self.files.browser.trashing => {
                self.files.browser.confirm_trash = Some(file.clone());
                self.files.browser.trash_confirm_focused = false;
                tx.focus("file-trash-cancel", false);
            }
            ActionId::TrashFile => return Err("An item is already being moved to Trash.".into()),
            _ => return Err("This file action is unavailable.".into()),
        }
        Ok(())
    }

    fn save_file_quicklink(&mut self, file: &FileResult, path: &str) -> Result<(), String> {
        let driver = self
            .driver
            .as_mut()
            .ok_or("The Ansa profile is unavailable.")?;
        driver
            .reload_quicklinks()
            .map_err(|error| error.to_string())?;
        if let Some(warning) = driver.quicklink_warning() {
            return Err(warning.to_owned());
        }

        let path_id = crate::file_search::file_id(Path::new(path));
        let id = QuicklinkId::from_creation_id(&format!("saved-file-{}", path_id.local()))
            .map_err(|error| error.to_string())?;
        if driver.quicklinks().get(&id).is_some() {
            self.file_feedback("This item is already saved as a Quicklink.".into());
            return Ok(());
        }

        let source = path.replace('{', "{{").replace('}', "}}");
        let template = Template::parse(&source, Vec::new()).map_err(|error| error.to_string())?;
        let title: String = super::views::files::file_name(file)
            .trim()
            .chars()
            .take(ansa_quicklinks::MAX_TITLE_CHARS)
            .collect();
        let policy = OpenPolicy::with_local_paths();
        let opener = if resolve_target(path, Opener::DefaultApp, policy).is_ok()
            && (file.kind == FileKind::Directory
                || Path::new(path)
                    .extension()
                    .is_some_and(|extension| !extension.is_empty()))
        {
            Opener::DefaultApp
        } else {
            Opener::FileManager
        };
        let candidate = Quicklink::new(id, title, template).with_opener(opener);
        let preview = driver
            .preview_quicklink(
                &candidate,
                &BTreeMap::new(),
                policy,
                // Saving does not open the target; the native handler is
                // checked when the Quicklink is used.
                &StaticOpenerProbe::all_available(),
            )
            .map_err(|error| error.to_string())?;
        driver
            .commit_quicklink(&preview)
            .map_err(|error| error.to_string())?;
        let load =
            crate::daily::compose_catalog(driver, &self.native_entries).map_err(|error| {
                format!("Quicklink saved, but the launcher catalog could not refresh: {error}")
            })?;
        self.catalog_skipped = load.skipped;
        self.catalog_warning = load.warning;
        self.replace_catalog(load.commands);
        self.rebuild_feature_providers();
        self.resync_search();
        self.file_feedback("Saved as Quicklink".into());
        Ok(())
    }

    fn toggle_file_pin(&mut self, file: &FileResult) -> Result<(), String> {
        let driver = self
            .driver
            .as_ref()
            .ok_or("The Ansa profile is unavailable.")?;
        let store = &mut self.files.browser;
        store.load_pins(driver);
        if let Some(error) = &store.pin_error {
            return Err(format!("Could not load pins: {error}"));
        }
        let mut pins = store.pins.clone();
        let pinned = if let Some(index) = pins.iter().position(|pin| pin.path == file.path) {
            pins.remove(index);
            false
        } else {
            if pins.len() >= PIN_LIMIT {
                return Err(format!(
                    "Unpin an item before adding more than {PIN_LIMIT} pins."
                ));
            }
            pins.push(Pin {
                path: file.path.clone(),
                directory: file.kind == FileKind::Directory,
            });
            true
        };
        let payload = serde_json::to_string(&pins).map_err(|error| error.to_string())?;
        let kind = FeatureRecordKind::FileSearch;
        let record = match store.pin_revision {
            Some(revision) => driver.update_feature_record(kind, PIN_RECORD, &payload, revision),
            None => driver.create_feature_record(kind, PIN_RECORD, &payload),
        }
        .map_err(|error| format!("Could not save pins: {error}"))?;
        store.pins = pins;
        store.pin_revision = Some(record.revision);
        self.file_feedback(if pinned { "Pinned" } else { "Unpinned" }.into());
        self.refresh_file_browser();
        Ok(())
    }

    fn paste_file(&mut self, path: String) -> Result<(), String> {
        let content = ClipboardContent::FileList(vec![path]);
        self.expect_clipboard_replay(&content);
        let outcome = self.run_clipboard_content_insertion(
            &content,
            self.local.insertion_target.clone(),
            true,
        )?;
        let message = crate::features::format_insertion_outcome(&outcome, "File");
        if matches!(
            outcome,
            ansa_clipboard::InsertionOutcome::Inserted { .. }
                | ansa_clipboard::InsertionOutcome::Unverified { .. }
        ) {
            self.dismiss(false);
        }
        self.file_feedback(message);
        Ok(())
    }

    fn share_file(&mut self, path: &str, directory: bool) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        {
            let path = path.to_owned();
            let handle = self.handle.clone();
            std::thread::spawn(move || {
                let result = ansa_platform_api::file_actions::share(&path, directory, None);
                handle.update(move |s, _tx| {
                    s.file_feedback(
                        result
                            .err()
                            .unwrap_or_else(|| "Opened email composer".into()),
                    );
                });
            });
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let window = self
                .main_window
                .lock()
                .map_err(|error| error.to_string())?
                .clone()
                .ok_or("The launcher window is unavailable.")?;
            window
                .with_raw_handle(|handle| {
                    ansa_platform_api::file_actions::share(path, directory, Some(handle))
                })
                .map_err(|error| error.to_string())?
        }
    }

    pub(crate) fn finish_file_trash(&mut self, confirm: bool, tx: &mut Tx) {
        let file = self.files.browser.confirm_trash.take();
        tx.focus(
            if self.browser_mode().is_some() {
                "feature-search"
            } else {
                "search"
            },
            false,
        );
        let Some(file) = file.filter(|_| confirm && !self.files.browser.trashing) else {
            return;
        };
        self.files.browser.trashing = true;
        self.file_feedback("Moving item to Trash…".into());
        let handle = self.handle.clone();
        let roots = self.files.prefs.roots.clone();
        std::thread::spawn(move || {
            let run = || {
                if !file.is_current() {
                    return Err("This item was moved, replaced, or is unavailable.".into());
                }
                if roots.iter().any(|root| {
                    root.canonicalize()
                        .is_ok_and(|root| root.starts_with(&file.path))
                }) {
                    return Err(
                        "Remove this folder from File Search settings before moving it to Trash."
                            .into(),
                    );
                }
                let path = shell_path(&file.path)?;
                ansa_platform_api::file_actions::trash(&path)
            };
            let result = run();
            handle.update(move |s, _tx| {
                s.files.browser.trashing = false;
                s.file_feedback(result.err().unwrap_or_else(|| "Moved to Trash".into()));
                s.files.browser.preview = None;
                s.refresh_file_preview();
            });
        });
    }

    fn file_feedback(&mut self, message: String) {
        self.status = message.clone();
        self.files.browser.feedback = Some(message);
    }
}

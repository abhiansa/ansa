//! Read-only disk usage snapshots backed by dua's parallel filesystem walker.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Instant;

use dua_core::{Metadata, Options, Order};

pub(crate) const PAGE_SIZE: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Apps,
    Developer,
    Photos,
    Videos,
    Documents,
    Audio,
    Other,
    Caches,
    Trash,
}

impl Category {
    pub(crate) const ALL: [Self; 9] = [
        Self::Apps,
        Self::Developer,
        Self::Photos,
        Self::Videos,
        Self::Documents,
        Self::Audio,
        Self::Other,
        Self::Caches,
        Self::Trash,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Apps => "Apps",
            Self::Developer => "Developer",
            Self::Photos => "Photos",
            Self::Videos => "Videos",
            Self::Documents => "Documents",
            Self::Audio => "Music & audio",
            Self::Other => "Other",
            Self::Caches => "Caches",
            Self::Trash => "Trash",
        }
    }

    fn directory(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "$recycle.bin" | ".trash" | ".trashes" | "trash" => Some(Self::Trash),
            "cache" | "caches" | ".cache" | "__pycache__" => Some(Self::Caches),
            ".git" | ".venv" | "node_modules" | "deriveddata" => Some(Self::Developer),
            "applications" | "program files" | "program files (x86)" => Some(Self::Apps),
            _ if name.starts_with(".trash-") => Some(Self::Trash),
            _ if name.ends_with(".app") => Some(Self::Apps),
            _ => None,
        }
    }

    fn file(name: &std::ffi::OsStr) -> Self {
        let ext = Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "heic"
            | "heif" | "avif" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "psd" => {
                Self::Photos
            }
            "mp4" | "m4v" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "mpg" | "mpeg" | "flv"
            | "mts" | "3gp" => Self::Videos,
            "mp3" | "wav" | "flac" | "aac" | "ogg" | "oga" | "m4a" | "opus" | "aiff" | "wma"
            | "alac" | "midi" => Self::Audio,
            "pdf" | "doc" | "docx" | "md" | "txt" | "rtf" | "odt" | "xls" | "xlsx" | "ods"
            | "csv" | "ppt" | "pptx" | "odp" | "epub" | "pages" | "numbers" | "key" => {
                Self::Documents
            }
            "exe" | "msi" | "msix" | "appimage" | "dmg" | "pkg" | "deb" | "rpm" | "apk" => {
                Self::Apps
            }
            "rs" | "c" | "cpp" | "h" | "hpp" | "cs" | "go" | "py" | "rb" | "swift" | "kt"
            | "java" | "js" | "jsx" | "ts" | "tsx" | "css" | "html" | "sh" | "ps1" | "toml"
            | "json" | "yaml" | "yml" => Self::Developer,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Usage {
    pub(crate) bytes: u64,
    pub(crate) files: u64,
}

impl Usage {
    fn add(&mut self, other: Self) {
        self.bytes += other.bytes;
        self.files += other.files;
    }
}

#[derive(Debug)]
pub(crate) struct File {
    pub(crate) name: OsString,
    pub(crate) bytes: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Directory {
    pub(crate) name: OsString,
    pub(crate) parent: usize,
    pub(crate) folders: Vec<usize>,
    pub(crate) files: Vec<File>,
    pub(crate) types: [Usage; Category::ALL.len()],
    pub(crate) total: Usage,
    pub(crate) direct_bytes: u64,
}

#[derive(Debug)]
pub(crate) struct Snapshot {
    pub(crate) directories: Vec<Directory>,
    pub(crate) skipped: u64,
}

#[derive(Debug, Default)]
struct Progress {
    cancelled: AtomicBool,
    files: AtomicU64,
    bytes: AtomicU64,
    types: [AtomicU64; Category::ALL.len()],
}

#[derive(Debug)]
struct Scan {
    progress: Arc<Progress>,
    result: Receiver<Result<Snapshot, String>>,
}

impl Scan {
    fn start(root: PathBuf) -> std::io::Result<Self> {
        let progress = Arc::new(Progress::default());
        let worker_progress = Arc::clone(&progress);
        let (sender, result) = mpsc::channel();
        thread::Builder::new()
            .name("ansa-disk-usage".into())
            .spawn(move || {
                let snapshot = scan_directory(&root, &worker_progress);
                if !worker_progress.cancelled.load(Relaxed) {
                    let _ = sender.send(snapshot);
                }
            })?;
        Ok(Self { progress, result })
    }

    fn progress(&self) -> Usage {
        Usage {
            files: self.progress.files.load(Relaxed),
            bytes: self.progress.bytes.load(Relaxed),
        }
    }

    fn types(&self) -> [u64; 9] {
        std::array::from_fn(|index| self.progress.types[index].load(Relaxed))
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Relaxed);
    }
}

fn scan_directory(root: &Path, progress: &Progress) -> Result<Snapshot, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let root_metadata = std::fs::metadata(&root).map_err(|error| error.to_string())?;
    if !root_metadata.is_dir() {
        return Err("Choose a drive or folder to scan.".into());
    }
    #[cfg(unix)]
    let root_device = {
        use std::os::unix::fs::MetadataExt;
        root_metadata.dev()
    };
    let mut walk = dua_core::walk(
        &root,
        4,
        Order::ParentFirst,
        Options::default(),
        move |entry| {
            #[cfg(unix)]
            {
                #[cfg(not(target_os = "macos"))]
                use std::os::unix::fs::MetadataExt;
                entry.metadata.as_ref().is_some_and(|metadata| {
                    metadata
                        .as_ref()
                        .is_ok_and(|metadata| metadata.dev() == root_device)
                })
            }
            #[cfg(not(unix))]
            {
                let _ = entry;
                true
            }
        },
    );
    let mut snapshot = Snapshot {
        directories: Vec::new(),
        skipped: 0,
    };
    let mut by_walk_id = Vec::new();
    let mut directory_categories = Vec::new();
    let mut hard_links = HashSet::new();
    let mut scanned = Usage::default();
    let mut scanned_types = [0; Category::ALL.len()];
    while let Some(result) = walk.next_cancellable(&progress.cancelled) {
        let entry = match result {
            Ok(entry) => entry,
            Err(error) if error.path() == Some(root.as_path()) => return Err(error.to_string()),
            Err(_) => {
                snapshot.skipped += 1;
                continue;
            }
        };
        if entry.file_type.is_symlink() {
            continue;
        }
        let Some(Ok(metadata)) = entry.metadata else {
            if entry.depth == 0 {
                return Err("The folder’s metadata could not be read.".into());
            }
            snapshot.skipped += 1;
            continue;
        };
        #[cfg(unix)]
        {
            #[cfg(not(target_os = "macos"))]
            use std::os::unix::fs::MetadataExt;
            if metadata.dev() != root_device {
                snapshot.skipped += 1;
                continue;
            }
        }
        let directories = &mut snapshot.directories;
        // ParentFirst publishes a directory before scheduling any of its descendants.
        let parent = entry
            .parent_directory_id
            .map_or(0, |id| by_walk_id[id.index()]);
        if let Some(id) = entry.directory_id {
            let index = directories.len();
            if id.index() >= by_walk_id.len() {
                by_walk_id.resize(id.index() + 1, 0);
            }
            by_walk_id[id.index()] = index;
            let inherited = directory_categories.get(parent).copied().flatten();
            directory_categories.push(
                inherited.or_else(|| Category::directory(&entry.file_name.to_string_lossy())),
            );
            directories.push(Directory {
                name: entry.file_name,
                parent,
                ..Directory::default()
            });
            if index != 0 {
                directories[parent].folders.push(index);
            }
        } else if entry.file_type.is_file() {
            let directory = &mut directories[parent];
            let bytes = if hard_link_id(&metadata).is_some_and(|id| !hard_links.insert(id)) {
                0
            } else {
                allocated_bytes(&metadata)
            };
            let category =
                directory_categories[parent].unwrap_or_else(|| Category::file(&entry.file_name));
            let usage = Usage { bytes, files: 1 };
            directory.types[category as usize].add(usage);
            directory.total.add(usage);
            directory.direct_bytes += bytes;
            directory.files.push(File {
                name: entry.file_name,
                bytes,
            });
            scanned.add(usage);
            scanned_types[category as usize] += bytes;
            if scanned.files.is_multiple_of(256) {
                progress.files.store(scanned.files, Relaxed);
                progress.bytes.store(scanned.bytes, Relaxed);
                for (counter, bytes) in progress.types.iter().zip(scanned_types) {
                    counter.store(bytes, Relaxed);
                }
            }
        }
    }
    let directories = &mut snapshot.directories;
    for index in (0..directories.len()).rev() {
        if progress.cancelled.load(Relaxed) {
            return Err("Scan stopped.".into());
        }
        let (ancestors, current) = directories.split_at_mut(index);
        let (directory, descendants) = current.split_first_mut().expect("current directory");
        directory
            .files
            .sort_unstable_by(|a, b| (Reverse(a.bytes), &a.name).cmp(&(Reverse(b.bytes), &b.name)));
        directory.folders.sort_unstable_by(|&a, &b| {
            let a = &descendants[a - index - 1];
            let b = &descendants[b - index - 1];
            (Reverse(a.total.bytes), &a.name).cmp(&(Reverse(b.total.bytes), &b.name))
        });
        if index != 0 {
            let parent = &mut ancestors[directory.parent];
            parent.total.add(directory.total);
            for (usage, child) in parent.types.iter_mut().zip(directory.types) {
                usage.add(child);
            }
        }
    }
    if directories.is_empty() {
        return Err("The selected folder could not be read.".into());
    }
    Ok(snapshot)
}

fn allocated_bytes(metadata: &Metadata) -> u64 {
    #[cfg(any(windows, target_os = "macos"))]
    {
        metadata.allocated_size()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.blocks().saturating_mul(512)
    }
}

fn hard_link_id(metadata: &Metadata) -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        metadata.hard_link_id()
    }
    #[cfg(unix)]
    {
        #[cfg(not(target_os = "macos"))]
        use std::os::unix::fs::MetadataExt;
        (metadata.nlink() > 1).then(|| (metadata.dev(), metadata.ino()))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DiskView {
    #[default]
    Types,
    Folders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiskRow {
    Category(Category),
    Folder(usize),
    File(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiskHighlight {
    pub(crate) row: Option<DiskRow>,
    pub(crate) color: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiskHoverSource {
    Chart,
    Legend,
}

#[derive(Debug, Default)]
pub(crate) struct DiskMotion {
    hover: Option<(DiskHighlight, DiskHoverSource)>,
    previous_highlight: Option<DiskHighlight>,
    previous_strength: f32,
    incoming_strength: f32,
    hover_from: [f32; 10],
    hover_started: Option<Instant>,
    reveal_started: Option<Instant>,
}

impl DiskMotion {
    const HOVER_SECONDS: f32 = 0.20;
    const REVEAL_SECONDS: f32 = 0.62;

    pub(crate) fn hover(
        &mut self,
        highlight: DiskHighlight,
        source: DiskHoverSource,
        inside: bool,
    ) -> bool {
        let target = (highlight, source);
        if inside == (self.hover == Some(target)) {
            return false;
        }
        self.hover_from = self.hover_weights(false);
        self.incoming_strength = self.row_weight(highlight, false);
        self.previous_highlight = self.highlight().or(self.previous_highlight);
        self.previous_strength = self
            .previous_highlight
            .map_or(0.0, |spot| self.row_weight(spot, false));
        self.hover = inside.then_some(target);
        self.hover_started = Some(Instant::now());
        true
    }

    pub(crate) fn highlight(&self) -> Option<DiskHighlight> {
        self.hover.map(|(highlight, _)| highlight)
    }

    pub(crate) fn hover_weights(&self, reduced: bool) -> [f32; 10] {
        let t = eased(self.hover_started, Self::HOVER_SECONDS, reduced);
        let target = self.highlight().map(|target| target.color);
        std::array::from_fn(|index| {
            let end = f32::from(target == Some(index) || (index == 9 && target.is_some()));
            self.hover_from[index] + (end - self.hover_from[index]) * t
        })
    }

    pub(crate) fn row_weight(&self, highlight: DiskHighlight, reduced: bool) -> f32 {
        let progress = eased(self.hover_started, Self::HOVER_SECONDS, reduced);
        if self.highlight() == Some(highlight) {
            self.incoming_strength + (1.0 - self.incoming_strength) * progress
        } else if self.previous_highlight == Some(highlight) {
            self.previous_strength * (1.0 - progress)
        } else {
            0.0
        }
    }

    fn begin_reveal(&mut self) {
        self.reveal_started = Some(Instant::now());
    }

    pub(crate) fn reveal(&self, reduced: bool) -> f32 {
        eased(self.reveal_started, Self::REVEAL_SECONDS, reduced)
    }

    pub(crate) fn animating(&self) -> bool {
        self.hover_started
            .is_some_and(|at| at.elapsed().as_secs_f32() < Self::HOVER_SECONDS)
            || self
                .reveal_started
                .is_some_and(|at| at.elapsed().as_secs_f32() < Self::REVEAL_SECONDS)
    }
}

fn eased(start: Option<Instant>, seconds: f32, reduced: bool) -> f32 {
    if reduced {
        return 1.0;
    }
    start.map_or(1.0, |at| {
        let t = (at.elapsed().as_secs_f32() / seconds).min(1.0);
        1.0 - (1.0 - t).powi(3)
    })
}

#[derive(Debug, Default)]
pub(crate) struct DiskUsage {
    pub(crate) root: Option<PathBuf>,
    pub(crate) snapshot: Option<Snapshot>,
    pub(crate) directory: usize,
    pub(crate) view: DiskView,
    pub(crate) include_files: bool,
    pub(crate) selected: usize,
    pub(crate) dialog: Option<Arc<()>>,
    pub(crate) message: Option<String>,
    pub(crate) rows: Vec<DiskRow>,
    pub(crate) motion: DiskMotion,
    pub(crate) keyboard_selection: bool,
    pub(crate) breadcrumb_selection: Option<usize>,
    query: String,
    scan: Option<Scan>,
}

impl DiskUsage {
    pub(crate) fn open() -> Self {
        let mut mode = Self::default();
        if let Some(home) = std::env::home_dir() {
            mode.start(home);
        }
        mode
    }

    pub(crate) fn start(&mut self, root: PathBuf) {
        self.scan = None;
        self.root = Some(root.clone());
        self.snapshot = None;
        self.directory = 0;
        self.breadcrumb_selection = None;
        self.message = None;
        self.motion = DiskMotion::default();
        self.rebuild_rows();
        match Scan::start(root) {
            Ok(scan) => self.scan = Some(scan),
            Err(error) => self.message = Some(format!("Couldn’t start the scan: {error}")),
        }
    }

    pub(crate) fn stop(&mut self) {
        self.scan = None;
        self.message = Some("Scan stopped. Rescan or choose another location.".into());
    }

    pub(crate) fn progress(&self) -> Option<Usage> {
        self.scan.as_ref().map(Scan::progress)
    }

    pub(crate) fn progress_by_type(&self) -> Option<[u64; Category::ALL.len()]> {
        self.scan.as_ref().map(Scan::types)
    }

    pub(crate) fn poll(&mut self) -> bool {
        let Some(scan) = &self.scan else {
            return false;
        };
        match scan.result.try_recv() {
            Ok(Ok(snapshot)) => self.snapshot = Some(snapshot),
            Ok(Err(error)) => self.message = Some(format!("Couldn’t scan this folder: {error}")),
            Err(TryRecvError::Disconnected) => {
                self.message = Some("The scan ended unexpectedly.".into())
            }
            Err(TryRecvError::Empty) => return true,
        }
        self.scan = None;
        self.rebuild_rows();
        true
    }

    pub(crate) fn current(&self) -> Option<&Directory> {
        self.snapshot.as_ref()?.directories.get(self.directory)
    }

    pub(crate) fn path(&self) -> Option<PathBuf> {
        let mut path = self.root.clone()?;
        if let Some(snapshot) = &self.snapshot {
            let mut index = self.directory;
            let mut names = Vec::new();
            while index != 0 {
                let dir = &snapshot.directories[index];
                names.push(&dir.name);
                index = dir.parent;
            }
            path.extend(names.into_iter().rev());
        }
        Some(path)
    }

    pub(crate) fn set_query(&mut self, query: &str) {
        self.query = query.trim().to_lowercase();
        self.rebuild_rows();
    }

    pub(crate) fn set_view(&mut self, view: DiskView) {
        self.view = view;
        self.motion = DiskMotion::default();
        if self.snapshot.is_some() {
            self.motion.begin_reveal();
        }
        self.query.clear();
        self.rebuild_rows();
    }

    pub(crate) fn set_directory(&mut self, directory: usize) {
        self.directory = directory;
        self.breadcrumb_selection = None;
        self.motion = DiskMotion::default();
        self.motion.begin_reveal();
        self.query.clear();
        self.rebuild_rows();
    }

    pub(crate) fn rebuild_rows(&mut self) {
        self.selected = 0;
        self.keyboard_selection = false;
        self.rows.clear();
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let directory = &snapshot.directories[self.directory];
        let matches =
            |name: &str| self.query.is_empty() || name.to_lowercase().contains(&self.query);
        match self.view {
            DiskView::Types => self.rows.extend(
                Category::ALL
                    .into_iter()
                    .filter(|kind| matches(kind.label()))
                    .map(DiskRow::Category),
            ),
            DiskView::Folders => {
                self.rows.extend(
                    directory
                        .folders
                        .iter()
                        .copied()
                        .filter(|&id| matches(&snapshot.directories[id].name.to_string_lossy()))
                        .map(DiskRow::Folder),
                );
                if self.include_files {
                    self.rows.extend(
                        directory
                            .files
                            .iter()
                            .enumerate()
                            .filter(|(_, file)| matches(&file.name.to_string_lossy()))
                            .map(|(index, _)| DiskRow::File(index)),
                    );
                }
            }
        }
    }

    pub(crate) fn select(&mut self, delta: i32) {
        self.select_index(self.selected.saturating_add_signed(delta as isize));
        self.keyboard_selection = true;
    }

    pub(crate) fn select_index(&mut self, index: usize) {
        self.selected = index.min(self.rows.len().saturating_sub(1));
    }
}

pub(crate) fn size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        size /= 1000.0;
        if size < 1000.0 {
            return format!("{size:.1} {unit}");
        }
    }
    unreachable!("u64 bytes fit in exabytes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn one_scan_rolls_up_types_and_ranks_children_at_each_level() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("Movies/Clips")).unwrap();
        fs::create_dir(root.join("Pictures")).unwrap();
        fs::create_dir(root.join(".cache")).unwrap();
        fs::write(root.join("Movies/Clips/clip.MP4"), vec![1; 128 * 1024]).unwrap();
        fs::write(root.join("Pictures/cover.JPG"), vec![2; 32 * 1024]).unwrap();
        fs::write(root.join(".cache/preview.jpg"), vec![3; 8 * 1024]).unwrap();
        fs::write(root.join("notes.pdf"), vec![4; 4 * 1024]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root, root.join("Movies/loop")).unwrap();

        let snapshot = scan_directory(root, &Progress::default()).unwrap();
        let directories = &snapshot.directories;
        let root_dir = &directories[0];
        assert_eq!(root_dir.total.files, 4);
        assert_eq!(
            root_dir.total.bytes,
            root_dir.types.iter().map(|usage| usage.bytes).sum::<u64>()
        );
        for kind in [
            Category::Photos,
            Category::Videos,
            Category::Documents,
            Category::Caches,
        ] {
            assert_eq!(root_dir.types[kind as usize].files, 1);
        }
        let movies = root_dir.folders[0];
        assert_eq!(directories[movies].name, "Movies");
        let clips = directories[movies].folders[0];
        assert_eq!(directories[clips].parent, movies);
        assert_eq!(directories[clips].types[Category::Videos as usize].files, 1);
        assert_eq!(directories[clips].files[0].name, "clip.MP4");

        let mut mode = DiskUsage {
            root: Some(root.to_path_buf()),
            snapshot: Some(snapshot),
            ..DiskUsage::default()
        };
        mode.set_view(DiskView::Folders);
        mode.set_query("pic");
        assert!(matches!(mode.rows.as_slice(), [DiskRow::Folder(_)]));
        mode.set_query("");
        mode.set_directory(clips);
        assert_eq!(mode.path().unwrap(), root.join("Movies/Clips"));
        assert!(mode.rows.is_empty());
        mode.include_files = true;
        mode.rebuild_rows();
        assert!(matches!(mode.rows.as_slice(), [DiskRow::File(0)]));
    }

    #[test]
    fn hard_links_share_allocated_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("first.mp4");
        fs::write(&file, vec![1; 128 * 1024]).unwrap();
        let initial = scan_directory(temp.path(), &Progress::default()).unwrap();
        fs::hard_link(&file, temp.path().join("second.mp4")).unwrap();
        let linked = scan_directory(temp.path(), &Progress::default()).unwrap();
        assert_eq!(linked.directories[0].total.files, 2);
        assert_eq!(
            linked.directories[0].total.bytes,
            initial.directories[0].total.bytes
        );
    }
}

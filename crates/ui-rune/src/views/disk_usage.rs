use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{
    Align, Color, Cursor, El, FileDialogOptions, Key, LiveRev, ScrollSpec, Shape, Side, TextStyle,
    Tx, canvas, canvas_with, canvas_with_live, col, el, row, text,
};

use crate::Launcher;
use crate::disk_usage::{
    Category, DiskHighlight, DiskHoverSource, DiskRow, DiskUsage, DiskView, PAGE_SIZE, size,
};
use crate::features::FeatureMode;
use crate::icon_tile::Tone;
use crate::icons::Icon;
use crate::theme::{CLEAR, CONTROL_RADIUS, ROW_RADIUS, Theme};
use crate::views::centered_icon;

const COLUMNS: usize = 160;
const ROWS: usize = 23;
const ROW_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 16.0;
const BREADCRUMB_MORE: &str = "disk-breadcrumb-more";
const BREADCRUMB_MENU: &str = "disk-breadcrumb-menu";
const PALETTE: [Tone; 9] = [
    Tone::Blue,
    Tone::Green,
    Tone::Pink,
    Tone::Violet,
    Tone::Cyan,
    Tone::Yellow,
    Tone::Slate,
    Tone::Orange,
    Tone::Red,
];
const REMAINDER: usize = 6;
const FOLDER_COLORS: [usize; 8] = [0, 1, 2, 3, 4, 5, 7, 8];

pub(crate) struct DiskDots {
    active: Cell<bool>,
    started: Instant,
    last_frame: Instant,
    revision: LiveRev,
}

impl Default for DiskDots {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            active: Cell::new(false),
            started: now,
            last_frame: now,
            revision: LiveRev::new(),
        }
    }
}

impl DiskDots {
    fn tick(&mut self, tx: &mut Tx, chart_changed: bool) {
        if !self.active.get() {
            return;
        }
        // Once the scan and hover settle, update just the chart at 25 FPS.
        const INTERVAL: Duration = Duration::from_millis(40);
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame);
        if chart_changed || elapsed >= INTERVAL {
            self.last_frame = now;
            self.revision.bump();
            tx.wake_after(INTERVAL);
        } else {
            tx.wake_after(INTERVAL - elapsed);
        }
    }
}

impl Launcher {
    fn disk_mode(&mut self) -> Option<&mut DiskUsage> {
        match &mut self.local.mode {
            Some(FeatureMode::DiskUsage(mode)) => Some(mode),
            _ => None,
        }
    }

    pub(crate) fn poll_disk_usage(&mut self, tx: &mut Tx) -> bool {
        let visible = self.visible && !self.settings_open;
        let Some(mode) = self.disk_mode() else {
            return false;
        };
        let changed = mode.poll();
        let animating = visible && mode.motion.animating();
        if animating {
            tx.wake_after(Duration::from_millis(16));
        }
        if visible {
            self.disk_dots.tick(tx, changed || animating);
        }
        changed || animating
    }

    pub(crate) fn disk_usage_scanning(&self) -> bool {
        matches!(&self.local.mode, Some(FeatureMode::DiskUsage(mode)) if mode.progress().is_some())
    }

    fn choose_disk_folder(&mut self, tx: &mut Tx) {
        let Some(mode) = self.disk_mode() else { return };
        if mode.dialog.is_some() {
            return;
        }
        let directory = mode.path();
        let request = Arc::new(());
        mode.dialog = Some(Arc::clone(&request));
        self.suppress_focus_dismiss = true;
        tx.open_folder(
            FileDialogOptions {
                title: "Choose a drive or folder to analyze".into(),
                directory,
                confirm_label: Some("Scan".into()),
                ..Default::default()
            },
            move |s: &mut Launcher, result, tx| {
                let Some(mode) = s.disk_mode() else { return };
                if !mode
                    .dialog
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &request))
                {
                    return;
                }
                mode.dialog = None;
                match result {
                    Ok(Some(path)) => {
                        mode.set_query("");
                        mode.start(path);
                        s.feature_edit.replace_text("");
                    }
                    Ok(None) => {}
                    Err(error) => {
                        mode.message = Some(format!("Couldn’t open the folder picker: {error}"))
                    }
                }
                s.suppress_focus_dismiss = false;
                tx.focus("feature-search", false);
            },
        );
    }

    fn disk_set_directory(&mut self, directory: usize, tx: &mut Tx) {
        if let Some(mode) = self.disk_mode() {
            mode.set_directory(directory);
            self.feature_edit.replace_text("");
            tx.focus("feature-search", false);
        }
    }

    fn disk_open_breadcrumb(&mut self, tx: &mut Tx) {
        if let Some(mode) = self.disk_mode() {
            mode.breadcrumb_selection = Some(0);
            tx.focus(breadcrumb_menu_key(0), false);
        }
    }

    fn disk_close_breadcrumb(&mut self, tx: &mut Tx) {
        if let Some(mode) = self.disk_mode() {
            mode.breadcrumb_selection = None;
            tx.focus(BREADCRUMB_MORE, false);
        }
    }

    fn disk_go_to_crumb(&mut self, crumb: &BreadcrumbItem, tx: &mut Tx) {
        if let Some(directory) = crumb.directory {
            self.disk_set_directory(directory, tx);
        } else if let Some(mode) = self.disk_mode() {
            mode.set_query("");
            mode.start(crumb.path.clone());
            self.feature_edit.replace_text("");
            tx.focus("feature-search", false);
        }
    }

    pub(crate) fn disk_breadcrumb_key(&mut self, key: &Key, tx: &mut Tx) -> Option<bool> {
        let mode = self.disk_mode()?;
        if let Some(index) = mode.breadcrumb_selection {
            let crumbs = breadcrumb_items(mode);
            let hidden = hidden_crumbs(&crumbs);
            let index = tx
                .focused()
                .and_then(|key| key.strip_prefix("disk-breadcrumb-option-"))
                .and_then(|index| index.parse::<usize>().ok())
                .unwrap_or(index);
            match key {
                Key::Escape => self.disk_close_breadcrumb(tx),
                Key::Enter => {
                    if let Some(crumb) = hidden.get(index) {
                        self.disk_go_to_crumb(crumb, tx);
                    }
                }
                Key::Up | Key::Down => {
                    let next = if *key == Key::Up {
                        index.saturating_sub(1)
                    } else {
                        (index + 1).min(hidden.len().saturating_sub(1))
                    };
                    mode.breadcrumb_selection = Some(next);
                    let key = breadcrumb_menu_key(next);
                    tx.focus(key.clone(), false);
                    tx.scroll_into_view_in(BREADCRUMB_MENU, key);
                }
                _ => return Some(false),
            }
            return Some(true);
        }
        if *key != Key::Enter {
            return None;
        }
        let focused = tx.focused()?;
        if focused == BREADCRUMB_MORE {
            self.disk_open_breadcrumb(tx);
            return Some(true);
        }
        let index = focused
            .strip_prefix("disk-breadcrumb-link-")?
            .parse::<usize>()
            .ok()?;
        if let Some(crumb) = breadcrumb_items(mode).get(index) {
            self.disk_go_to_crumb(crumb, tx);
        }
        Some(true)
    }

    pub(crate) fn disk_usage_up(&mut self, tx: &mut Tx) -> bool {
        let Some(mode) = self.disk_mode() else {
            return false;
        };
        if mode.directory == 0 {
            return false;
        }
        let Some(parent) = mode.current().map(|dir| dir.parent) else {
            return false;
        };
        self.disk_set_directory(parent, tx);
        true
    }

    pub(crate) fn activate_disk_row(&mut self, tx: &mut Tx) {
        let Some(mode) = self.disk_mode() else { return };
        match mode.rows.get(mode.selected).copied() {
            Some(DiskRow::Folder(id)) => self.disk_set_directory(id, tx),
            None if mode.root.is_none() => self.choose_disk_folder(tx),
            _ => {}
        }
    }

    fn disk_set_page(&mut self, page: usize, tx: &mut Tx) {
        if let Some(mode) = self.disk_mode()
            && page < mode.rows.len().div_ceil(PAGE_SIZE)
        {
            if mode.selected / PAGE_SIZE != page {
                mode.select_index(page * PAGE_SIZE);
            }
            tx.focus("feature-search", false);
        }
    }

    pub(crate) fn disk_pagination_key(&mut self, key: &Key, tx: &mut Tx) -> bool {
        if !matches!(key, Key::Enter) {
            return false;
        }
        let Some(mode) = self.disk_mode() else {
            return false;
        };
        let page = mode.selected / PAGE_SIZE;
        let last = mode.rows.len().div_ceil(PAGE_SIZE).saturating_sub(1);
        let target = match tx.focused().unwrap_or_default() {
            "disk-page-first" => 0,
            "disk-page-prev" => page.saturating_sub(1),
            "disk-page-next" => (page + 1).min(last),
            "disk-page-last" => last,
            key => {
                let Some(number) = key
                    .strip_prefix("disk-page-number-")
                    .and_then(|number| number.parse::<usize>().ok())
                else {
                    return false;
                };
                number
            }
        };
        self.disk_set_page(target, tx);
        true
    }

    fn disk_hover(
        &mut self,
        highlight: DiskHighlight,
        source: DiskHoverSource,
        inside: bool,
        tx: &mut Tx,
    ) {
        if let Some(mode) = self.disk_mode()
            && mode.motion.hover(highlight, source, inside)
        {
            tx.wake_after(Duration::ZERO);
        }
    }
}

fn label(value: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(value.into())
        .font(TextStyle::new(size, weight))
        .color(color)
}

fn button(
    key: &str,
    title: &str,
    glyph: Option<Icon>,
    selected: bool,
    t: &Theme,
    scale: f32,
    press: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    let mut control = row()
        .key(key.to_owned())
        .role("button")
        .label(title.to_owned())
        .focusable(true)
        .hit()
        .cursor(Cursor::Pointer)
        .h(32.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(CONTROL_RADIUS)
        .fill(if selected { t.selection } else { CLEAR })
        .hover(t.hover)
        .on_press(press);
    if let Some(glyph) = glyph {
        control = control.child(centered_icon(glyph, 15.0, 14.0, t.muted_text, scale));
    }
    control.child(label(
        title,
        12.0,
        560.0,
        if selected { t.text } else { t.muted_text },
    ))
}

pub(crate) fn surface(
    mode: &DiskUsage,
    dots: &DiskDots,
    t: &Theme,
    scale: f32,
    reduced: bool,
) -> El {
    let directory = mode.current();
    let progress = mode.progress();
    let total = directory.map(|dir| dir.total).or(progress);
    let crumbs = breadcrumb_items(mode);
    let mut location = row().items_center().gap(5.0).grow(1.0).min_w(0.0);
    if mode.directory != 0 {
        location = location.child(
            el().key("disk-up")
                .role("button")
                .label("Up one folder")
                .focusable(true)
                .hit()
                .cursor(Cursor::Pointer)
                .size(32.0, 32.0)
                .radius(CONTROL_RADIUS)
                .center()
                .hover(t.hover)
                .on_press(|s: &mut Launcher, tx: &mut Tx| {
                    s.disk_usage_up(tx);
                })
                .child(
                    centered_icon(Icon::Back, 32.0, 16.0, t.muted_text, scale)
                        .rotate(std::f32::consts::FRAC_PI_2),
                ),
        );
    }
    location = location.child(path_breadcrumb(&crumbs, t, scale));
    let mut toolbar = row()
        .w_full()
        .h(32.0)
        .items_center()
        .gap(4.0)
        .child(location)
        .child(button(
            "disk-choose",
            "Choose location",
            Some(Icon::Folder),
            false,
            t,
            scale,
            |s, tx| {
                s.choose_disk_folder(tx);
            },
        ));
    if progress.is_some() {
        toolbar = toolbar.child(button(
            "disk-cancel",
            "Stop",
            Some(Icon::Stop),
            false,
            t,
            scale,
            |s, _| {
                if let Some(mode) = s.disk_mode() {
                    mode.stop();
                }
            },
        ));
    } else if mode.root.is_some() {
        toolbar = toolbar.child(button(
            "disk-rescan",
            "Rescan",
            Some(Icon::Refresh),
            false,
            t,
            scale,
            |s, _| {
                if let Some(mode) = s.disk_mode()
                    && let Some(root) = mode.root.clone()
                {
                    mode.start(root);
                }
            },
        ));
    }

    let mut headline = row().gap(9.0).items_baseline().w_full().child(label(
        total.map_or_else(|| "—".to_owned(), |usage| size(usage.bytes)),
        31.0,
        590.0,
        t.text,
    ));
    if let Some(usage) = total {
        headline = headline.child(label(
            format!(
                "on disk  ·  {} {}",
                usage.files,
                if usage.files == 1 { "file" } else { "files" }
            ),
            16.0,
            500.0,
            t.muted_text,
        ));
    }
    let mut tabs = row()
        .gap(2.0)
        .padding(2.0)
        .child(button(
            "disk-types",
            "File types",
            None,
            mode.view == DiskView::Types,
            t,
            scale,
            |s, tx| {
                set_view(s, DiskView::Types, tx);
            },
        ))
        .child(button(
            "disk-folders",
            "Largest folders",
            None,
            mode.view == DiskView::Folders,
            t,
            scale,
            |s, tx| {
                set_view(s, DiskView::Folders, tx);
            },
        ));
    if mode.view == DiskView::Folders && directory.is_some() {
        tabs = tabs.child(button(
            "disk-files",
            "Include files",
            None,
            mode.include_files,
            t,
            scale,
            |s, tx| {
                if let Some(mode) = s.disk_mode() {
                    mode.include_files = !mode.include_files;
                    mode.rebuild_rows();
                    tx.focus("feature-search", false);
                }
            },
        ));
    }

    let title = row()
        .w_full()
        .h(40.0)
        .items_center()
        .gap(15.0)
        .child(headline.grow(1.0).min_w(0.0))
        .child(tabs);
    let status = if let Some(message) = &mode.message {
        message.clone()
    } else if progress.is_some() {
        "Scanning this location…".into()
    } else if let Some(snapshot) = &mode.snapshot {
        if snapshot.skipped > 0 {
            format!(
                "Partial results · {} inaccessible or mounted entries skipped",
                snapshot.skipped
            )
        } else if mode.view == DiskView::Types {
            "Hover over the chart or a file type to see its share.".into()
        } else {
            "Folders are ranked by size. Select one to see what’s inside.".into()
        }
    } else {
        "Select a location to see its storage breakdown.".into()
    };
    let mut footer = row()
        .w_full()
        .h(36.0)
        .px(4.0)
        .gap(7.0)
        .items_center()
        .child(centered_icon(
            if mode
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.skipped > 0)
            {
                Icon::Warning
            } else {
                Icon::Info
            },
            16.0,
            14.0,
            t.muted_text,
            scale,
        ))
        .child(
            label(status, 12.0, 500.0, t.muted_text)
                .grow(1.0)
                .min_w(0.0)
                .truncate_fade(),
        );
    if mode.rows.len() > PAGE_SIZE {
        let page = mode.selected / PAGE_SIZE;
        let pages = mode.rows.len().div_ceil(PAGE_SIZE);
        footer = footer.child(pagination(page, pages, t));
    }

    let mut surface = col()
        .key("disk-usage")
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(30.0)
        .pt(ROW_GAP)
        .pb(ROW_GAP)
        .child(toolbar)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .pt(ROW_GAP)
                .pb(ROW_GAP)
                .gap(SECTION_GAP)
                .child(
                    col()
                        .w_full()
                        .gap(ROW_GAP / 2.0)
                        .child(title)
                        .child(context_line(mode, t, scale, reduced)),
                )
                .child(storage_chart(mode, dots, t, reduced))
                .child(legend(mode, t, scale, reduced)),
        )
        .child(el().w_full().h(1.0).fill(t.border))
        .child(footer);
    if let Some(selected) = mode.breadcrumb_selection {
        surface = surface.child(breadcrumb_menu(hidden_crumbs(&crumbs), selected, t));
    }
    surface
}

fn pagination(page: usize, pages: usize, t: &Theme) -> El {
    let last = pages - 1;
    let mut controls = row()
        .key("disk-pagination")
        .role("navigation")
        .label("Storage results pages")
        .items_center()
        .gap(4.0)
        .child(page_arrow("disk-page-first", "First page", 0, page == 0, t))
        .child(page_arrow(
            "disk-page-prev",
            "Previous page",
            page.saturating_sub(1),
            page == 0,
            t,
        ));
    for item in pagination_items(page, pages) {
        controls = controls.child(match item {
            Some(number) => {
                let selected = number == page;
                let button = page_button(
                    format!("disk-page-number-{number}"),
                    format!("Page {}", number + 1),
                    number,
                    false,
                    t,
                );
                let button = if selected {
                    button
                        .current(rune::Current::Page)
                        .fill(t.selection)
                        .hover(t.selection)
                } else {
                    button
                };
                button.px(5.0).child(label(
                    (number + 1).to_string(),
                    12.0,
                    if selected { 650.0 } else { 500.0 },
                    t.text,
                ))
            }
            None => el()
                .size(26.0, 28.0)
                .center()
                .child(label("…", 12.0, 550.0, t.faint)),
        });
    }
    controls
        .child(page_arrow(
            "disk-page-next",
            "Next page",
            (page + 1).min(last),
            page == last,
            t,
        ))
        .child(page_arrow(
            "disk-page-last",
            "Last page",
            last,
            page == last,
            t,
        ))
}

fn pagination_items(page: usize, pages: usize) -> Vec<Option<usize>> {
    if pages <= 7 {
        return (0..pages).map(Some).collect();
    }
    let last = pages - 1;
    if page <= 2 {
        vec![
            Some(0),
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            None,
            Some(last),
        ]
    } else if page >= last - 2 {
        vec![
            Some(0),
            None,
            Some(last - 4),
            Some(last - 3),
            Some(last - 2),
            Some(last - 1),
            Some(last),
        ]
    } else {
        vec![
            Some(0),
            None,
            Some(page - 1),
            Some(page),
            Some(page + 1),
            None,
            Some(last),
        ]
    }
}

fn page_button(key: String, title: String, page: usize, disabled: bool, t: &Theme) -> El {
    el().key(key)
        .role("button")
        .label(title.clone())
        .help(title)
        .focusable(!disabled)
        .disabled(disabled)
        .hit()
        .cursor(if disabled {
            Cursor::Default
        } else {
            Cursor::Pointer
        })
        .h(28.0)
        .min_w(28.0)
        .center()
        .radius(CONTROL_RADIUS)
        .hover(if disabled { CLEAR } else { t.hover })
        .on_press(move |s: &mut Launcher, tx: &mut Tx| s.disk_set_page(page, tx))
}

fn page_arrow(key: &str, title: &str, page: usize, disabled: bool, t: &Theme) -> El {
    let left = matches!(key, "disk-page-first" | "disk-page-prev");
    let double = matches!(key, "disk-page-first" | "disk-page-last");
    let ink = if disabled {
        t.faint.alpha(0.5)
    } else {
        t.muted_text
    };
    let direction = if left { -1.0 } else { 1.0 };
    let chevron = |shape: Shape, x: f32| {
        shape.stroke(
            [
                [x - 1.5 * direction, 4.5],
                [x + 1.5 * direction, 8.0],
                [x - 1.5 * direction, 11.5],
            ],
            1.35,
            ink,
        )
    };
    let glyph = if double {
        chevron(chevron(Shape::new(), 5.5), 10.5)
    } else {
        chevron(Shape::new(), 8.0)
    };
    page_button(key.to_owned(), title.to_owned(), page, disabled, t)
        .child(canvas(glyph).size(16.0, 16.0).a11y_hidden())
}

#[derive(Clone)]
struct BreadcrumbItem {
    path: PathBuf,
    directory: Option<usize>,
}

impl BreadcrumbItem {
    fn title(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }
}

fn breadcrumb_items(mode: &DiskUsage) -> Vec<BreadcrumbItem> {
    let Some(path) = mode.path() else {
        return Vec::new();
    };
    let mut directory = mode.snapshot.as_ref().map(|_| mode.directory);
    let mut crumbs = Vec::new();
    for ancestor in path.ancestors().filter(|path| !path.as_os_str().is_empty()) {
        crumbs.push(BreadcrumbItem {
            path: ancestor.to_owned(),
            directory,
        });
        directory = directory.filter(|&id| id != 0).and_then(|id| {
            mode.snapshot
                .as_ref()
                .map(|snapshot| snapshot.directories[id].parent)
        });
    }
    crumbs.reverse();
    crumbs
}

fn hidden_crumbs(crumbs: &[BreadcrumbItem]) -> &[BreadcrumbItem] {
    if crumbs.len() > 4 {
        &crumbs[1..crumbs.len() - 2]
    } else {
        &[]
    }
}

fn path_breadcrumb(crumbs: &[BreadcrumbItem], t: &Theme, scale: f32) -> El {
    if crumbs.is_empty() {
        return label(
            "Choose a drive or folder to get started",
            12.0,
            480.0,
            t.muted_text,
        );
    }
    let mut trail = row()
        .key("disk-path-breadcrumb")
        .role("navigation")
        .label("Folder path")
        .items_center()
        .gap(ROW_GAP)
        .grow(1.0)
        .min_w(0.0);
    let collapsed = hidden_crumbs(crumbs);
    let last = crumbs.len() - 1;
    for (index, crumb) in crumbs.iter().enumerate() {
        if index != 0 && index <= collapsed.len() {
            if index == 1 {
                trail = trail.child(breadcrumb_separator(t, scale)).child(
                    el().key(BREADCRUMB_MORE)
                        .role("button")
                        .label("Show parent folders")
                        .focusable(true)
                        .hit()
                        .cursor(Cursor::Pointer)
                        .size(26.0, 26.0)
                        .center()
                        .radius(CONTROL_RADIUS)
                        .hover(t.hover)
                        .on_press(|s: &mut Launcher, tx: &mut Tx| s.disk_open_breadcrumb(tx))
                        .child(label("…", 15.0, 650.0, t.muted_text)),
                );
            }
            continue;
        }
        if index != 0 {
            trail = trail.child(breadcrumb_separator(t, scale));
        }
        let current = index == last;
        let title = crumb.title();
        let full_path = crumb.path.display().to_string();
        let mut item = label(
            title.clone(),
            13.0,
            if current { 560.0 } else { 460.0 },
            if current { t.text } else { t.muted_text },
        )
        .min_w(0.0)
        .max_w(if current { 176.0 } else { 118.0 })
        .truncate();
        if current {
            item = item.help(full_path);
        } else {
            let target = crumb.clone();
            item = item
                .key(format!("disk-breadcrumb-link-{index}"))
                .role("link")
                .label(title)
                .description(full_path.clone())
                .focusable(true)
                .hit()
                .cursor(Cursor::Pointer)
                .hover_brightness(if t.dark { 1.2 } else { 0.75 })
                .help(full_path)
                .on_press(move |s: &mut Launcher, tx: &mut Tx| s.disk_go_to_crumb(&target, tx));
        }
        trail = trail.child(item);
    }
    trail
}

fn breadcrumb_separator(t: &Theme, scale: f32) -> El {
    centered_icon(Icon::ChevronDown, 12.0, 12.0, t.faint, scale)
        .rotate(-std::f32::consts::FRAC_PI_2)
}

fn breadcrumb_menu_key(index: usize) -> String {
    format!("disk-breadcrumb-option-{index}")
}

fn breadcrumb_menu(crumbs: &[BreadcrumbItem], selected: usize, t: &Theme) -> El {
    let mut list = col()
        .key(BREADCRUMB_MENU)
        .w_full()
        .max_h(240.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(4.0);
    for (index, crumb) in crumbs.iter().enumerate() {
        let target = crumb.clone();
        let title = crumb.title();
        list = list.child(
            row()
                .key(breadcrumb_menu_key(index))
                .role("menuitem")
                .label(title.clone())
                .description(crumb.path.display().to_string())
                .focusable(true)
                .hit()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(30.0)
                .px(8.0)
                .items_center()
                .radius(CONTROL_RADIUS)
                .fill(if index == selected {
                    t.selection
                } else {
                    CLEAR
                })
                .hover(t.hover)
                .on_press(move |s: &mut Launcher, tx: &mut Tx| s.disk_go_to_crumb(&target, tx))
                .child(label(title, 13.0, 460.0, t.text).min_w(0.0).truncate()),
        );
    }
    t.popup(col(), 16.0)
        .key("disk-breadcrumb-popup")
        .role("menu")
        .label("Parent folders")
        .w(220.0)
        .radius(ROW_RADIUS)
        .border(1.0, t.border)
        .anchored_fit(BREADCRUMB_MORE, Side::Bottom, Align::Start, 4.0)
        .modal_tx(true, |s: &mut Launcher, tx| s.disk_close_breadcrumb(tx))
        .child(list)
}

fn context_line(mode: &DiskUsage, t: &Theme, scale: f32, reduced: bool) -> El {
    let mut line = row()
        .key("disk-context")
        .h(20.0)
        .w_full()
        .gap(8.0)
        .items_center();
    if let Some(highlight) = mode.motion.highlight()
        && let Some(dir) = mode.current()
    {
        let (name, icon, bytes) = match highlight.row {
            Some(DiskRow::Category(category)) => (
                category.label().to_owned(),
                category_glyph(category),
                dir.types[category as usize].bytes,
            ),
            Some(DiskRow::Folder(id)) => {
                let folder = &mode
                    .snapshot
                    .as_ref()
                    .expect("folder is from a snapshot")
                    .directories[id];
                (
                    folder.name.to_string_lossy().into_owned(),
                    Icon::Folder,
                    folder.total.bytes,
                )
            }
            Some(DiskRow::File(id)) => {
                let file = &dir.files[id];
                (
                    file.name.to_string_lossy().into_owned(),
                    Icon::Doc,
                    file.bytes,
                )
            }
            None => (
                "Remaining folders & files".into(),
                Icon::Layers,
                dir.total.bytes
                    - chart_segments(mode)
                        .iter()
                        .filter(|segment| segment.highlight.row.is_some())
                        .map(|segment| segment.bytes)
                        .sum::<u64>(),
            ),
        };
        let dim = mode.motion.hover_weights(reduced)[9];
        let mut details = row()
            .gap(8.0)
            .min_w(0.0)
            .items_baseline()
            .child(
                label(name, 14.0, 540.0, t.text)
                    .max_w(300.0)
                    .min_w(0.0)
                    .truncate_fade(),
            )
            .child(label(size(bytes), 13.0, 480.0, t.muted_text))
            .child(label(
                format!("{:.1}% of this location", percent(bytes, dir.total.bytes)),
                12.0,
                470.0,
                t.faint,
            ));
        if let Some(DiskRow::Category(category)) = highlight.row {
            details = details.child(
                label(category_description(category), 12.0, 450.0, t.faint)
                    .min_w(0.0)
                    .truncate_fade(),
            );
        }
        line = line
            .child(centered_icon(
                icon,
                18.0,
                16.0,
                PALETTE[highlight.color].gradient().0,
                scale,
            ))
            .child(details)
            .opacity(0.45 + 0.55 * dim);
    } else {
        line = line.child(label(
            if mode.view == DiskView::Types {
                "Storage by file type"
            } else {
                "Storage by folder"
            },
            13.0,
            480.0,
            t.muted_text,
        ));
    }
    line
}

fn category_description(category: Category) -> &'static str {
    match category {
        Category::Apps => "Applications and installers",
        Category::Developer => "Source code and development files",
        Category::Photos => "Images and camera files",
        Category::Videos => "Movies and recordings",
        Category::Documents => "Documents, spreadsheets, and presentations",
        Category::Audio => "Music and other audio files",
        Category::Other => "Archives and other file types",
        Category::Caches => "Temporary files kept by apps",
        Category::Trash => "Files still in trash folders",
    }
}

fn set_view(s: &mut Launcher, view: DiskView, tx: &mut Tx) {
    if let Some(mode) = s.disk_mode()
        && mode.view != view
    {
        mode.set_view(view);
        s.feature_edit.replace_text("");
        tx.focus("feature-search", false);
    }
}

fn percent(bytes: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        100.0 * bytes as f64 / total as f64
    }
}

#[derive(Clone, Copy)]
struct ChartSegment {
    highlight: DiskHighlight,
    bytes: u64,
}

fn chart_segments(mode: &DiskUsage) -> Vec<ChartSegment> {
    let mut segments = Vec::new();
    if let Some(dir) = mode.current() {
        match mode.view {
            DiskView::Types => {
                segments.extend(Category::ALL.into_iter().map(|category| ChartSegment {
                    highlight: DiskHighlight {
                        row: Some(DiskRow::Category(category)),
                        color: category as usize,
                    },
                    bytes: dir.types[category as usize].bytes,
                }));
            }
            DiskView::Folders => {
                if let Some(snapshot) = &mode.snapshot {
                    segments.extend(dir.folders.iter().zip(FOLDER_COLORS).map(|(&id, color)| {
                        ChartSegment {
                            highlight: DiskHighlight {
                                row: Some(DiskRow::Folder(id)),
                                color,
                            },
                            bytes: snapshot.directories[id].total.bytes,
                        }
                    }));
                }
                let shown = segments.iter().map(|segment| segment.bytes).sum::<u64>();
                segments.push(ChartSegment {
                    highlight: DiskHighlight {
                        row: None,
                        color: REMAINDER,
                    },
                    bytes: dir.total.bytes.saturating_sub(shown),
                });
            }
        }
    }
    segments.retain(|segment| segment.bytes > 0);
    segments
}

fn storage_chart(mode: &DiskUsage, dots: &DiskDots, t: &Theme, reduced: bool) -> El {
    dots.active.set(!reduced);
    let started = dots.started;
    let segments = chart_segments(mode);
    let edges = segment_columns(&segments);
    let mut hover_targets = row().w_full().h_full();
    if mode.snapshot.is_some() {
        let mut previous = 0;
        for (segment, &edge) in segments.iter().zip(&edges) {
            let highlight = segment.highlight;
            hover_targets = hover_targets.child(
                el().key(format!("disk-segment-{}-{:?}", mode.directory, highlight))
                    .flex_basis(0.0)
                    .grow((edge - previous) as f32)
                    .h_full()
                    .on_hover_change(move |s: &mut Launcher, inside, tx| {
                        s.disk_hover(highlight, DiskHoverSource::Chart, inside, tx);
                    }),
            );
            previous = edge;
        }
    }
    let weights = mode.motion.hover_weights(reduced);
    let extent = mode.motion.reveal(reduced);
    let neutral = if mode.progress().is_some() {
        (t.muted_text, 0.15, 0.45)
    } else {
        (t.muted_text, 0.065, 0.065)
    };
    let paint = move |[width, height]: [f32; 2], scale, shape: Shape| {
        if width <= 0.0 || height <= 0.0 {
            return shape;
        }
        let visible = (COLUMNS as f32 * extent).round() as usize;
        let mut bands = Vec::with_capacity(segments.len());
        let mut previous = 0;
        for (segment, &edge) in segments.iter().zip(&edges) {
            let end = edge.min(visible);
            if end <= previous {
                break;
            }
            let color = segment.highlight.color;
            let emphasis = weights[color];
            bands.push(DotBand {
                end,
                gradient: PALETTE[color].gradient(),
                strength: 1.0 - 0.72 * (weights[9] - emphasis),
                emphasis,
            });
            previous = end;
        }
        let time = if reduced {
            0.0
        } else {
            started.elapsed().as_secs_f32()
        };
        dot_grid(shape, [width, height], &bands, neutral, scale, time)
    };
    let chart = if reduced {
        canvas_with(move |size, scale| paint(size, scale, Shape::new()))
    } else {
        canvas_with_live(&dots.revision, paint)
    };
    el().key("disk-chart")
        .role("img")
        .label("Storage breakdown chart")
        .w_full()
        .h(108.0)
        .child(chart.w_full().h_full())
        .child(hover_targets.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
}

fn segment_columns(segments: &[ChartSegment]) -> Vec<usize> {
    let total: u64 = segments.iter().map(|segment| segment.bytes).sum();
    let mut cumulative = 0;
    let mut previous = 0;
    segments
        .iter()
        .enumerate()
        .map(|(index, segment)| {
            cumulative += segment.bytes;
            let ideal = (COLUMNS as f64 * cumulative as f64 / total as f64).round() as usize;
            // Keep even a very small, non-empty category visible and hoverable.
            previous = ideal.clamp(previous + 1, COLUMNS - (segments.len() - index - 1));
            previous
        })
        .collect()
}

struct DotBand {
    end: usize,
    gradient: (Color, Color),
    strength: f32,
    emphasis: f32,
}

fn dot_grid(
    mut shape: Shape,
    [width, height]: [f32; 2],
    bands: &[DotBand],
    (neutral, neutral_base, neutral_light): (Color, f32, f32),
    scale: f32,
    time: f32,
) -> Shape {
    let pitch_x = width / COLUMNS as f32;
    let pitch_y = height / ROWS as f32;
    let dot = ((3.2 * scale).round() / scale).min(pitch_x.min(pitch_y) * 0.72);
    for column in 0..COLUMNS {
        let x = (column as f32 + 0.5) * pitch_x;
        let band = bands.iter().find(|band| column < band.end);
        for row in 0..ROWS {
            let y = (row as f32 + 0.5) * pitch_y;
            let edge = (y.min(height - y) / (height * 0.27)).clamp(0.0, 1.0);
            let seed =
                (column as u32).wrapping_mul(0x45d9f3b) ^ (row as u32).wrapping_mul(0x119de1f3);
            let rect = [x - dot / 2.0, y - dot / 2.0, dot, dot];
            let ink = if let Some(band) = band {
                let (top, bottom) = band.gradient;
                let chance = 0.22 + (1.0 - edge) * 0.25 + band.emphasis * 0.10;
                let light = dot_light(seed, time, chance);
                let alpha = 0.12 + (1.0 - edge) * 0.10 + (0.60 + band.emphasis * 0.12) * light;
                top.mix(bottom, y / height).alpha(alpha * band.strength)
            } else {
                let light = dot_light(seed, time, 0.18);
                neutral.alpha(neutral_base + neutral_light * light)
            };
            shape = shape.rounded_rect(rect, dot / 2.0, ink);
        }
    }
    shape
}

fn dot_light(seed: u32, time: f32, chance: f32) -> f32 {
    // Each dot samples its own on/off state on a staggered clock.
    let phase = time * (0.68 + unit_noise(seed ^ 0x9e3779b9)) + unit_noise(seed);
    let cycle = phase as u32;
    let sample = |step: u32| f32::from(unit_noise(seed ^ step.wrapping_mul(0x85ebca6b)) < chance);
    let previous = sample(cycle.wrapping_sub(1));
    let current = sample(cycle);
    let fade = (phase.fract() * 4.0).min(1.0);
    previous + (current - previous) * (fade * fade * (3.0 - 2.0 * fade))
}

fn unit_noise(value: u32) -> f32 {
    let value = (value ^ (value >> 16)).wrapping_mul(0x7feb352d);
    let value = (value ^ (value >> 15)).wrapping_mul(0x846ca68b);
    (value >> 8) as f32 / 16_777_216.0
}

fn folder_color(mode: &DiskUsage, target: usize) -> Option<usize> {
    mode.current()?
        .folders
        .iter()
        .zip(FOLDER_COLORS)
        .find_map(|(&id, color)| (id == target).then_some(color))
}

fn legend(mode: &DiskUsage, t: &Theme, scale: f32, reduced: bool) -> El {
    let directory = mode.current();
    let provisional = mode
        .progress_by_type()
        .filter(|_| mode.view == DiskView::Types);
    if directory.is_none() && provisional.is_none() {
        if mode.progress().is_some() {
            return col().grow(1.0);
        }
        return col().grow(1.0).center().child(label(
            "No scan results yet",
            13.0,
            500.0,
            t.muted_text,
        ));
    }
    let provisional_rows = Category::ALL.map(DiskRow::Category);
    let rows = if provisional.is_some() {
        provisional_rows.as_slice()
    } else {
        &mode.rows
    };
    let start = (mode.selected / PAGE_SIZE * PAGE_SIZE).min(rows.len());
    let hover_dim = mode.motion.hover_weights(reduced)[9];
    let mut grid = col().w_full().grow(1.0).gap(ROW_GAP / 2.0);
    if mode.view == DiskView::Folders
        && let Some(dir) = directory
    {
        let note = if mode.include_files {
            format!(
                "{} folders · {} files in this folder",
                dir.folders.len(),
                dir.files.len()
            )
        } else {
            format!(
                "{} folders · {} in files directly here",
                dir.folders.len(),
                size(dir.direct_bytes)
            )
        };
        let mut caption = row()
            .key("disk-folder-caption")
            .w_full()
            .h(20.0)
            .px(8.0)
            .items_center()
            .gap(8.0)
            .child(label(note, 12.0, 500.0, t.muted_text).grow(1.0));
        if dir.folders.len() > FOLDER_COLORS.len() || dir.direct_bytes != 0 {
            caption = caption
                .child(
                    el().size(8.0, 8.0)
                        .radius(2.0)
                        .fill(PALETTE[REMAINDER].gradient().0),
                )
                .child(label(
                    "Remaining folders & files",
                    11.0,
                    500.0,
                    t.muted_text,
                ));
        }
        grid = grid.child(caption);
    }
    if rows.is_empty() {
        let title = if directory.is_some_and(|dir| dir.folders.is_empty())
            && mode.view == DiskView::Folders
            && !mode.include_files
        {
            "No subfolders here. Use Include files to see individual files."
        } else {
            "No matching entries"
        };
        return grid.child(
            col()
                .grow(1.0)
                .center()
                .child(label(title, 13.0, 500.0, t.muted_text)),
        );
    }
    let end = (start + PAGE_SIZE).min(rows.len());
    for (line, entries) in rows[start..end].chunks(3).enumerate() {
        let mut cells = row().key(format!("disk-line-{line}")).w_full().gap(ROW_GAP);
        for (column, entry) in entries.iter().enumerate() {
            let index = start + line * 3 + column;
            let (name, amount, palette, glyph, drill) = match *entry {
                DiskRow::Category(category) => (
                    category.label().to_owned(),
                    directory
                        .map(|dir| dir.types[category as usize].bytes)
                        .or_else(|| provisional.map(|types| types[category as usize]))
                        .unwrap_or_default(),
                    category as usize,
                    category_glyph(category),
                    false,
                ),
                DiskRow::Folder(id) => {
                    let folder = &mode
                        .snapshot
                        .as_ref()
                        .expect("folder is from a snapshot")
                        .directories[id];
                    (
                        folder.name.to_string_lossy().into_owned(),
                        folder.total.bytes,
                        folder_color(mode, id).unwrap_or(REMAINDER),
                        Icon::Folder,
                        true,
                    )
                }
                DiskRow::File(id) => {
                    let file = &directory.expect("file is from the current directory").files[id];
                    (
                        file.name.to_string_lossy().into_owned(),
                        file.bytes,
                        REMAINDER,
                        Icon::Doc,
                        false,
                    )
                }
            };
            let amount = size(amount);
            let selected = mode.keyboard_selection && mode.selected == index;
            let color = PALETTE[palette].gradient().0;
            let highlight = DiskHighlight {
                row: Some(*entry),
                color: palette,
            };
            let emphasis = mode.motion.row_weight(highlight, reduced);
            let strength = 1.0 - (hover_dim * 0.58) * (1.0 - emphasis);
            let mut cell = row()
                .key(format!("disk-row-{index}"))
                .flex_basis(0.0)
                .grow(1.0)
                .min_w(0.0)
                .h(32.0)
                .px(8.0)
                .gap(9.0)
                .items_center()
                .radius(ROW_RADIUS)
                .fill(if selected {
                    t.selection
                } else {
                    t.text.alpha(0.07 * emphasis)
                })
                .opacity(strength)
                .child(centered_icon(glyph, 19.0, 17.0, color, scale))
                .child(
                    label(name.clone(), 15.0, 475.0, t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate_fade(),
                )
                .child(label(amount.clone(), 14.0, 450.0, t.muted_text));
            if mode.view == DiskView::Folders {
                cell = cell.child(el().size(10.0, 16.0).child(if drill {
                    centered_icon(Icon::Right, 10.0, 11.0, t.faint, scale)
                } else {
                    el()
                }));
            }
            if provisional.is_none() {
                cell = cell
                    .role("button")
                    .label(format!("{name}, {amount}"))
                    .focusable(true)
                    .hit()
                    .cursor(Cursor::Pointer)
                    .on_hover_change(move |s: &mut Launcher, inside, tx| {
                        s.disk_hover(highlight, DiskHoverSource::Legend, inside, tx);
                    })
                    .on_press(move |s: &mut Launcher, tx: &mut Tx| {
                        s.select_feature_row(index);
                        s.activate_disk_row(tx);
                        tx.focus("feature-search", false);
                    });
            }
            cells = cells.child(cell);
        }
        for _ in entries.len()..3 {
            cells = cells.child(el().flex_basis(0.0).grow(1.0));
        }
        grid = grid.child(cells);
    }
    grid
}

fn category_glyph(category: Category) -> Icon {
    match category {
        Category::Apps => Icon::App,
        Category::Developer => Icon::Code,
        Category::Photos => Icon::Image,
        Category::Videos => Icon::Film,
        Category::Documents => Icon::Documents,
        Category::Audio => Icon::Music,
        Category::Other => Icon::Doc,
        Category::Caches => Icon::Layers,
        Category::Trash => Icon::Trash,
    }
}

#[cfg(test)]
#[test]
fn chart_partitions_are_column_edges_and_keep_tiny_bands_visible() {
    let segments = [1, 1_000_000, 1].map(|bytes| ChartSegment {
        highlight: DiskHighlight {
            row: None,
            color: REMAINDER,
        },
        bytes,
    });
    assert_eq!(segment_columns(&segments), [1, COLUMNS - 1, COLUMNS]);
}

#[cfg(test)]
#[test]
fn pagination_keeps_the_current_page_and_both_ends_visible() {
    assert_eq!(pagination_items(1, 3), [Some(0), Some(1), Some(2)]);
    assert_eq!(
        pagination_items(10, 25),
        [Some(0), None, Some(9), Some(10), Some(11), None, Some(24)]
    );
    assert_eq!(
        pagination_items(24, 25),
        [
            Some(0),
            None,
            Some(20),
            Some(21),
            Some(22),
            Some(23),
            Some(24)
        ]
    );
}

#[cfg(test)]
#[test]
fn chart_and_legend_share_hover_and_folders_accept_mouse_navigation() {
    use crate::disk_usage::{Directory, Snapshot, Usage};
    use crate::theme;
    use std::sync::Mutex;

    let profile = tempfile::tempdir().unwrap();
    let args = crate::app::LaunchArgs {
        data_dir: profile.path().to_owned(),
        data_dir_overridden: false,
        demo: false,
        light: false,
        glass: false,
        startup_smoke: false,
        interaction_smoke: false,
        a11y_fixture: false,
        setup_requested: false,
        fixture_run: true,
    };
    let app = rune::App::new(crate::app::main_spec());
    let handle = app.handle();
    let init = handle.clone();
    let mut runtime = app
        .init(move || Launcher::new(init, args, Arc::new(Mutex::new(None))))
        .headless_runtime(
            (
                theme::WIDTH + 2.0 * theme::SHELL_MARGIN,
                crate::home::EXPANDED_HEIGHT + 2.0 * theme::SHELL_MARGIN,
            ),
            rune::Env::new(true, 1.25),
        );
    handle.update(|launcher, tx| {
        let mut mode = DiskUsage::default();
        mode.root = Some(
            PathBuf::from("Home")
                .join("Projects")
                .join("Storage")
                .join("Fixture"),
        );
        let usage = Usage {
            bytes: 4_096,
            files: 1,
        };
        let mut types = [Usage::default(); Category::ALL.len()];
        types[Category::Videos as usize] = usage;
        mode.snapshot = Some(Snapshot {
            directories: vec![
                Directory {
                    folders: vec![1],
                    types,
                    total: usage,
                    ..Directory::default()
                },
                Directory {
                    name: "Films".into(),
                    folders: vec![2],
                    types,
                    total: usage,
                    ..Directory::default()
                },
                Directory {
                    name: "Clips".into(),
                    parent: 1,
                    ..Directory::default()
                },
            ],
            skipped: 0,
        });
        mode.rebuild_rows();
        launcher.setup = None;
        launcher.local.mode = Some(FeatureMode::DiskUsage(mode));
        launcher.sync_window_height(tx);
    });
    runtime.frame(0.0);
    let center = |runtime: &mut rune::Runtime<Launcher>, key: &str| {
        let [x, y, w, h] = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing control {key}"))
            .rect;
        (x + w / 2.0, y + h / 2.0)
    };
    for key in ["disk-row-3", "disk-chart"] {
        let (x, y) = center(&mut runtime, key);
        runtime.pointer_move(x, y);
        runtime.frame(0.4);
        handle.update(|launcher, _| {
            let mode = launcher.disk_mode().unwrap();
            assert_eq!(
                mode.motion.highlight().and_then(|spot| spot.row),
                Some(DiskRow::Category(Category::Videos))
            );
        });
        runtime.frame(0.4);
    }
    runtime.pointer_move(1.0, 1.0);
    runtime.frame(0.4);
    handle.update(|launcher, _| {
        assert!(launcher.disk_mode().unwrap().motion.highlight().is_none());
    });
    runtime.frame(0.4);
    let click = |runtime: &mut rune::Runtime<Launcher>, key: &str| {
        let (x, y) = center(runtime, key);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.4);
    };
    click(&mut runtime, "disk-folders");
    click(&mut runtime, "disk-row-0");
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("disk-up"))
    );
    click(&mut runtime, BREADCRUMB_MORE);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some("disk-breadcrumb-option-1") })
    );
    handle.update(|launcher, tx| {
        assert_eq!(launcher.disk_breadcrumb_key(&Key::Escape, tx), Some(true));
    });
    runtime.frame(0.4);
    click(&mut runtime, "disk-breadcrumb-link-3");
    handle.update(|launcher, _| {
        assert_eq!(launcher.disk_mode().unwrap().directory, 0);
    });
    runtime.frame(0.4);
}

use std::path::PathBuf;

use ansa_file_search::{FileKind, FileResult, FolderSort, MAX_RESULTS, unix_seconds};
use rune::{
    Cursor, El, FileDialogOptions, Key, ScrollSpec, SurfaceFit, TextEdit, TextStyle, Tx, col, el,
    icon, row, text, text_input,
};

use crate::Launcher;
use crate::file_browser::{BrowserMenu, FileBrowser, Location, PreviewContent, TypeFilter};
use crate::file_search::{Preferences, display_path};
use crate::icons::Icon;
use crate::theme::{FLOATING_FOOTER_CLEARANCE, HEADER_HEIGHT, ROW_RADIUS, Theme};

use super::FeatureView;
use super::launcher::{MAX_SEARCH_RESULTS, list_shell, modal_overlay, split_layout_with_weights};
use super::settings::{action_button_local, action_row, card, section_title, toggle_row};

pub(crate) const SECTION: usize = crate::settings::FILE_SEARCH_SECTION_INDEX;

pub(crate) const VIEW: FeatureView = FeatureView {
    id: "files",
    title: "File Search",
    record_kind: Some("feature.file-search"),
    state: "Indexed filenames and paths",
    owner: "views/files.rs",
};

const BROWSER_ROW_HEIGHT: f32 = 34.0;

fn filter_chip(
    key: impl Into<String>,
    label: impl Into<String>,
    glyph: Option<Icon>,
    selected: bool,
    t: &Theme,
    action: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let button = row()
        .key(key.into())
        .role("button")
        .label(label.clone())
        .focusable(true)
        .hit()
        .h(if glyph.is_some() { 26.0 } else { 22.0 })
        .px(10.0)
        .gap(5.0)
        .items_center()
        .radius(13.0)
        .cursor(Cursor::Pointer)
        .on_press(action);
    let button = if selected {
        crate::liquid_glass::button(button, t, false)
    } else {
        crate::liquid_glass::plain_button(button, t)
    };
    button
        .children(glyph.map(|glyph| {
            icon(glyph.rune(), 13.0).color(if selected { t.text } else { t.muted_text })
        }))
        .child(
            text(label)
                .font(font(11.5, if selected { 650.0 } else { 500.0 }))
                .color(if selected { t.text } else { t.muted_text }),
        )
}

pub(super) fn header_filter(mode: &FileBrowser, t: &Theme) -> El {
    let label = if mode.days == 0 {
        mode.filter.label().to_owned()
    } else {
        format!("{} · {}d", mode.filter.label(), mode.days)
    };
    filter_chip(
        "files-filter-toggle",
        label,
        Some(Icon::CheckList),
        mode.menu == Some(BrowserMenu::Filters),
        t,
        |s, tx| {
            s.toggle_files_menu(BrowserMenu::Filters, tx);
        },
    )
    .border(1.0, t.border)
    .child(icon(Icon::ChevronDown.rune(), 11.0).color(t.muted_text))
}

pub(super) fn sort_control(s: &Launcher, mode: &FileBrowser, t: &Theme) -> El {
    filter_chip(
        "files-sort-toggle",
        format!("Sort: {}", s.folder_sort().label()),
        Some(Icon::ChevronDown),
        mode.menu == Some(BrowserMenu::Sort),
        t,
        |s, tx| {
            s.toggle_files_menu(BrowserMenu::Sort, tx);
        },
    )
}

enum MenuAction {
    Filter(TypeFilter),
    Date(u32),
    Location(Location),
    Sort(FolderSort),
}

struct MenuItem {
    title: &'static str,
    group: &'static str,
    glyph: Icon,
    selected: bool,
    action: MenuAction,
}

fn menu_items(mode: &FileBrowser, menu: BrowserMenu, sort: FolderSort) -> Vec<MenuItem> {
    let needle = mode.menu_query.text.trim().to_ascii_lowercase();
    let mut items = Vec::new();
    if menu == BrowserMenu::Sort {
        for option in FolderSort::ALL {
            items.push(MenuItem {
                title: option.label(),
                group: "Sort by",
                glyph: Icon::CheckList,
                selected: option == sort,
                action: MenuAction::Sort(option),
            });
        }
    } else {
        for (filter, glyph) in TypeFilter::ALL.into_iter().zip([
            Icon::CheckList,
            Icon::Doc,
            Icon::Folder,
            Icon::Image,
            Icon::Documents,
            Icon::Film,
            Icon::Layers,
        ]) {
            items.push(MenuItem {
                title: filter.label(),
                group: "Type",
                glyph,
                selected: mode.location != Location::Roots && mode.filter == filter,
                action: MenuAction::Filter(filter),
            });
        }
        for (title, days) in [
            ("Any date", 0),
            ("Last 24 hours", 1),
            ("Last 7 days", 7),
            ("Last 30 days", 30),
            ("Last year", 365),
        ] {
            items.push(MenuItem {
                title,
                group: "Modified",
                glyph: Icon::Info,
                selected: mode.days == days,
                action: MenuAction::Date(days),
            });
        }
        for (title, glyph, location) in [
            ("Recent Files", Icon::Doc, Location::Recent),
            ("Indexed Folders", Icon::Folder, Location::Roots),
            ("Pinned Items", Icon::Pin, Location::Pinned),
        ] {
            items.push(MenuItem {
                title,
                group: "Location",
                glyph,
                selected: mode.location == location,
                action: MenuAction::Location(location),
            });
        }
    }
    items.retain(|item| {
        item.title.to_ascii_lowercase().contains(&needle)
            || item.group.to_ascii_lowercase().contains(&needle)
    });
    items
}

fn choose_menu(s: &mut Launcher, index: usize, tx: &mut Tx) {
    let Some(mode) = s.browser_mode() else { return };
    let Some(menu) = mode.menu else { return };
    let items = menu_items(mode, menu, s.folder_sort());
    let Some(item) = items.into_iter().nth(index) else {
        return;
    };
    let days = mode.days;
    let kind = mode.filter;
    match item.action {
        MenuAction::Filter(filter) => s.filter_files(filter, days, tx),
        MenuAction::Date(days) => s.filter_files(kind, days, tx),
        MenuAction::Location(location) => s.go_to_files(location, tx),
        MenuAction::Sort(sort) => s.set_folder_sort(sort, tx),
    }
}

pub(crate) fn menu_key(s: &mut Launcher, key: &Key, tx: &mut Tx) -> Option<bool> {
    let mode = s.browser_mode()?;
    let menu = mode.menu?;
    let items = menu_items(mode, menu, s.folder_sort());
    match key {
        Key::Escape | Key::Tab => {
            s.toggle_files_menu(menu, tx);
        }
        Key::Enter => choose_menu(s, mode.menu_selected, tx),
        Key::Up | Key::Down => {
            if !items.is_empty() {
                let next = if *key == Key::Up {
                    (mode.menu_selected + items.len() - 1) % items.len()
                } else {
                    (mode.menu_selected + 1) % items.len()
                };
                s.browser_mode_mut().expect("browser is open").menu_selected = next;
                tx.scroll_into_view_in("files-menu-items", format!("files-menu-row-{next}"));
            }
        }
        _ => return Some(false),
    }
    Some(true)
}

pub(super) fn file_menu(s: &Launcher, t: &Theme) -> Option<El> {
    let mode = s.browser_mode()?;
    let menu = mode.menu?;
    let mut items = col()
        .key("files-menu-items")
        .w_full()
        .max_h(304.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .gap(2.0)
        .padding(5.0);
    let mut heading = "";
    for (index, item) in menu_items(mode, menu, s.folder_sort())
        .into_iter()
        .enumerate()
    {
        if heading != item.group {
            heading = item.group;
            items = items.child(
                text(heading)
                    .font(font(10.5, 600.0))
                    .color(t.muted_text)
                    .px(7.0)
                    .py(4.0),
            );
        }
        let active = mode.menu_selected == index;
        items = items.child(
            row()
                .key(format!("files-menu-row-{index}"))
                .role("button")
                .label(item.title)
                .focusable(true)
                .hit()
                .w_full()
                .h(28.0)
                .px(7.0)
                .gap(7.0)
                .items_center()
                .radius(12.0)
                .fill(if active {
                    t.hover
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(t.hover)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut Launcher, tx: &mut Tx| choose_menu(s, index, tx))
                .child(icon(item.glyph.rune(), 13.0).color(t.muted_text))
                .child(
                    text(item.title)
                        .font(font(12.0, 500.0))
                        .color(t.text)
                        .grow(1.0),
                )
                .children(
                    item.selected
                        .then(|| icon(Icon::Check.rune(), 13.0).color(t.text)),
                ),
        );
    }
    if heading.is_empty() {
        items = items.child(
            text("No matching options")
                .font(font(12.0, 450.0))
                .color(t.muted_text)
                .padding(8.0),
        );
    }
    let search = text_input(&mode.menu_query, font(12.0, 500.0))
        .key("files-menu-search")
        .label("Filter options")
        .single_line()
        .w_full()
        .h(29.0)
        .px(8.0)
        .placeholder("Filter options…", t.muted_text)
        .color(t.text)
        .on_edit(|s: &mut Launcher| &mut s.browser_mode_mut().expect("browser is open").menu_query)
        .on_input_change(|s: &mut Launcher, _| {
            s.browser_mode_mut().expect("browser is open").menu_selected = 0;
        });
    let card = t
        .popup(col(), 16.0)
        .key("files-dropdown")
        .w(224.0)
        .padding(5.0)
        .pin(None, Some(HEADER_HEIGHT - 4.0), Some(48.0), None)
        .radius(crate::theme::MODAL_RADIUS)
        .continuous_corners()
        .transition(rune::Transition::opacity().combined(rune::Transition::offset(0.0, -4.0)))
        .on_press(|_: &mut Launcher, _: &mut Tx| {})
        .child(search)
        .child(items);
    Some(
        el().key("files-dropdown-backdrop")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .hit()
            .on_press(move |s: &mut Launcher, tx: &mut Tx| {
                s.toggle_files_menu(menu, tx);
            })
            .child(card),
    )
}

pub(super) fn results_motion(key: impl Into<String>, results: El) -> El {
    col()
        .key(key.into())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_y()
        .transition(rune::Transition::opacity().combined(rune::Transition::offset(0.0, 5.0)))
        .child(results)
}

pub(crate) fn file_name(file: &FileResult) -> String {
    file.path.file_name().map_or_else(
        || display_path(&file.path),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(super) fn browser(s: &Launcher, mode: &FileBrowser, t: &Theme) -> El {
    let surface = col().key("file-browser").w_full().h_full().min_h(0.0);
    let location_title = match &mode.location {
        _ if mode.typed_path().is_some() => "Press Enter to browse this path".into(),
        Location::Folder(_) => mode.folder().map(display_path).unwrap_or_default(),
        Location::Roots if mode.query.is_empty() => "Indexed locations".into(),
        Location::Roots => "Matching folders".into(),
        Location::Recent if mode.query.is_empty() && mode.showing_used => "Recently used".into(),
        Location::Recent if mode.query.is_empty() && mode.filter != TypeFilter::Folders => {
            "Recently modified files".into()
        }
        Location::Recent => "Files".into(),
        Location::Pinned => "Pinned files and folders".into(),
    };
    let start = mode.page_start();
    let end = mode.rows.len().min(start + MAX_SEARCH_RESULTS);
    let mut location = row().w_full().px(12.0).py(4.0).gap(8.0).items_center();
    if mode.parent().is_some() {
        location = location.child(action_button_local("files-up", "Up", false, t, |s, tx| {
            s.file_browser_up(tx);
        }));
    }
    location = location.child(
        text(location_title)
            .font(font(12.0, 550.0))
            .color(t.muted_text)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if mode.rows.len() > MAX_SEARCH_RESULTS {
        if start > 0 {
            location = location.child(action_button_local(
                "files-prev",
                "Previous",
                false,
                t,
                |s, tx| s.file_page(-1, tx),
            ));
        }
        let total = if mode.rows.len() == MAX_RESULTS {
            format!("{MAX_RESULTS}+")
        } else {
            mode.rows.len().to_string()
        };
        location = location.child(
            text(format!("{}–{end} of {total}", start + 1))
                .font(font(11.0, 500.0))
                .color(t.muted_text),
        );
        if end < mode.rows.len() {
            location = location.child(action_button_local(
                "files-next",
                "Next",
                false,
                t,
                |s, tx| s.file_page(1, tx),
            ));
        }
    }
    let mut rows = vec![location];
    if let Some(feedback) = &s.files.browser.feedback {
        rows.push(
            text(feedback.clone())
                .key("files-feedback")
                .font(font(12.0, 500.0))
                .color(t.muted_text)
                .px(12.0)
                .wrap(),
        );
    }
    if mode.rows.is_empty() {
        let message = if !s.files.prefs.enabled {
            "Enable File Search in Settings and choose folders to index."
        } else if s.files.prefs.roots.is_empty() {
            "Choose folders or drives to index in File Search settings."
        } else if mode.typed_path().is_some() {
            "Enter opens this folder if it is in your indexed locations."
        } else if let Some(error) = mode.error.as_deref().or(s.files.index_error.as_deref()) {
            error
        } else if mode.loading || s.browser_revision().is_none() {
            "Getting indexed files…"
        } else if mode.location == Location::Pinned && !s.files.browser.has_pins() {
            s.files
                .browser
                .pin_error
                .as_deref()
                .unwrap_or("Pin a file or folder from its Actions menu.")
        } else if mode.location == Location::Pinned {
            "No matching pins are available in the current index."
        } else {
            "No matching files or folders."
        };
        let mut empty = col().w_full().grow(1.0).center().px(24.0).gap(12.0).child(
            text(message.to_owned())
                .key("files-empty")
                .font(font(13.0, 500.0))
                .color(t.muted_text)
                .wrap(),
        );
        if !s.files.prefs.enabled || s.files.prefs.roots.is_empty() {
            empty = empty.child(action_button_local(
                "files-open-settings",
                "File Search Settings",
                false,
                t,
                |s, tx| {
                    s.settings.section = SECTION;
                    s.show_settings(tx);
                },
            ));
        }
        rows.push(empty);
        return surface.child(list_shell(rows));
    }
    rows.extend(
        mode.rows[start..end]
            .iter()
            .enumerate()
            .map(|(offset, file)| {
                let index = start + offset;
                let name = file_name(file);
                let selected = index == mode.selected;
                let folder = file.kind == FileKind::Directory;
                let pinned = s.file_is_pinned(&file.path);
                row()
                    .key(format!("file-row-{index}"))
                    .role("button")
                    .label(name.clone())
                    .focusable(true)
                    .hit()
                    .w_full()
                    .h(BROWSER_ROW_HEIGHT)
                    .px(10.0)
                    .gap(10.0)
                    .items_center()
                    .radius(ROW_RADIUS)
                    .fill(if selected {
                        t.tile
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover(t.hover)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut Launcher, tx: &mut Tx| {
                        s.select_feature_row(index);
                        tx.focus("feature-search", false);
                        if tx.press_clicks() >= 2 {
                            s.activate_file_row(tx);
                        }
                    })
                    .child(
                        el().size(22.0, 22.0)
                            .center()
                            .radius(7.0)
                            .fill(t.tile)
                            .child(icon(file_glyph(file).rune(), 15.0).color(t.muted_text)),
                    )
                    .child(
                        text(name)
                            .grow(1.0)
                            .min_w(0.0)
                            .font(font(13.0, if selected { 650.0 } else { 500.0 }))
                            .color(t.text)
                            .truncate(),
                    )
                    .children(pinned.then(|| icon(Icon::Pin.rune(), 12.0).color(t.muted_text)))
                    .children(folder.then(|| icon(Icon::Right.rune(), 12.0).color(t.faint)))
            }),
    );
    let list = list_shell(rows);
    let results = if let Some(file) = mode.selected() {
        split_layout_with_weights(list, metadata_pane(s, file, t), t, (4.0, 6.0))
    } else {
        list
    };
    surface.child(results_motion(
        format!(
            "browser-results-{:?}-{}-{:?}-{}-{:?}",
            mode.location,
            mode.days,
            mode.filter,
            mode.page_start(),
            s.folder_sort()
        ),
        results,
    ))
}

fn file_glyph(file: &FileResult) -> Icon {
    if file.kind == FileKind::Directory {
        return Icon::Folder;
    }
    match file
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "bmp" | "ico" | "svg" => Icon::Image,
        "mp4" | "mov" | "mkv" | "avi" | "webm" => Icon::Film,
        "mp3" | "wav" | "ogg" | "opus" | "flac" | "m4a" => Icon::Music,
        "rs" | "js" | "ts" | "py" | "html" | "css" | "json" | "toml" => Icon::Code,
        "zip" | "tar" | "gz" | "7z" | "rar" => Icon::Layers,
        _ => Icon::Doc,
    }
}

fn display_date(time: Option<std::time::SystemTime>) -> String {
    time.and_then(|time| jiff::Timestamp::from_second(unix_seconds(time)).ok())
        .map_or_else(
            || "—".into(),
            |date| date.strftime("%Y-%m-%d %H:%M UTC").to_string(),
        )
}

fn preview_surface(s: &Launcher, file: &FileResult, t: &Theme, height: f32) -> El {
    let content = s.current_file_preview(file).map(|preview| &preview.content);
    let tile = col()
        .key("file-preview-content")
        .w_full()
        .h(height)
        .min_h(height)
        .radius(ROW_RADIUS)
        .clip_rounded(ROW_RADIUS)
        .fill(t.tile);
    match content {
        Some(PreviewContent::Image(pixels)) => {
            tile.child(el().w_full().h_full().pixels_fit(pixels, SurfaceFit::Fit))
        }
        Some(PreviewContent::Text(value)) if !value.is_empty() => tile
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .padding(12.0)
            .child(
                text(value.clone())
                    .font(TextStyle::new(12.0, 450.0).lh(18.0))
                    .color(t.text)
                    .wrap(),
            ),
        other => {
            let note = match other {
                Some(PreviewContent::Message(message)) => *message,
                Some(PreviewContent::Text(_)) => "Empty text file.",
                _ if s.file_pin_is_unavailable(&file.path) => {
                    "This pin is outside the current index or is unavailable."
                }
                _ => "Loading preview…",
            };
            tile.center()
                .px(16.0)
                .gap(8.0)
                .child(icon(file_glyph(file).rune(), 34.0).color(t.muted_text))
                .child(
                    text(note)
                        .font(font(12.0, 450.0))
                        .color(t.muted_text)
                        .wrap()
                        .align(rune::Align::Center),
                )
        }
    }
}

pub(super) fn metadata_pane(s: &Launcher, file: &FileResult, t: &Theme) -> El {
    let preview = s.current_file_preview(file);
    let file_type = if file.kind == FileKind::Directory {
        "Folder".into()
    } else {
        file.path.extension().map_or_else(
            || "File".into(),
            |ext| format!("{} file", ext.to_string_lossy().to_ascii_uppercase()),
        )
    };
    let size = preview
        .and_then(|preview| preview.size)
        .map_or_else(|| "—".into(), crate::disk_usage::size);
    let where_ = file
        .path
        .parent()
        .map_or_else(|| display_path(&file.path), display_path);
    let mut details = col().w_full().min_w(0.0).gap(4.0).child(
        text("Details")
            .font(font(12.0, 600.0))
            .color(t.muted_text)
            .py(4.0),
    );
    for (label, value) in [
        ("Name", file_name(file)),
        ("Where", where_),
        ("Type", file_type),
        ("Size", size),
        (
            "Created",
            display_date(preview.and_then(|preview| preview.created)),
        ),
        (
            "Modified",
            display_date(preview.and_then(|preview| preview.modified)),
        ),
    ] {
        details = details.child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .py(4.0)
                .child(
                    text(label)
                        .font(font(11.5, 450.0))
                        .color(t.muted_text)
                        .w(62.0),
                )
                .child(
                    text(value)
                        .font(font(11.5, 550.0))
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    col()
        .key("file-metadata")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(14.0)
        .pb(FLOATING_FOOTER_CLEARANCE)
        .gap(8.0)
        .children(
            s.files
                .browser
                .feedback
                .as_deref()
                .filter(|_| s.active_feature_kind().is_none())
                .map(|message| {
                    text(message.to_owned())
                        .key("files-feedback")
                        .font(font(12.0, 500.0))
                        .color(t.text)
                        .wrap()
                }),
        )
        .child(preview_surface(s, file, t, 154.0))
        .child(details)
}

pub(super) fn quick_look(s: &Launcher, t: &Theme) -> El {
    let file = s.selected_file();
    let mut card = t
        .popup(col(), 18.0)
        .key("file-quick-look")
        .w(630.0)
        .radius(crate::theme::MODAL_RADIUS)
        .continuous_corners()
        .padding(14.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(12.0)
                .child(
                    text(file.map_or_else(|| "Quick Look".into(), file_name))
                        .font(font(15.0, 650.0))
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(action_button_local(
                    "file-preview-close",
                    "Close",
                    false,
                    t,
                    |s, tx| {
                        s.toggle_file_quick_look(tx);
                    },
                )),
        );
    if let Some(file) = file {
        card = card.child(preview_surface(s, file, t, 315.0));
    }
    modal_overlay(card)
}

pub(super) fn trash_confirmation(s: &Launcher, file: &FileResult, t: &Theme) -> El {
    let confirm = s.files.browser.trash_confirm_focused;
    modal_overlay(
        t.popup(col(), 18.0)
            .key("file-trash-dialog")
            .w(400.0)
            .padding(18.0)
            .gap(10.0)
            .radius(crate::theme::MODAL_RADIUS)
            .continuous_corners()
            .child(
                text(format!("Move {} to Trash?", file_name(file)))
                    .font(font(15.0, 650.0))
                    .color(t.text)
                    .wrap(),
            )
            .child(
                text(display_path(&file.path))
                    .font(font(12.0, 450.0))
                    .color(t.muted_text)
                    .wrap(),
            )
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .gap(8.0)
                    .child(action_button_local(
                        "file-trash-cancel",
                        "Cancel",
                        !confirm,
                        t,
                        |s, tx| s.finish_file_trash(false, tx),
                    ))
                    .child(action_button_local(
                        "file-trash-confirm",
                        "Move to Trash",
                        confirm,
                        t,
                        |s, tx| s.finish_file_trash(true, tx),
                    )),
            ),
    )
}

pub(super) fn settings_content(s: &Launcher, t: &Theme) -> El {
    let prefs = &s.files.prefs;
    let mut overview = vec![toggle_row(
        "files-enabled",
        "Index files and folders",
        "Search names, paths, and modified dates. Indexing runs locally while Ansa is running.",
        prefs.enabled,
        t,
        |s, _tx| {
            let mut prefs = s.files.prefs.clone();
            prefs.enabled = !prefs.enabled;
            s.update_file_search(prefs);
        },
    )];
    if let Some(error) = s
        .files
        .settings_error
        .as_ref()
        .or(s.files.index_error.as_ref())
    {
        overview.push(
            text(error.clone())
                .font(font(12.0, 500.0))
                .color(t.danger)
                .wrap(),
        );
    }
    let indexing = prefs.enabled && !prefs.roots.is_empty();
    let state = if !prefs.enabled {
        "Off"
    } else if prefs.roots.is_empty() {
        "Waiting for a search scope"
    } else if s.files.index_error.is_some() {
        "Needs attention"
    } else if s.files.stats.is_some() {
        "Watching for changes"
    } else {
        "Indexing…"
    };
    let mut stats = vec![stat("Status", state.to_owned(), t)];
    if let Some(scan) = s.files.stats {
        stats.extend([
            stat("Index size", format_size(scan.index.bytes), t),
            stat("Total entries", scan.index.indexed.to_string(), t),
            stat(
                "Files",
                (scan.index.indexed - scan.index.directories).to_string(),
                t,
            ),
            stat("Directories", scan.index.directories.to_string(), t),
            stat("Filesystem errors", scan.index.skipped.to_string(), t),
            stat(
                "Last scan",
                format!("{:.2}s", scan.duration.as_secs_f64()),
                t,
            ),
        ]);
        if scan.unwatched_roots != 0 {
            stats.push(stat(
                "Scopes using periodic scans",
                scan.unwatched_roots.to_string(),
                t,
            ));
        }
    }
    if indexing {
        stats.push(action_row(
            "files-rescan",
            "Refresh index",
            "Rescan",
            t,
            |s, _tx| s.restart_file_watcher(),
        ));
    }

    col()
        .w_full()
        .min_w(0.0)
        .child(section_title(
            "File Search",
            "Find files in launcher results or open Search Files for folders, previews, and pins.",
            t,
        ))
        .child(card(overview, t))
        .child(heading(
            "Search Scopes",
            "Choose a folder or select a drive’s root to index that entire drive.",
            t,
        ))
        .child(path_card(&prefs.roots, false, t))
        .child(heading(
            "Exclusions",
            "Skip specific folders and their descendants in every search scope.",
            t,
        ))
        .child(path_card(&prefs.exclusions, true, t))
        .child(heading(
            "Ignore Patterns",
            "Use globs such as *.tmp or **/node_modules/**. Paths with / are relative to each search scope.",
            t,
        ))
        .child(pattern_card(s, t))
        .child(card(
            vec![
                toggle_row(
                    "files-hidden",
                    "Include hidden files",
                    "Include dotfiles and, on Windows, items marked hidden.",
                    prefs.include_hidden,
                    t,
                    |s, _tx| {
                        let mut prefs = s.files.prefs.clone();
                        prefs.include_hidden = !prefs.include_hidden;
                        s.update_file_search(prefs);
                    },
                ),
                action_row("files-reset", "Reset to defaults", "Reset", t, |s, _tx| {
                    s.settings.file_ignore_pattern = TextEdit::new("");
                    s.update_file_search(Preferences::default())
                }),
            ],
            t,
        ))
        .child(heading(
            "Index Stats",
            "Details from the last completed scan.",
            t,
        ))
        .child(card(stats, t))
}

fn pattern_card(s: &Launcher, t: &Theme) -> El {
    let mut rows = Vec::new();
    for (index, pattern) in s.files.prefs.patterns.iter().enumerate() {
        let remove = pattern.clone();
        rows.push(action_row(
            format!("files-remove-pattern-{index}"),
            pattern,
            "Remove",
            t,
            move |s, _tx| {
                let mut prefs = s.files.prefs.clone();
                prefs.patterns.retain(|current| current != &remove);
                s.update_file_search(prefs);
            },
        ));
    }
    rows.push(
        row()
            .w_full()
            .gap(10.0)
            .items_center()
            .child(
                text_input(&s.settings.file_ignore_pattern, font(13.0, 450.0))
                    .on_edit(|s: &mut Launcher| &mut s.settings.file_ignore_pattern)
                    .key("files-pattern-input")
                    .label("Ignore pattern")
                    .single_line()
                    .grow(1.0)
                    .px(8.0)
                    .py(6.0)
                    .h(30.0)
                    .radius(6.0)
                    .fill(t.surface_raised)
                    .color(t.text)
                    .placeholder("Add pattern…", t.muted_text),
            )
            .child(action_button_local(
                "files-add-pattern",
                "Add",
                false,
                t,
                |s, _tx| {
                    add_ignore_pattern(s);
                },
            )),
    );
    card(rows, t)
}

pub(crate) fn add_ignore_pattern(s: &mut Launcher) {
    let pattern = s.settings.file_ignore_pattern.text.trim();
    if pattern.is_empty() {
        return;
    }
    let mut prefs = s.files.prefs.clone();
    prefs.patterns.push(pattern.to_owned());
    prefs.patterns.sort_unstable();
    prefs.patterns.dedup();
    s.update_file_search(prefs);
    if s.files.settings_error.is_none() {
        s.settings.file_ignore_pattern.replace_text("");
    }
}

fn path_card(paths: &[PathBuf], excluded: bool, t: &Theme) -> El {
    let (id, add, empty) = if excluded {
        (
            "files-add-exclusion",
            "Add excluded folders…",
            "No excluded folders",
        )
    } else {
        (
            "files-add-scope",
            "Add folders or drives…",
            "No search scopes selected",
        )
    };
    let mut rows = Vec::new();
    if paths.is_empty() {
        rows.push(text(empty).font(font(12.0, 450.0)).color(t.muted_text));
    }
    for (index, path) in paths.iter().enumerate() {
        let path = path.clone();
        rows.push(action_row(
            format!("{id}-remove-{index}"),
            &display_path(&path),
            "Remove",
            t,
            move |s, _tx| {
                let mut prefs = s.files.prefs.clone();
                settings_paths(&mut prefs, excluded).retain(|value| value != &path);
                s.update_file_search(prefs);
            },
        ));
    }
    rows.push(action_row(id, add, "Choose…", t, move |_, tx| {
        pick_paths(tx, excluded)
    }));
    card(rows, t)
}

fn pick_paths(tx: &mut Tx, excluded: bool) {
    let options = FileDialogOptions {
        title: if excluded {
            "Exclude folders from File Search"
        } else {
            "Choose folders or drives to index"
        }
        .into(),
        add_to_recent: false,
        ..Default::default()
    };
    tx.open_folders(options, move |s: &mut Launcher, result, _tx| match result {
        Ok(Some(paths)) => {
            if paths
                .iter()
                .any(|path| !path.is_absolute() || path.to_str().is_none())
            {
                s.files.settings_error =
                    Some("Choose absolute paths that can be saved as Unicode.".into());
                return;
            }
            let mut prefs = s.files.prefs.clone();
            let list = settings_paths(&mut prefs, excluded);
            list.extend(paths);
            list.sort_unstable();
            list.dedup();
            s.update_file_search(prefs);
        }
        Ok(None) => {}
        Err(error) => s.files.settings_error = Some(format!("Folder picker failed: {error}")),
    });
}

fn settings_paths(prefs: &mut Preferences, excluded: bool) -> &mut Vec<PathBuf> {
    if excluded {
        &mut prefs.exclusions
    } else {
        &mut prefs.roots
    }
}

fn font(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn heading(title: &str, detail: &str, t: &Theme) -> El {
    col()
        .pt(12.0)
        .pb(6.0)
        .gap(3.0)
        .child(text(title.to_owned()).font(font(13.0, 600.0)).color(t.text))
        .child(
            text(detail.to_owned())
                .font(font(11.0, 450.0))
                .color(t.muted_text)
                .wrap(),
        )
}

fn stat(label: &str, value: String, t: &Theme) -> El {
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(12.0)
        .child(
            text(label.to_owned())
                .font(font(12.0, 450.0))
                .color(t.muted_text),
        )
        .child(text(value).font(font(12.0, 500.0)).color(t.text))
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{:.0} KiB", bytes as f64 / 1_024.0)
    }
}

use std::path::PathBuf;

use rune::{El, FileDialogOptions, TextEdit, TextStyle, Tx, col, row, text, text_input};

use crate::Launcher;
use crate::file_search::{Preferences, display_path};
use crate::theme::Theme;

use super::FeatureView;
use super::settings::{action_button_local, action_row, card, section_title, toggle_row};

pub(crate) const SECTION: usize = crate::settings::FILE_SEARCH_SECTION_INDEX;

pub(crate) const VIEW: FeatureView = FeatureView {
    id: "files",
    title: "File Search",
    record_kind: Some("feature.file-search"),
    state: "Indexed filenames and paths",
    owner: "views/files.rs",
};

pub(super) fn settings_content(s: &Launcher, t: &Theme) -> El {
    let prefs = &s.files.prefs;
    let mut overview = vec![toggle_row(
        "files-enabled",
        "Index files and folders",
        "Search names and paths from the launcher. Indexing runs locally while Ansa is running.",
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
            "Indexed files and folders appear below apps, commands and extensions.",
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

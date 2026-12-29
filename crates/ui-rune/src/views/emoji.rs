use ansa_core::action_panel::ActionId;
use rune::{Cursor, El, ScrollSpec, Tx, col, el, icon, row, spacer, text};

use super::launcher::{mono, sans, selection_fill};
use crate::Launcher;
use crate::emoji::{COLUMNS, Category, GRID, Picker, row_key};
use crate::icons::Icon;
use crate::platform_ui;
use crate::theme::{CHIP_RADIUS, FLOATING_FOOTER_CLEARANCE, ROW_RADIUS, Theme};

pub(crate) fn view(picker: &Picker, t: &Theme) -> El {
    let mut pane = col()
        .key("emoji-picker")
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(16.0);
    if !picker.searching {
        let tabs = row()
            .key("emoji-categories")
            .role("tablist")
            .gap(4.0)
            .h(34.0)
            .items_center()
            .children(Category::TABS.into_iter().map(|(category, label)| {
                let selected = category == picker.category;
                row()
                    .key(format!("emoji-tab-{label}"))
                    .role("tab")
                    .label(category.title())
                    .help(category.title())
                    .a11y_selected(selected)
                    .hit()
                    .h(28.0)
                    .px(10.0)
                    .center()
                    .radius(CHIP_RADIUS)
                    .fill(selection_fill(*t, t.glass, selected))
                    .hover(t.hover)
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut Launcher, tx: &mut Tx| s.emoji_category(category, tx))
                    .child(
                        text(label)
                            .font(sans(12.0, if selected { 600.0 } else { 500.0 }))
                            .color(if selected { t.text } else { t.muted_text }),
                    )
            }));
        pane = pane.child(tabs);
    }

    let title = if picker.searching {
        "Search Results"
    } else {
        picker.category.title()
    };
    let keys = if picker.searching {
        ""
    } else {
        "Tab  Categories    "
    };
    pane = pane.child(
        row()
            .w_full()
            .h(38.0)
            .gap(8.0)
            .items_center()
            .child(text(title).font(sans(13.0, 620.0)).color(t.text))
            .child(
                text(picker.items.len().to_string())
                    .font(mono(11.0, 500.0))
                    .color(t.muted_text),
            )
            .child(spacer())
            .child(
                text(format!(
                    "{keys}↑ ↓ ← →  Navigate    {}  Copy",
                    platform_ui::enter_key()
                ))
                .font(sans(11.0, 500.0))
                .color(t.muted_text),
            ),
    );
    if let Some(notice) = &picker.notice {
        pane = pane.child(
            text(notice.clone())
                .font(sans(12.0, 500.0))
                .color(t.muted_text)
                .wrap(),
        );
    }

    if picker.items.is_empty() {
        let (title, hint) = match (&picker.error, picker.searching, picker.category) {
            (Some(error), _, _) => ("Emoji unavailable", error.as_str()),
            (_, false, Category::Pinned) => (
                "No pinned emoji",
                "Select any emoji and choose Pin Emoji in Actions.",
            ),
            (_, false, Category::Recent) => {
                ("No recent emoji", "Emoji you copy or paste appear here.")
            }
            _ => (
                "No matching emoji",
                "Try a different name, keyword, or symbol.",
            ),
        };
        return pane.child(
            col()
                .w_full()
                .grow(1.0)
                .center()
                .gap(8.0)
                .pb(FLOATING_FOOTER_CLEARANCE)
                .child(icon(Icon::Sparkles.rune(), 23.0).color(t.muted_text))
                .child(text(title).font(sans(15.0, 600.0)).color(t.text))
                .child(
                    text(hint.to_owned())
                        .font(sans(12.0, 500.0))
                        .color(t.muted_text),
                ),
        );
    }

    let rows = picker
        .items
        .chunks(COLUMNS)
        .enumerate()
        .map(|(row_index, items)| {
            row()
                .key(row_key(row_index))
                .gap(6.0)
                .children(items.iter().enumerate().map(|(column, &item)| {
                    let index = row_index * COLUMNS + column;
                    let selected = index == picker.selected;
                    let mut cell = el()
                        .key(format!("emoji-cell-{index}"))
                        .role("button")
                        .label(item.accessible_name())
                        .help(item.name())
                        .a11y_selected(selected)
                        .hit()
                        .w(77.0)
                        .h(51.0)
                        .center()
                        .radius(ROW_RADIUS)
                        .fill(selection_fill(*t, t.glass, selected))
                        .hover(t.hover)
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut Launcher, tx: &mut Tx| {
                            if let Some(picker) = &mut s.emoji {
                                picker.selected = index;
                                s.emoji_action(ActionId::Primary, tx);
                            }
                        })
                        .on_secondary_press(move |s: &mut Launcher, _, tx: &mut Tx| {
                            if let Some(picker) = &mut s.emoji {
                                picker.selected = index;
                                s.panel = None;
                                crate::input::toggle_actions(s, tx);
                            }
                        })
                        .child(glyph(item.grapheme(), 28.0, t));
                    if picker.is_pinned(item) {
                        cell = cell.child(
                            icon(Icon::Pin.rune(), 10.0)
                                .color(t.muted_text)
                                .pin(None, Some(6.0), Some(7.0), None)
                                .inert(),
                        );
                    }
                    cell
                }))
        });
    pane.child(
        col()
            .key(GRID)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(4.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .pb(FLOATING_FOOTER_CLEARANCE)
            .scroll_margin(FLOATING_FOOTER_CLEARANCE)
            .children(rows),
    )
}

pub(super) fn glyph(value: &str, size: f32, t: &Theme) -> El {
    text(value.to_owned())
        .font(sans(size, 400.0).lh(size + 10.0))
        .color(t.text)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::{Launcher, app, emoji, theme};

    #[test]
    fn keyboard_selection_scrolls_the_grid_row_above_the_footer() {
        let dir = tempfile::tempdir().unwrap();
        let args = app::LaunchArgs {
            data_dir: dir.path().to_owned(),
            data_dir_overridden: false,
            demo: false,
            light: false,
            glass: false,
            startup_smoke: true,
            interaction_smoke: false,
            a11y_fixture: false,
            setup_requested: false,
            fixture_run: true,
        };
        let app = rune::App::new(app::main_spec());
        let handle = app.handle();
        let init = handle.clone();
        let size = (
            theme::WIDTH + 2.0 * theme::SHELL_MARGIN,
            theme::HEADER_HEIGHT + theme::CONTENT_HEIGHT + 2.0 * theme::SHELL_MARGIN,
        );
        let mut runtime = app
            .init(move || Launcher::new(init, args, Arc::new(Mutex::new(None))))
            .headless_runtime(size, rune::Env::new(true, 1.25));
        handle.update(|launcher, tx| {
            launcher.setup = None;
            launcher.query = rune::TextEdit::new("emoji");
            launcher.on_query_changed(tx);
            assert!(launcher.emoji.is_none());
            assert_eq!(
                launcher.engine.selected().unwrap().id.as_str(),
                emoji::COMMAND_ID
            );
            crate::input::activate(launcher, tx);
            let picker = launcher
                .emoji
                .as_ref()
                .expect("the emoji command opens the picker");
            assert!(launcher.query.text.is_empty());
            assert_eq!(picker.category, emoji::Category::All);
            assert_eq!(
                picker.items.len(),
                ansa_emoji::dataset().unwrap().entry_count()
            );
        });
        runtime.frame(0.0);
        handle.update(|launcher, tx| {
            let picker = launcher.emoji.as_mut().unwrap();
            for _ in 0..9 {
                picker.move_selection(emoji::COLUMNS as isize, tx);
            }
        });
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        let elements = runtime.elements();
        let bounds = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let [_, grid_top, _, grid_height] = bounds(emoji::GRID);
        let [_, footer_top, _, footer_height] = bounds("floating-search");
        let [_, row_top, _, row_height] = bounds(&emoji::row_key(9));
        assert!(grid_top + grid_height >= footer_top + footer_height);
        assert!(
            row_top >= grid_top - 1.0 && row_top + row_height <= footer_top + 1.0,
            "selected row at {row_top}..{} should be inside the grid and above the footer at {footer_top}",
            row_top + row_height,
        );
    }
}

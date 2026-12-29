use ansa_alpha::{DailyDriver, FeatureRecordKind};
use ansa_clipboard::{ClipboardContent, InsertionOutcome};
use ansa_core::action_panel::{ActionEntry, ActionId, PanelTarget};
use ansa_domain::{Command, CommandId, CommandKind};
use ansa_emoji::{Collections, Entry, Variant};
use rune::{TextEdit, Tx};
use serde::Deserialize;

use crate::Launcher;
use crate::features::{format_insertion_outcome, run_insertion_paste};

pub(crate) const COMMAND_ID: &str = "emoji:picker";
pub(crate) const COLUMNS: usize = 10;
pub(crate) const GRID: &str = "emoji-grid";
const RECORD: FeatureRecordKind = FeatureRecordKind::Emoji;
const COLLECTIONS: &str = "collections";

pub(crate) fn command() -> Command {
    Command::new(
        CommandId::new(COMMAND_ID).expect("static command ID"),
        "Search Emoji & Symbols",
        CommandKind::Feature {
            namespace: "emoji".to_owned(),
        },
    )
    .with_subtitle("Browse, copy, and paste emoji and symbols")
    .with_alias("emoji")
    .with_keywords(["emoji picker", "emojis", "symbols", "smileys"])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Category {
    #[default]
    All,
    Pinned,
    Recent,
    Group(&'static str),
}

impl Category {
    pub(crate) const TABS: [(Self, &str); 12] = [
        (Self::All, "All"),
        (Self::Pinned, "Pinned"),
        (Self::Recent, "Recent"),
        (Self::Group("Smileys & Emotion"), "Smileys"),
        (Self::Group("People & Body"), "People"),
        (Self::Group("Animals & Nature"), "Nature"),
        (Self::Group("Food & Drink"), "Food"),
        (Self::Group("Travel & Places"), "Travel"),
        (Self::Group("Activities"), "Activities"),
        (Self::Group("Objects"), "Objects"),
        (Self::Group("Symbols"), "Symbols"),
        (Self::Group("Flags"), "Flags"),
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::All => "All Emoji & Symbols",
            Self::Pinned => "Pinned",
            Self::Recent => "Recently Used",
            Self::Group(group) => group,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Item {
    pub entry: &'static Entry,
    variant: Option<&'static Variant>,
}

impl Item {
    pub(crate) fn grapheme(self) -> &'static str {
        self.variant.map_or(self.entry.base(), Variant::grapheme)
    }

    pub(crate) fn name(self) -> &'static str {
        self.variant.map_or(self.entry.name(), Variant::name)
    }

    pub(crate) fn accessible_name(self) -> &'static str {
        self.variant
            .map_or(self.entry.accessible_name(), Variant::accessible_name)
    }

    fn recent_id(self) -> String {
        match self.variant {
            Some(variant) => format!("{}/{}", self.entry.id(), variant.grapheme()),
            None => self.entry.id().to_owned(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Picker {
    pub dedicated: bool,
    pub category: Category,
    pub items: Vec<Item>,
    pub selected: usize,
    pub searching: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    collections: Collections,
    revision: Option<u64>,
}

impl Picker {
    fn open(driver: Option<&DailyDriver>, dedicated: bool) -> Self {
        let mut picker = Self {
            dedicated,
            ..Self::default()
        };
        if let Some(driver) = driver
            && let Err(error) = picker.load_collections(driver)
        {
            picker.notice = Some(format!("Couldn't load emoji collections: {error}"));
        }
        picker
    }

    fn load_collections(&mut self, driver: &DailyDriver) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Saved {
            recents: Vec<String>,
            favorites: Vec<String>,
        }

        let record = driver
            .get_feature_record(RECORD, COLLECTIONS)
            .map_err(|error| error.to_string())?;
        if let Some(record) = record {
            let saved: Saved =
                serde_json::from_str(&record.payload_json).map_err(|error| error.to_string())?;
            for id in saved
                .recents
                .into_iter()
                .take(ansa_emoji::MAX_RECENTS)
                .rev()
            {
                self.collections.record_recent(id);
            }
            for id in saved
                .favorites
                .into_iter()
                .take(ansa_emoji::MAX_FAVORITES)
                .rev()
            {
                if !self.collections.is_favorite(&id) {
                    self.collections.toggle_favorite(&id);
                }
            }
            self.revision = Some(record.revision);
        }
        Ok(())
    }

    fn save_collections(&mut self, driver: Option<&DailyDriver>) -> Result<(), String> {
        let Some(driver) = driver else {
            return Ok(());
        };
        let payload = serde_json::json!({
            "recents": self.collections.recents(),
            "favorites": self.collections.favorites(),
        })
        .to_string();
        let record = match self.revision {
            Some(revision) => driver.update_feature_record(RECORD, COLLECTIONS, &payload, revision),
            None => driver.create_feature_record(RECORD, COLLECTIONS, &payload),
        }
        .map_err(|error| error.to_string())?;
        self.revision = Some(record.revision);
        Ok(())
    }

    fn refresh(&mut self, query: &str) {
        let query = query.trim();
        self.searching = !query.is_empty();
        self.selected = 0;
        match self.results(query) {
            Ok(items) => {
                self.items = items;
                self.error = None;
            }
            Err(error) => {
                self.items.clear();
                self.error = Some(error.to_string());
            }
        }
    }

    fn results(&self, query: &str) -> Result<Vec<Item>, ansa_emoji::DatasetError> {
        let dataset = ansa_emoji::dataset()?;
        if self.searching {
            return Ok(ansa_emoji::search(query, ansa_emoji::MAX_RESULTS)?
                .into_iter()
                .map(|hit| Item {
                    entry: hit.entry,
                    variant: hit.entry.variants().iter().find(|v| v.grapheme() == query),
                })
                .collect());
        }
        let entries: Vec<_> = match self.category {
            Category::All => dataset.entries().iter().collect(),
            Category::Group(group) => dataset
                .entries()
                .iter()
                .filter(|e| e.group() == group)
                .collect(),
            Category::Pinned => self
                .collections
                .favorites()
                .iter()
                .filter_map(|id| dataset.find(id))
                .collect(),
            Category::Recent => {
                return Ok(self
                    .collections
                    .recents()
                    .iter()
                    .filter_map(|id| {
                        let (entry_id, grapheme) = id.split_once('/').unwrap_or((id, ""));
                        let entry = dataset.find(entry_id)?;
                        let variant = entry.variants().iter().find(|v| v.grapheme() == grapheme);
                        Some(Item { entry, variant })
                    })
                    .collect());
            }
        };
        Ok(entries
            .into_iter()
            .map(|entry| Item {
                entry,
                variant: None,
            })
            .collect())
    }

    pub(crate) fn selected_item(&self) -> Option<Item> {
        self.items.get(self.selected).copied()
    }

    pub(crate) fn is_pinned(&self, item: Item) -> bool {
        self.collections.is_favorite(item.entry.id())
    }

    fn select(&mut self, index: usize, tx: &mut Tx) {
        self.selected = index.min(self.items.len().saturating_sub(1));
        tx.scroll_into_view_in(GRID, row_key(self.selected / COLUMNS));
    }

    pub(crate) fn select_edge(&mut self, first: bool, tx: &mut Tx) {
        self.select(
            if first {
                0
            } else {
                self.items.len().saturating_sub(1)
            },
            tx,
        );
    }

    pub(crate) fn move_selection(&mut self, step: isize, tx: &mut Tx) {
        let next = self.selected.saturating_add_signed(step);
        if step == -(COLUMNS as isize) && self.selected < COLUMNS {
            return;
        }
        if step == COLUMNS as isize
            && self.selected / COLUMNS == self.items.len().saturating_sub(1) / COLUMNS
        {
            return;
        }
        self.select(next, tx);
    }
}

pub(crate) fn row_key(row: usize) -> String {
    format!("emoji-row-{row}")
}

impl Launcher {
    pub(crate) fn open_emoji(&mut self, tx: &mut Tx) {
        self.query = TextEdit::new("");
        self.query.focused = true;
        self.emoji = None;
        self.refresh_emoji("", true, tx);
        tx.focus("search", false);
    }

    pub(crate) fn close_emoji(&mut self, tx: &mut Tx) {
        self.emoji = None;
        self.query = TextEdit::new("");
        self.query.focused = true;
        self.status = "Ready".to_owned();
        self.on_query_changed(tx);
        tx.focus("search", false);
    }

    pub(crate) fn refresh_emoji(&mut self, query: &str, dedicated: bool, tx: &mut Tx) {
        self.leave_feature_mode();
        self.panel = None;
        self.detail = None;
        self.engine.set_query("");
        let picker = self
            .emoji
            .get_or_insert_with(|| Picker::open(self.driver.as_ref(), dedicated));
        picker.refresh(query);
        picker.select(0, tx);
        self.sync_window_height(tx);
    }

    pub(crate) fn emoji_category(&mut self, category: Category, tx: &mut Tx) {
        if let Some(picker) = self.emoji.as_mut().filter(|picker| !picker.searching) {
            picker.category = category;
            picker.refresh("");
            picker.select(0, tx);
            tx.focus("search", false);
        }
    }

    pub(crate) fn emoji_cycle_category(&mut self, backwards: bool, tx: &mut Tx) {
        if let Some(picker) = self.emoji.as_ref() {
            let index = Category::TABS
                .iter()
                .position(|(category, _)| *category == picker.category)
                .unwrap_or(0);
            let count = Category::TABS.len();
            let next = if backwards {
                (index + count - 1) % count
            } else {
                (index + 1) % count
            };
            self.emoji_category(Category::TABS[next].0, tx);
        }
    }

    pub(crate) fn emoji_actions(&self) -> Option<(PanelTarget, Vec<ActionEntry>)> {
        let picker = self.emoji.as_ref()?;
        let item = picker.selected_item()?;
        let target = PanelTarget::Command {
            id: CommandId::from_parts("emoji-item", item.entry.id()).ok()?,
            token: self.engine.query_token(),
        };
        let mut entries = vec![
            ActionEntry::new(ActionId::Primary, "Copy Emoji"),
            ActionEntry::new(ActionId::EmojiPaste, "Paste to Previous App")
                .with_shortcut("Ctrl+Enter"),
            ActionEntry::new(
                ActionId::ToggleFavorite,
                if picker.is_pinned(item) {
                    "Unpin Emoji"
                } else {
                    "Pin Emoji"
                },
            )
            .with_shortcut("Ctrl+F"),
        ];
        for (index, variant) in item.entry.variants().iter().enumerate() {
            // The action panel already names the base emoji in its header.
            let name = variant.name();
            let label = name.split_once(": ").map_or(name, |(_, detail)| detail);
            let label = label.strip_suffix(" skin tone").unwrap_or(label);
            entries.push(ActionEntry::new(
                ActionId::EmojiCopyVariant(index),
                format!("Copy {} {label}", variant.grapheme()),
            ));
        }
        if !picker.collections.recents().is_empty() {
            entries.push(ActionEntry::new(
                ActionId::EmojiClearRecents,
                "Clear Recently Used",
            ));
        }
        Some((target, entries))
    }

    pub(crate) fn emoji_action(&mut self, action: ActionId, tx: &mut Tx) {
        let Some(picker) = self.emoji.as_mut() else {
            return;
        };
        match action {
            ActionId::ToggleFavorite | ActionId::EmojiClearRecents => {
                let selected = picker.selected;
                let previous = picker.collections.clone();
                let message = if action == ActionId::ToggleFavorite {
                    let Some(item) = picker.selected_item() else {
                        return;
                    };
                    if picker.collections.toggle_favorite(item.entry.id()) {
                        "Emoji pinned"
                    } else {
                        "Emoji unpinned"
                    }
                } else {
                    picker.collections.clear_recents();
                    "Recently used emoji cleared"
                };
                picker.notice = Some(match picker.save_collections(self.driver.as_ref()) {
                    Ok(()) => message.to_owned(),
                    Err(error) => {
                        picker.collections = previous;
                        format!("Couldn't save emoji collections: {error}")
                    }
                });
                if !picker.searching {
                    picker.refresh("");
                    picker.select(selected, tx);
                }
            }
            ActionId::Primary | ActionId::EmojiPaste | ActionId::EmojiCopyVariant(_) => {
                let Some(mut item) = picker.selected_item() else {
                    return;
                };
                if let ActionId::EmojiCopyVariant(index) = action {
                    let Some(variant) = item.entry.variants().get(index) else {
                        return;
                    };
                    item.variant = Some(variant);
                }
                self.activate_emoji(item, action == ActionId::EmojiPaste, tx);
            }
            _ => {}
        }
    }

    fn activate_emoji(&mut self, item: Item, paste: bool, tx: &mut Tx) {
        let subject = format!("{} {}", item.grapheme(), item.name());
        let (message, used, close) =
            if paste && let Some(target) = self.local.insertion_target.clone() {
                let value = item.grapheme().to_owned();
                self.expect_clipboard_replay(&ClipboardContent::Text(value.clone()));
                match run_insertion_paste(value, Some(target), true, self.native_hwnd()) {
                    Ok(outcome) => {
                        // A native host can send a paste without being able to read
                        // it back. Leave focus with the destination in that case too.
                        let close = matches!(
                            outcome,
                            InsertionOutcome::Inserted { .. } | InsertionOutcome::Unverified { .. }
                        );
                        (
                            format_insertion_outcome(&outcome, &subject),
                            outcome.copied(),
                            close,
                        )
                    }
                    Err(error) => (format!("Couldn't copy emoji: {error}"), false, false),
                }
            } else {
                match self.copy_text(item.grapheme()) {
                    Ok(()) if paste => (
                        format!("{subject} copied · no previous app available"),
                        true,
                        false,
                    ),
                    Ok(()) => (format!("{subject} copied"), true, true),
                    Err(error) => (format!("Couldn't copy emoji: {error}"), false, false),
                }
            };
        self.status.clone_from(&message);
        if let Some(picker) = &mut self.emoji {
            picker.notice = Some(message);
            if used {
                picker.collections.record_recent(item.recent_id());
                if !picker.searching && picker.category == Category::Recent {
                    picker.refresh("");
                    picker.select(0, tx);
                }
                if let Err(error) = picker.save_collections(self.driver.as_ref()) {
                    picker.notice =
                        Some(format!("{} · Couldn't save recents: {error}", self.status));
                }
            }
        }
        if close {
            self.dismiss(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_reaches_every_category_and_search_preserves_exact_variants() {
        let dataset = ansa_emoji::dataset().unwrap();
        let mut picker = Picker::default();
        picker.refresh("");
        assert_eq!(picker.items.len(), dataset.entry_count());
        for (category, _) in Category::TABS {
            if let Category::Group(group) = category {
                picker.category = category;
                picker.refresh("");
                assert!(!picker.items.is_empty(), "{group} should be browsable");
                assert!(picker.items.iter().all(|item| item.entry.group() == group));
            }
        }
        picker.refresh("👋🏽");
        let item = picker.selected_item().unwrap();
        assert_eq!(item.grapheme(), "👋🏽");
        assert!(!item.accessible_name().is_empty());
        assert!(picker.items.len() <= ansa_emoji::MAX_RESULTS);
        picker.refresh("no-match-00000000");
        assert!(picker.selected_item().is_none());
    }

    #[test]
    fn pins_and_recents_round_trip_independently() {
        let dir = tempfile::tempdir().unwrap();
        let driver = DailyDriver::open_storage_only(dir.path()).unwrap();
        let mut picker = Picker::open(Some(&driver), true);
        assert!(picker.collections.toggle_favorite("red-heart"));
        picker.refresh("👋🏽");
        picker
            .collections
            .record_recent(picker.selected_item().unwrap().recent_id());
        picker.save_collections(Some(&driver)).unwrap();

        let mut picker = Picker::open(Some(&driver), true);
        picker.category = Category::Pinned;
        picker.refresh("");
        assert_eq!(picker.selected_item().unwrap().grapheme(), "❤️");
        picker.category = Category::Recent;
        picker.refresh("");
        assert_eq!(picker.selected_item().unwrap().grapheme(), "👋🏽");

        picker.collections.clear_recents();
        picker.save_collections(Some(&driver)).unwrap();
        let picker = Picker::open(Some(&driver), true);
        assert!(picker.collections.recents().is_empty());
        assert!(picker.collections.is_favorite("red-heart"));
    }
}

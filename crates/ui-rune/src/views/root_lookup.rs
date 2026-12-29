use rune::{Cursor, El, Tx, col, el, row, spacer, text};

use crate::Launcher;
use crate::root_lookup::{Query, Snapshot};
use crate::theme::{CARD_RADIUS, ROW_RADIUS, Theme};

use super::launcher::sans;

pub(super) fn card(query: &Query, result: Option<&Result<Snapshot, &'static str>>, t: Theme) -> El {
    let title = match result {
        Some(Ok(result)) => result.title.as_str(),
        _ => query.title(),
    };
    let caption = |label: &str| {
        text(label.to_owned())
            .font(sans(12.0, 550.0))
            .color(t.muted_text)
    };
    let mut card = col()
        .key("root-lookup")
        .w_full()
        .padding(20.0)
        .gap(10.0)
        .radius(CARD_RADIUS)
        .fill(t.surface)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(12.0)
                .child(caption(query.category()))
                .child(spacer())
                .child(
                    row()
                        .key("root-lookup-details")
                        .role("button")
                        .label("Open details")
                        .focusable(true)
                        .hit()
                        .cursor(Cursor::Pointer)
                        .px(8.0)
                        .py(4.0)
                        .radius(ROW_RADIUS)
                        .hover(t.hover)
                        .child(caption("Open details ↗"))
                        .on_press(|s: &mut Launcher, _: &mut Tx| s.open_root_lookup_details()),
                ),
        );
    card = card.child(
        text(title.to_owned())
            .font(sans(17.0, 600.0))
            .color(t.text)
            .truncate(),
    );
    match result {
        Some(Ok(result)) => {
            card = card
                .child(
                    text(result.headline.clone())
                        .font(sans(38.0, 550.0))
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(result.subtitle.clone())
                        .font(sans(13.0, 500.0))
                        .color(t.muted_text),
                );
            let mut facts = row().w_full().gap(8.0);
            for (label, value) in &result.facts {
                facts = facts.child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .padding(12.0)
                        .gap(4.0)
                        .radius(ROW_RADIUS)
                        .fill(t.tile)
                        .child(caption(label))
                        .child(
                            text(value.clone())
                                .font(sans(13.0, 550.0))
                                .color(t.text)
                                .wrap(),
                        ),
                );
            }
            if !result.facts.is_empty() {
                card = card.child(el().h(2.0)).child(facts);
            }
            card.child(caption(result.source))
        }
        Some(Err(message)) => card.child(
            text(*message)
                .font(sans(14.0, 500.0))
                .color(t.muted_text)
                .wrap(),
        ),
        None => card.child(caption("Looking up…")),
    }
}

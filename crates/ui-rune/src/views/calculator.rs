use ansa_core::action_panel::ActionId;
use ansa_core::inline_calculator::{Answer, Conversion, ResultCard, TimeFace};
use rune::{Color, Cursor, Drag, El, Phase, Shape, Tx, canvas_with, col, el, row, spacer, text};

use super::launcher::{mono, sans};
use crate::Launcher;
use crate::icons::Icon;
use crate::theme::{
    CALCULATOR_CARD_HEIGHT, CARD_RADIUS, CONVERSION_CARD_HEIGHT, ROW_HEIGHT, ROW_RADIUS,
    TIME_CONVERSION_CARD_HEIGHT, Theme,
};

pub(super) fn card(s: &Launcher, t: Theme) -> El {
    if let Some(time) = &s.calculator.time {
        return conversion_row(
            time_card(0, time.face(0), time.offset_label(0), t),
            time_card(1, time.face(1), time.offset_label(1), t),
            t,
        );
    }
    let Some(result) = &s.calculator.card else {
        return el();
    };
    if let ResultCard::Answer(answer) = result
        && let Some(conversion) = &answer.conversion
    {
        return conversion_card(s, answer, conversion, t);
    }
    let answer = match result {
        ResultCard::Answer(answer) => answer,
        ResultCard::RatesNeeded => {
            return status_card(
                "Exchange rates",
                s.calculator
                    .rates_note()
                    .unwrap_or_else(|| "Exchange rates required".into()),
                t.muted_text,
                t,
            );
        }
        ResultCard::CurrencyTargetNeeded => {
            return status_card(
                "Currency conversion",
                "Enter a target currency, such as USD or EUR.".into(),
                t.muted_text,
                t,
            );
        }
        ResultCard::Error(error) => {
            return status_card("Calculator", error.clone(), t.danger, t);
        }
    };
    let expression = crate::calculator::calculator_expression(&s.query.text);
    let mut left = col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(5.0)
        .child(
            text("Expression")
                .font(sans(11.0, 600.0))
                .color(t.muted_text),
        )
        .child(
            text(expression.to_owned())
                .font(mono(17.0, 500.0))
                .color(t.text)
                .truncate(),
        );
    if let Some(note) = s.calculator.rates_note() {
        left = left.child(text(note).font(sans(11.0, 450.0)).color(t.muted_text));
    }
    let mut right = row()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .justify_end();
    if let Some([r, g, b, a]) = answer.color {
        let rgb = u32::from_be_bytes([0, r, g, b]);
        right = right.child(
            el().size(32.0, 32.0)
                .radius(8.0)
                .fill(Color::srgb(rgb).alpha(f32::from(a) / 255.0)),
        );
    }
    right = right.child(
        col()
            .shrink()
            .min_w(0.0)
            .gap(4.0)
            .items_end()
            .child(
                text(answer.label)
                    .font(sans(11.0, 600.0))
                    .color(t.muted_text),
            )
            .child(
                text(answer.display.clone())
                    .font(mono(30.0, 550.0))
                    .color(t.text)
                    .truncate(),
            ),
    );
    row()
        .key("calculator")
        .w_full()
        .min_h(CALCULATOR_CARD_HEIGHT)
        .padding(16.0)
        .gap(16.0)
        .items_center()
        .radius(CARD_RADIUS)
        .fill(if s.calculator.selected {
            t.surface_raised
        } else {
            t.surface
        })
        .child(left)
        .child(right)
        .role("button")
        .label("Copy calculator answer")
        .focusable(true)
        .hit()
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut Launcher, tx: &mut Tx| {
            s.calculator.selected = true;
            s.calculator_action(ActionId::Primary, tx);
        })
}

fn status_card(title: &'static str, message: String, color: Color, t: Theme) -> El {
    col()
        .key("calculator")
        .w_full()
        .min_h(CALCULATOR_CARD_HEIGHT)
        .padding(16.0)
        .gap(6.0)
        .justify_center()
        .radius(CARD_RADIUS)
        .fill(t.surface)
        .child(text(title).font(sans(12.0, 600.0)).color(t.muted_text))
        .child(text(message).font(sans(15.0, 500.0)).color(color).wrap())
}

fn conversion_row(left: El, right: El, t: Theme) -> El {
    row()
        .key("calculator")
        .w_full()
        .items_center()
        .gap(8.0)
        .child(left)
        .child(
            el().w(48.0)
                .center()
                .a11y_hidden()
                .child(rune::icon(&crate::icons::ARROW_RIGHT_LEFT_3, 22.0).color(t.muted_text)),
        )
        .child(right)
}

fn conversion_card(s: &Launcher, answer: &Answer, conversion: &Conversion, t: Theme) -> El {
    conversion_row(
        conversion_side(
            &conversion.source_unit,
            "From",
            &conversion.source,
            conversion.rates[0].as_deref(),
            s.calculator.selected,
            t,
        ),
        conversion_side(
            &conversion.target_unit,
            "To",
            &answer.display,
            conversion.rates[1].as_deref(),
            s.calculator.selected,
            t,
        ),
        t,
    )
    .role("button")
    .label(format!(
        "Copy {}. Converted from {}",
        answer.display, conversion.source
    ))
    .help(s.calculator.rates_note().unwrap_or_default())
    .focusable(true)
    .hit()
    .cursor(Cursor::Pointer)
    .on_press(|s: &mut Launcher, tx: &mut Tx| {
        s.calculator.selected = true;
        s.calculator_action(ActionId::Primary, tx);
    })
}

fn conversion_side(
    unit: &str,
    side: &'static str,
    amount: &str,
    rate: Option<&str>,
    selected: bool,
    t: Theme,
) -> El {
    let caption = |value: String| {
        text(value)
            .font(sans(12.0, 550.0))
            .color(t.muted_text)
            .truncate()
    };
    let amount_size = match amount.chars().count() {
        0..=17 => 32.0,
        18..=24 => 27.0,
        _ => 22.0,
    };
    let mut card = col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(CONVERSION_CARD_HEIGHT)
        .padding(16.0)
        .radius(CARD_RADIUS)
        .fill(if selected {
            t.surface_raised
        } else {
            t.surface
        })
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(caption(unit.to_owned()).grow(1.0).min_w(0.0))
                .child(caption(side.to_owned())),
        )
        .child(
            el().pin(Some(12.0), Some(0.0), Some(12.0), Some(0.0))
                .center()
                .child(
                    text(amount.to_owned())
                        .max_w(344.0)
                        .font(sans(amount_size, 550.0))
                        .color(t.text)
                        .truncate(),
                ),
        );
    if let Some(rate) = rate {
        card = card.child(
            row()
                .pin(Some(16.0), None, Some(16.0), Some(16.0))
                .justify_center()
                .child(rate_text(rate.to_owned(), t)),
        );
    }
    card
}

fn rate_text(rate: String, t: Theme) -> El {
    text(rate)
        .font(sans(12.0, 500.0))
        .color(t.muted_text)
        .truncate()
}

fn time_card(index: usize, face: TimeFace, offset: String, t: Theme) -> El {
    const INSET: f32 = 16.0;
    const MINUTES: f32 = 1439.0;
    let minute = f32::from(face.minute);
    let shape = canvas_with(move |[width, height], _| {
        let travel = (width - INSET * 2.0).max(0.0);
        let cursor = INSET + travel * minute / MINUTES;
        let mut shape = Shape::new();
        for division in 0..=144 {
            let x = INSET + travel * division as f32 / 144.0;
            let major = division % 36 == 0;
            let tick_height = if major {
                10.0
            } else if division % 6 == 0 {
                7.0
            } else {
                4.0
            };
            shape = shape.rect(
                [x, height - 55.0 - tick_height, 1.0, tick_height],
                t.muted_text.alpha(if major { 0.62 } else { 0.30 }),
            );
        }
        shape
            .rect([cursor - 0.5, 0.0, 1.0, height], t.text.alpha(0.47))
            .rounded_rect([cursor - 5.0, height * 0.5 - 16.0, 10.0, 32.0], 5.0, t.text)
    })
    .w_full()
    .h_full()
    .absolute(0.0, 0.0)
    .a11y_hidden();
    let title = row()
        .items_center()
        .gap(8.0)
        .child(
            text(face.abbreviation)
                .font(mono(11.0, 600.0))
                .color(t.muted_text),
        )
        .child(text(face.date).font(mono(11.0, 500.0)).color(t.muted_text))
        .child(spacer())
        .child(
            text(face.city.clone())
                .font(sans(13.0, 550.0))
                .color(t.muted_text)
                .truncate(),
        );
    let spoken = format!("{} {}", face.time, face.period);
    let mut clock = row()
        .items_center()
        .gap(7.0)
        .grow(1.0)
        .child(text(face.time).font(mono(33.0, 550.0)).color(t.text))
        .child(text(face.period).font(sans(13.0, 550.0)).color(t.text));
    if face.minute < 480 {
        clock = clock.justify_end();
    }
    let mut hours = row().justify_between();
    for label in ["12 AM", "6 AM", "Noon", "6 PM", "12 AM"] {
        hours = hours.child(text(label).font(mono(10.0, 500.0)).color(t.muted_text));
    }
    col()
        .key(format!("calculator-time-zone-{index}"))
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(TIME_CONVERSION_CARD_HEIGHT)
        .padding(INSET)
        .radius(CARD_RADIUS)
        .fill(t.surface_raised)
        .clip_rounded(CARD_RADIUS)
        .hit()
        .cursor(Cursor::Pointer)
        .focusable(true)
        .role("slider")
        .label(format!("{} local time", face.city))
        .range_value(f64::from(face.minute), 0.0, f64::from(MINUTES))
        .range_step(5.0)
        .a11y_value(spoken)
        .on_set_value(move |s: &mut Launcher, value, tx| set_minute(s, index, value as u16, tx))
        .on_step(move |s: &mut Launcher, steps, tx| {
            if let Some(time) = &s.calculator.time {
                let minute = i32::from(time.face(index).minute) + steps * 5;
                set_minute(s, index, minute.clamp(0, 1439) as u16, tx);
            }
        })
        .on_drag(move |s: &mut Launcher, drag: &mut Drag, tx: &mut Tx| {
            if !s.calculator.card_visible(&s.query.text) {
                return;
            }
            if drag.phase == Phase::Down {
                s.calculator.drag_start = s.calculator.time.clone();
                tx.focus(format!("calculator-time-zone-{index}"), false);
            }
            if drag.cancelled() {
                if let Some(original) = s.calculator.drag_start.take() {
                    s.calculator.time = Some(original);
                }
                return;
            }
            let travel = (drag.w - INSET * 2.0).max(1.0);
            let minute = (((drag.x - INSET) / travel).clamp(0.0, 1.0) * MINUTES).round() as u16;
            set_minute(s, index, minute, tx);
            if drag.phase == Phase::Up {
                s.calculator.drag_start = None;
            }
        })
        .child(shape)
        .child(title)
        .child(clock)
        .child(hours)
        .child(
            row()
                .w_full()
                .pt(6.0)
                .justify_center()
                .child(rate_text(offset, t)),
        )
}

fn set_minute(s: &mut Launcher, index: usize, minute: u16, tx: &mut Tx) {
    if let Some(time) = &mut s.calculator.time {
        time.set_minute(index, minute);
        s.calculator.selected = true;
        tx.instant();
    }
}

pub(super) fn history_rows(s: &Launcher, t: Theme) -> Vec<El> {
    let mut rows = vec![
        text("Calculator History")
            .font(sans(12.0, 600.0))
            .color(t.muted_text)
            .px(10.0)
            .py(8.0),
    ];
    for (index, (_, entry)) in s.calculator.history_rows(&s.query.text).enumerate() {
        let selected = s.calculator.history_entry_selected(&s.query.text)
            && s.calculator.history_index == index;
        rows.push(
            row()
                .key(format!("calculator-history-{index}"))
                .role("button")
                .label(format!("Copy {}", entry.answer))
                .focusable(true)
                .hit()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(ROW_HEIGHT)
                .px(10.0)
                .gap(12.0)
                .items_center()
                .radius(ROW_RADIUS)
                .fill(if selected {
                    t.surface_raised
                } else {
                    crate::theme::CLEAR
                })
                .hover(t.hover)
                .on_press(move |s: &mut Launcher, tx: &mut Tx| {
                    s.calculator.history_index = index;
                    s.calculator.selected = false;
                    s.calculator_action(ActionId::Primary, tx);
                })
                .child(rune::icon(Icon::Calculator.rune(), 16.0).color(t.muted_text))
                .child(
                    text(entry.expression.clone())
                        .font(sans(13.0, 500.0))
                        .color(t.muted_text)
                        .truncate(),
                )
                .child(spacer())
                .child(
                    text(entry.answer.clone())
                        .font(mono(14.0, 550.0))
                        .color(t.text)
                        .truncate(),
                ),
        );
    }
    if rows.len() == 1 {
        rows.push(
            text("No calculations to show")
                .font(sans(13.0, 450.0))
                .color(t.muted_text)
                .px(10.0)
                .py(8.0),
        );
    }
    rows
}

//! Saydraft-style dictation bar, Dictation settings and the Models download page.

use ansa_dictation::{
    DEFAULT_MODEL_ID, MODELS, ModelEngine, ModelInfo, ModelVendor, NO_MODEL, TINYASR_LANGUAGES,
};
use rune::{Color, Cursor, Cx, El, ScrollSpec, Tx, col, el, row, spacer, text};

use crate::Launcher;
use crate::dictation::{
    DICTATION_MAX_RECORDING_MS, DictationMode, DictationNoticeAction, DictationNoticeKind,
    DictationPhase, DictationPicker, LANGUAGES, language_label,
};
use crate::hotkeys::ShortcutKind;
use crate::icons::Icon;
use crate::theme::{CHIP_RADIUS, CLEAR, Theme};
use crate::views::ai::{mono, sans};
use crate::views::settings::{
    action_button_local, action_row, card, note, section_title, shortcut_setting_row, toggle_row,
};

fn format_elapsed(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn format_timestamp(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(ms as i64)
        .ok()
        .map(|timestamp| timestamp.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default()
}

fn progress_dots(t: &Theme, elapsed_ms: u64) -> El {
    let active = (elapsed_ms / 240) % 5;
    let mut dots = row().gap(6.0).items_center();
    for index in 0..5 {
        let opacity = if index == active { 1.0 } else { 0.45 };
        dots = dots.child(
            el().size(3.0, 3.0)
                .radius(1.5)
                .fill(t.muted_text.alpha(opacity)),
        );
    }
    dots
}

fn waveform(t: &Theme, elapsed_ms: u64, level: f32, width: f32) -> El {
    let mut bars = row()
        .w(width)
        .h(26.0)
        .items_center()
        .justify_center()
        .gap(3.0);
    let phase = elapsed_ms as f32 / 1000.0;
    let energy = (0.22 + level.clamp(0.0, 1.0) * 0.9).min(1.0);
    for index in 0..19 {
        let wave = (index as f32 * 0.82 + phase * 7.2).sin().abs() * 0.62 + 0.38;
        let envelope = 1.0 - ((index as f32 - 9.0).abs() / 18.0) * 0.35;
        let height = (3.0 + wave * energy * envelope * 22.0).min(24.0);
        bars = bars.child(el().w(2.5).h(height).radius(1.25).fill(t.text.alpha(0.92)));
    }
    bars
}

fn circle_icon(icon: Icon, size: f32, fill: Color, icon_color: Color, icon_size: f32) -> El {
    row()
        .size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(fill)
        .child(crate::views::centered_icon(
            icon, size, icon_size, icon_color, 1.0,
        ))
}

fn bar_stop_button<F>(t: &Theme, key: &'static str, action: F) -> El
where
    F: Fn(&mut Launcher, &mut Tx) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label("Stop and transcribe")
        .focusable(true)
        .hit()
        .cursor(Cursor::Pointer)
        .size(36.0, 36.0)
        .center()
        .radius(18.0)
        .fill(t.surface_raised)
        .hover(t.hover)
        .on_press(move |s: &mut Launcher, tx: &mut Tx| action(s, tx))
        .child(el().size(11.0, 11.0).radius(2.0).fill(t.text))
}

fn bar_action_button<F>(t: &Theme, key: &'static str, label: &'static str, action: F) -> El
where
    F: Fn(&mut Launcher, &mut Tx) + 'static,
{
    let button = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .hit()
        .cursor(Cursor::Pointer)
        .h(34.0)
        .px(14.0)
        .center()
        .radius(17.0)
        .fill(t.accent)
        .hover(t.accent_strong);
    t.raised(button, true)
        .on_press(move |s: &mut Launcher, tx: &mut Tx| action(s, tx))
        .child(text(label).font(sans(12.5, 650.0)).color(t.on_accent))
}

fn bar_cancel_button(t: &Theme, key: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        .label("Cancel dictation")
        .focusable(true)
        .hit()
        .cursor(Cursor::Pointer)
        .size(26.0, 26.0)
        .center()
        .radius(13.0)
        .fill(CLEAR)
        .hover(t.hover)
        .on_press(|s: &mut Launcher, tx: &mut Tx| s.dictation_cancel_from_ui(tx))
        .child(crate::views::centered_icon(
            Icon::Close,
            26.0,
            12.5,
            t.muted_text,
            1.0,
        ))
}

fn bar_dismiss_button(t: &Theme, key: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        .label("Dismiss")
        .focusable(true)
        .hit()
        .cursor(Cursor::Pointer)
        .size(28.0, 28.0)
        .center()
        .radius(14.0)
        .fill(CLEAR)
        .hover(t.hover)
        .on_press(|s: &mut Launcher, tx: &mut Tx| s.dictation_dismiss_notice(tx))
        .child(crate::views::centered_icon(
            Icon::Close,
            28.0,
            13.0,
            t.muted_text,
            1.0,
        ))
}

fn bar_pill(t: &Theme, width: f32) -> El {
    row()
        .h(52.0)
        .w(width)
        .px(8.0)
        .gap(10.0)
        .items_center()
        .radius(26.0)
        .fill(t.surface)
        .border(1.0, t.border_strong)
}

fn preparing_bar(s: &Launcher, t: &Theme, transcribing: bool) -> El {
    let elapsed = s.dictation.phase_started.elapsed().as_millis() as u64;
    let label = if transcribing {
        "Writing it down"
    } else {
        "Getting ready"
    };
    let width = if transcribing { 380.0 } else { 360.0 };
    let mut pill = bar_pill(t, width)
        .pr(18.0)
        .child(circle_icon(
            Icon::Microphone,
            38.0,
            t.tile,
            t.muted_text,
            18.0,
        ))
        .child(progress_dots(t, elapsed))
        .child(spacer())
        .child(text(label).font(sans(15.0, 500.0)).color(t.muted_text));
    if transcribing {
        pill = pill.child(bar_cancel_button(t, "dictation-transcribing-cancel"));
    }
    pill
}

fn recording_bar(s: &Launcher, t: &Theme, mode: DictationMode) -> El {
    let stats = s
        .dictation
        .recorder
        .as_ref()
        .map(|recorder| recorder.stats());
    let elapsed = stats.as_ref().map_or(0, |stats| stats.elapsed_ms);
    let level = stats.as_ref().map_or(0.0, |stats| stats.level);
    let remaining = DICTATION_MAX_RECORDING_MS.saturating_sub(elapsed);
    let long_recording = remaining <= 60_000;
    let hands_free = mode.hands_free();
    let width = if long_recording {
        420.0
    } else if hands_free {
        360.0
    } else {
        316.0
    };
    let waveform_width = if long_recording { 138.0 } else { 148.0 };
    let timer_color = if long_recording { t.danger } else { t.text };
    let icon = if hands_free {
        Icon::Lock
    } else {
        Icon::Microphone
    };
    let mut pill = bar_pill(t, width)
        .child(circle_icon(icon, 38.0, t.danger, t.on_accent, 18.0))
        .child(waveform(t, elapsed, level, waveform_width))
        .child(
            text(format_elapsed(elapsed))
                .font(mono(15.0, 600.0))
                .color(timer_color),
        );
    if long_recording {
        let minutes = remaining.div_ceil(60_000).max(1);
        pill = pill.child(
            text(format!("{minutes} min left"))
                .font(sans(13.0, 500.0))
                .color(t.danger),
        );
    }
    if hands_free {
        pill = pill.child(bar_stop_button(t, "dictation-bar-stop", |s, tx| {
            s.dictation_finish_from_ui(tx)
        }));
    }
    pill.child(bar_cancel_button(t, "dictation-bar-cancel"))
}

fn delivered_bar(t: &Theme, words: usize, heading: &'static str) -> El {
    let count = if words == 1 { "WORD" } else { "WORDS" };
    row()
        .h(52.0)
        .px(8.0)
        .pr(18.0)
        .gap(10.0)
        .items_center()
        .radius(26.0)
        .fill(t.surface)
        .border(1.0, t.border_strong)
        .child(circle_icon(Icon::Check, 36.0, t.tile, t.accent, 16.0))
        .child(text(heading).font(sans(15.0, 500.0)).color(t.text))
        .child(
            text(format!("{words} {count}"))
                .font(mono(10.5, 600.0))
                .color(t.muted_text),
        )
}

fn message_card(
    t: &Theme,
    icon: Icon,
    icon_color: Color,
    title: String,
    detail: String,
    action: Option<(DictationNoticeAction, &'static str)>,
) -> El {
    let width = if action.is_some() { 552.0 } else { 486.0 };
    let mut card = row()
        .w(width)
        .h(78.0)
        .px(14.0)
        .gap(12.0)
        .items_center()
        .radius(23.0)
        .fill(t.surface)
        .border(1.0, t.border_strong)
        .child(circle_icon(icon, 42.0, t.tile, icon_color, 19.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(title).font(sans(15.5, 600.0)).color(t.text).truncate())
                .child(
                    text(detail)
                        .font(sans(12.5, 450.0))
                        .color(t.muted_text)
                        .truncate(),
                ),
        );
    if let Some((notice_action, label)) = action {
        card = card.child(bar_action_button(
            t,
            "dictation-bar-notice-action",
            label,
            move |s, tx| {
                let _ = notice_action;
                s.dictation_notice_action(tx);
            },
        ));
    }
    card.child(bar_dismiss_button(t, "dictation-bar-dismiss"))
}

/// The Saydraft one-bar dictation overlay, coloured with Ansa's theme tokens.
pub(crate) fn bar_view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let t = Theme::new(s.light, false);
    cx.caption_color(t.text);
    let content = match &s.dictation.phase {
        DictationPhase::Idle => bar_pill(&t, 120.0),
        DictationPhase::Preparing { .. } => preparing_bar(s, &t, false),
        DictationPhase::Recording { mode } => recording_bar(s, &t, *mode),
        DictationPhase::Transcribing => preparing_bar(s, &t, true),
        DictationPhase::Notice { kind, .. } => match kind {
            DictationNoticeKind::Delivered { words, label } => delivered_bar(&t, *words, label),
            DictationNoticeKind::NotInserted { detail } => message_card(
                &t,
                Icon::Info,
                t.accent,
                "Couldn't type into that app".to_owned(),
                detail.clone(),
                None,
            ),
            DictationNoticeKind::Error {
                title,
                message,
                action,
            } => message_card(
                &t,
                Icon::Warning,
                t.danger,
                title.clone(),
                message.clone(),
                action.map(|action| (action, action.label())),
            ),
        },
    };
    col()
        .key("dictation-bar-root")
        .w_full()
        .h_full()
        .center()
        .fill(CLEAR)
        .child(content)
}

// --- Settings: Dictation ----------------------------------------------------

fn notice_banner(notice: &str, t: &Theme) -> El {
    row()
        .key("dictation-settings-notice")
        .w_full()
        .px(12.0)
        .py(8.0)
        .radius(CHIP_RADIUS)
        .fill(t.tile)
        .child(
            text(notice.to_owned())
                .font(sans(11.5, 500.0))
                .color(t.muted_text)
                .wrap(),
        )
}

fn picker_options(
    key: &'static str,
    choices: impl Iterator<Item = (&'static str, &'static str)>,
    selected: &str,
    t: &Theme,
    select: fn(&mut Launcher, &'static str),
) -> El {
    let mut list = col()
        .key(key)
        .w_full()
        .max_h(232.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(6.0)
        .gap(2.0)
        .radius(CHIP_RADIUS)
        .fill(t.tile);
    for (value, label) in choices {
        let active = selected == value;
        let mut choice = row()
            .key(format!("{key}-{value}"))
            .role("button")
            .label(label)
            .focusable(true)
            .hit()
            .cursor(Cursor::Pointer)
            .min_h(28.0)
            .px(8.0)
            .gap(8.0)
            .items_center()
            .radius(CHIP_RADIUS)
            .fill(if active { t.surface_raised } else { CLEAR })
            .hover(t.hover)
            .on_press(move |s: &mut Launcher, _: &mut Tx| select(s, value))
            .child(text(label).font(sans(12.0, 500.0)).color(t.text))
            .child(spacer());
        if active {
            choice = choice.child(crate::views::centered_icon(
                Icon::Check,
                18.0,
                13.0,
                t.accent,
                1.0,
            ));
        }
        list = list.child(choice);
    }
    list
}

/// Settings → Dictation pane.
pub(crate) fn settings_content(s: &Launcher, t: &Theme) -> El {
    let d = &s.dictation;
    let mut pane = col().w_full().gap(14.0);

    let model_label = if d.settings.model == NO_MODEL {
        if d.any_model_installed() {
            "None \u{2014} choose a model".to_owned()
        } else {
            "None \u{2014} download in Models".to_owned()
        }
    } else if let Some(model) = d.selected_model_info() {
        if d.model_is_installed(model.id) {
            model.name.to_owned()
        } else {
            format!("{} (not installed)", model.name)
        }
    } else {
        "None".to_owned()
    };
    let running = d.is_active_capture();
    let transcribing = matches!(d.phase, DictationPhase::Transcribing);
    let model = d.selected_model_info();
    let language = model.map_or(d.settings.language.as_str(), |model| {
        model.effective_language(&d.settings.language)
    });
    let language_choices = LANGUAGES.into_iter().filter(|&(code, _)| match model {
        Some(model) if model.engine == ModelEngine::TinyAsr => TINYASR_LANGUAGES.contains(&code),
        Some(model) => model.effective_language(code) == code,
        None => false,
    });
    let mut dictation_rows = vec![toggle_row(
        "dictation-enabled",
        "Enable Dictation",
        "Dictate with a local model. Audio never leaves this computer.",
        d.settings.enabled,
        t,
        |s, _tx| {
            let next = !s.dictation.settings.enabled;
            s.dictation_set_enabled(next);
        },
    )];
    let mut model_control = col().w_full().gap(8.0).child(action_row(
        "dictation-model",
        "Transcription model",
        &model_label,
        t,
        |s, tx| {
            if s.dictation.any_model_installed() {
                s.dictation_toggle_picker(DictationPicker::Model);
            } else {
                s.dictation_open_section(crate::settings::MODELS_SECTION_INDEX, tx);
            }
        },
    ));
    if d.picker == Some(DictationPicker::Model) {
        let choices = MODELS
            .iter()
            .filter(|model| d.model_is_installed(model.id))
            .map(|model| (model.id, model.name))
            .chain(std::iter::once((NO_MODEL, "None")));
        model_control = model_control.child(picker_options(
            "dictation-model-choices",
            choices,
            &d.settings.model,
            t,
            Launcher::dictation_select_model,
        ));
    }
    dictation_rows.push(model_control);
    if language_choices.clone().count() > 1 {
        let mut language_control = col().w_full().gap(8.0).child(action_row(
            "dictation-language",
            "Spoken language",
            language_label(language),
            t,
            |s, _tx| s.dictation_toggle_picker(DictationPicker::Language),
        ));
        if d.picker == Some(DictationPicker::Language) {
            language_control = language_control.child(picker_options(
                "dictation-language-choices",
                language_choices,
                language,
                t,
                Launcher::dictation_select_language,
            ));
        }
        dictation_rows.push(language_control);
    } else if model.is_some() {
        dictation_rows.push(
            row()
                .w_full()
                .items_center()
                .child(
                    text("Spoken language")
                        .font(sans(13.0, 500.0))
                        .color(t.text),
                )
                .child(spacer())
                .child(
                    text(language_label(language))
                        .font(mono(11.0, 500.0))
                        .color(t.muted_text),
                ),
        );
    }
    dictation_rows.extend([
        action_row(
            "dictation-action",
            "After dictation",
            d.settings.action.label(),
            t,
            |s, _tx| s.dictation_cycle_action(),
        ),
        action_row(
            "dictation-manage-models",
            "Model downloads",
            "Open Models",
            t,
            |s, tx| s.dictation_open_section(crate::settings::MODELS_SECTION_INDEX, tx),
        ),
        text("TinyASR is the recommended 34 MB download. Choose the language you speak when using TinyASR; auto-detect is available with multilingual Whisper and Parakeet.")
            .font(sans(11.0, 450.0))
            .color(t.muted_text)
            .wrap(),
    ]);
    if d.settings.enabled {
        let label = if running {
            "Stop recording"
        } else if transcribing {
            "Cancel transcription"
        } else {
            "Start recording"
        };
        dictation_rows.push(row().w_full().justify_end().child(action_button_local(
            "dictation-test",
            label,
            !transcribing,
            t,
            |s, tx| s.dictation_start_manual(tx),
        )));
    }
    pane = pane
        .child(section_title(
            "Dictation",
            "Speak into your microphone and copy or paste the transcription.",
            t,
        ))
        .child(card(dictation_rows, t).key("dictation-controls"));

    if let Some(notice) = &d.notice {
        pane = pane.child(notice_banner(notice, t));
    }

    let mut capture_rows = vec![
        toggle_row(
            "dictation-hold-enabled",
            "Hold-to-talk shortcut",
            "Hold the chord while speaking; release to transcribe. Off by default.",
            d.settings.hold_enabled,
            t,
            |s, _tx| {
                let next = !s.dictation.settings.hold_enabled;
                s.dictation_set_hold_enabled(next);
            },
        ),
        shortcut_setting_row(s, ShortcutKind::DictationHold, t),
        toggle_row(
            "dictation-toggle-enabled",
            "Toggle shortcut",
            "Press once to start recording and again to finish. Shows the hands-free lock on the bar. Off by default.",
            d.settings.toggle_enabled,
            t,
            |s, _tx| {
                let next = !s.dictation.settings.toggle_enabled;
                s.dictation_set_toggle_enabled(next);
            },
        ),
        shortcut_setting_row(s, ShortcutKind::DictationToggle, t),
        text("Cancel recording discards the clip while preparing, recording or transcribing. Escape while recording also cancels when the shortcut is registered.")
            .font(sans(11.0, 450.0))
            .color(t.muted_text)
            .wrap(),
        shortcut_setting_row(s, ShortcutKind::DictationCancel, t),
        action_row(
            "dictation-microphone",
            "Microphone",
            &d.microphone_label(),
            t,
            |s, _tx| s.dictation_cycle_microphone(),
        ),
    ];
    if let Some(error) = &d.devices_error {
        capture_rows.push(
            text(format!("Microphone list unavailable: {error}"))
                .font(sans(11.0, 450.0))
                .color(t.danger)
                .wrap(),
        );
    }
    capture_rows.push(
        text("Choose 'System default' or click Microphone to cycle through detected inputs. Hold-to-talk finishes on key release.")
            .font(sans(11.0, 450.0))
            .color(t.muted_text)
            .wrap(),
    );
    let mut capture_card = vec![section_title(
        "Capture and output",
        "Shortcuts, microphone selection and delivery.",
        t,
    )];
    capture_card.extend(capture_rows);
    pane = pane.child(card(capture_card, t));

    pane = pane.child(note(
        "Local-only transcription",
        "Speech is transcribed on this computer without a network connection. Audio is kept in memory, and transcripts are saved only if you enable history.",
        t,
    ));

    let mut history_rows = vec![
        toggle_row(
            "dictation-history-enabled",
            "Save transcript history",
            "Off by default. Transcripts are sealed in the local vault; audio is never saved. Turning this off deletes saved transcripts.",
            d.settings.history_enabled,
            t,
            |s, _tx| {
                let next = !s.dictation.settings.history_enabled;
                s.dictation_history_set_enabled(next);
            },
        ),
        action_row(
            "dictation-history-retention",
            "Keep transcripts for",
            &format!("{} day(s)", d.settings.retention_days),
            t,
            |s, _tx| s.dictation_history_cycle_retention(),
        ),
    ];
    if let Some(error) = &d.history_error {
        history_rows.push(
            text(error.clone())
                .font(sans(11.5, 450.0))
                .color(t.danger)
                .wrap(),
        );
    }
    if d.settings.history_enabled {
        if d.history.is_empty() {
            history_rows.push(
                text("No saved transcripts yet.")
                    .font(sans(12.0, 450.0))
                    .color(t.muted_text),
            );
        } else {
            let entries = d.history.iter().take(20).cloned().collect::<Vec<_>>();
            for entry in entries {
                let id = entry.id;
                let excerpt: String = entry
                    .text
                    .replace(['\n', '\r'], " ")
                    .chars()
                    .take(120)
                    .collect();
                history_rows.push(
                    row()
                        .w_full()
                        .gap(10.0)
                        .items_center()
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(text(excerpt).font(sans(12.0, 450.0)).color(t.text).wrap())
                                .child(
                                    text(format!(
                                        "{} \u{b7} {}s",
                                        format_timestamp(entry.created_at_ms),
                                        entry.duration_ms / 1000
                                    ))
                                    .font(mono(9.5, 450.0))
                                    .color(t.muted_text),
                                ),
                        )
                        .child(action_button_local(
                            format!("dictation-history-delete-{id}"),
                            "Delete",
                            false,
                            t,
                            move |s, _tx| s.dictation_history_delete(id),
                        )),
                );
            }
            let mut clear_row = row().w_full().gap(8.0).items_center();
            if d.history_confirm_clear {
                clear_row = clear_row
                    .child(
                        text("Delete all saved transcripts?")
                            .font(sans(12.0, 500.0))
                            .color(t.text)
                            .grow(1.0),
                    )
                    .child(action_button_local(
                        "dictation-history-clear-confirm",
                        "Delete all",
                        true,
                        t,
                        |s, _tx| s.dictation_history_clear_request(),
                    ))
                    .child(action_button_local(
                        "dictation-history-clear-cancel",
                        "Cancel",
                        false,
                        t,
                        |s, _tx| s.dictation_history_cancel_clear(),
                    ));
            } else {
                clear_row = clear_row.child(spacer()).child(action_button_local(
                    "dictation-history-clear",
                    "Clear history",
                    false,
                    t,
                    |s, _tx| s.dictation_history_clear_request(),
                ));
            }
            history_rows.push(clear_row);
        }
    }
    let mut history_card = vec![section_title(
        "History",
        "Opt-in sealed transcript history with deletion and retention.",
        t,
    )];
    history_card.extend(history_rows);
    pane = pane.child(card(history_card, t));
    pane
}

// --- Settings: Models --------------------------------------------------------

fn vendor_icon(vendor: ModelVendor, t: &Theme) -> El {
    match vendor {
        ModelVendor::TinyAsr => circle_icon(Icon::Microphone, 26.0, t.tile, t.accent, 14.0),
        ModelVendor::OpenAi => row()
            .size(26.0, 26.0)
            .center()
            .radius(13.0)
            .fill(crate::theme::rgb(0x171717))
            .child(crate::views::centered_icon(
                Icon::Sparkles,
                26.0,
                14.0,
                crate::theme::rgb(0xFFFFFF),
                1.0,
            )),
        ModelVendor::Nvidia => row()
            .size(26.0, 26.0)
            .center()
            .radius(13.0)
            .fill(crate::theme::rgb(0x76B900))
            .child(crate::views::centered_icon(
                Icon::Microphone,
                26.0,
                14.0,
                crate::theme::rgb(0xFFFFFF),
                1.0,
            )),
    }
}

fn model_row(s: &Launcher, model: &'static ModelInfo, t: &Theme) -> El {
    let d = &s.dictation;
    let downloading = d.download_progress(model.id);
    let installed = d.model_is_installed(model.id);
    let selected = d.settings.model == model.id;
    let mut title_row = row().items_center().gap(8.0).child(
        text(model.name.to_owned())
            .font(sans(13.5, 600.0))
            .color(t.text)
            .truncate(),
    );
    if (selected && installed) || model.id == DEFAULT_MODEL_ID {
        let badge = if selected && installed {
            "Selected"
        } else {
            "Recommended"
        };
        title_row = title_row.child(
            row()
                .px(7.0)
                .h(20.0)
                .center()
                .radius(10.0)
                .fill(t.tile)
                .child(text(badge).font(mono(9.0, 600.0)).color(t.muted_text)),
        );
    }
    let mut info = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(title_row)
        .child(
            text(model.description.to_owned())
                .font(sans(11.5, 450.0).lh(16.0))
                .color(t.muted_text)
                .wrap(),
        )
        .child(
            text(model.meta_label())
                .font(mono(9.8, 450.0))
                .color(t.faint)
                .truncate(),
        );
    if let Some(progress) = downloading {
        let percent = progress.percent();
        info = info.child(
            row()
                .w_full()
                .max_w(260.0)
                .h(5.0)
                .radius(2.5)
                .fill(t.tile)
                .child(
                    el().w(2.6 * f32::from(percent))
                        .h(5.0)
                        .radius(2.5)
                        .fill(t.accent),
                ),
        );
    }

    let id = model.id;
    let mut status = row().w(150.0).justify_end().items_center().gap(4.0);
    if let Some(progress) = downloading {
        status = status.child(action_button_local(
            format!("model-cancel-{id}"),
            &format!("Cancel \u{b7} {}%", progress.percent()),
            false,
            t,
            move |s, _tx| s.dictation_model_cancel_download(id),
        ));
    } else if installed {
        if d.delete_confirm.as_deref() == Some(id) {
            status = status
                .child(action_button_local(
                    format!("model-delete-cancel-{id}"),
                    "Cancel",
                    false,
                    t,
                    |s, _tx| s.dictation_model_delete_cancel(),
                ))
                .child(action_button_local(
                    format!("model-delete-confirm-{id}"),
                    "Remove",
                    true,
                    t,
                    move |s, _tx| s.dictation_model_delete_confirm(id),
                ));
        } else {
            if !selected {
                status = status.child(action_button_local(
                    format!("model-select-{id}"),
                    "Use",
                    false,
                    t,
                    move |s, _tx| s.dictation_select_model(id),
                ));
            }
            status = status.child(action_button_local(
                format!("model-delete-{id}"),
                "Delete",
                false,
                t,
                move |s, _tx| s.dictation_model_delete_request(id.to_owned()),
            ));
        }
    } else {
        status = status.child(action_button_local(
            format!("model-download-{id}"),
            "Download",
            false,
            t,
            move |s, _tx| s.dictation_model_download(id.to_owned()),
        ));
    }

    row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(vendor_icon(model.vendor, t))
        .child(info)
        .child(status)
}

/// Settings → Models pane.
pub(crate) fn models_settings_content(s: &Launcher, t: &Theme) -> El {
    let d = &s.dictation;
    let mut pane = col().w_full().gap(14.0);
    pane = pane.child(section_title(
        "Models",
        "Download and manage local transcription models. Everything runs on this computer.",
        t,
    ));
    if let Some(notice) = &d.notice {
        pane = pane.child(notice_banner(notice, t));
    }
    let rows = MODELS
        .iter()
        .map(|model| model_row(s, model, t))
        .collect::<Vec<_>>();
    pane = pane.child(card(rows, t).key("dictation-models-card"));
    pane = pane.child(note(
        "Local model files",
        "Each file is verified before installation. To resume a paused transfer, choose Download again.",
        t,
    ));
    pane
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ansa_dictation::DEFAULT_MODEL_ID;

    use crate::{Launcher, app};

    #[test]
    fn dictation_settings_pane_builds_with_safe_defaults() {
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
        let app_spec = rune::App::new(app::main_spec());
        let handle = app_spec.handle();
        let init = handle.clone();
        let app = app_spec.init(move || Launcher::new(init, args, Arc::new(Mutex::new(None))));
        let _runtime = app.headless_runtime((900.0, 600.0), rune::Env::new(true, 1.0));
        handle.update(|launcher, tx| {
            assert!(!launcher.dictation.settings.enabled);
            assert!(!launcher.dictation.settings.history_enabled);
            assert!(!launcher.dictation.settings.hold_enabled);
            assert!(!launcher.dictation.settings.toggle_enabled);
            assert_eq!(launcher.dictation.settings.model, DEFAULT_MODEL_ID);
            assert!(launcher.dictation.selected_model().is_none());
            assert_eq!(launcher.dictation.settings.language, "auto");
            let theme = launcher.theme();
            let _ = super::settings_content(launcher, &theme);
            let _ = super::models_settings_content(launcher, &theme);

            // Starting with the default model selected but not yet downloaded
            // should offer setup without starting the microphone.
            launcher.dictation.settings.enabled = true;
            launcher.dictation_start_manual(tx);
            assert!(matches!(
                launcher.dictation.phase,
                super::DictationPhase::Notice {
                    kind: super::DictationNoticeKind::Error {
                        action: Some(super::DictationNoticeAction::OpenModelsSettings),
                        ..
                    },
                    ..
                }
            ));
            assert!(launcher.dictation.recorder.is_none());
        });
    }

    #[test]
    fn language_catalogue_starts_with_auto_and_has_unique_codes() {
        assert_eq!(super::language_label("auto"), "Auto-detect");
        assert_eq!(super::language_label("en"), "English");
        assert_eq!(super::language_label("unknown"), "Auto-detect");
        let mut seen = std::collections::HashSet::new();
        for &(code, _) in &crate::dictation::LANGUAGES {
            assert!(seen.insert(code), "duplicate language code {code}");
        }
    }
}

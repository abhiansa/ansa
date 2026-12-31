//! Global shortcut registration for the launcher, clipboard actions and
//! dictation.
//!
//! Registration goes through `ansa-platform-api` (Win32 RegisterHotKey on
//! Windows, Carbon on macOS, X11 passive grabs on Linux), keeping the
//! side-aware shortcut grammar and transactional rebinding. Native callbacks
//! only enqueue an intent; `poll` drains it on the UI thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ansa_platform_api::host_lifecycle::HostBackend;
use ansa_platform_api::hotkey::{HotkeyBinding, HotkeyEvent, HotkeyRegistration, HotkeyStatus};
use ansa_storage::{SettingKey, SettingValue};

/// Which global shortcut fired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutKind {
    Summon,
    ClipboardHistory,
    ClipboardSequential,
    DictationHold,
    DictationToggle,
    DictationCancel,
}

impl ShortcutKind {
    pub(crate) const ALL: [Self; 6] = [
        Self::Summon,
        Self::ClipboardHistory,
        Self::ClipboardSequential,
        Self::DictationHold,
        Self::DictationToggle,
        Self::DictationCancel,
    ];

    pub(crate) fn setting_key(self) -> Option<SettingKey> {
        match self {
            Self::Summon => Some(SettingKey::Hotkey),
            Self::ClipboardHistory => Some(SettingKey::ClipboardHistoryShortcut),
            Self::ClipboardSequential => Some(SettingKey::ClipboardSequentialShortcut),
            Self::DictationHold => Some(SettingKey::DictationHoldShortcut),
            Self::DictationToggle => Some(SettingKey::DictationToggleShortcut),
            Self::DictationCancel => Some(SettingKey::DictationCancelShortcut),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Summon => "launcher",
            Self::ClipboardHistory => "clipboard history",
            Self::ClipboardSequential => "sequential paste",
            Self::DictationHold => "hold to talk",
            Self::DictationToggle => "dictation toggle",
            Self::DictationCancel => "cancel dictation",
        }
    }

    pub(crate) fn is_dictation(self) -> bool {
        matches!(
            self,
            Self::DictationHold | Self::DictationToggle | Self::DictationCancel
        )
    }
}

/// Saved dictation shortcut state loaded from storage at startup.
#[derive(Clone, Debug)]
pub(crate) struct DictationShortcuts {
    pub master_enabled: bool,
    pub hold_enabled: bool,
    pub toggle_enabled: bool,
    pub hold: String,
    pub toggle: String,
    pub cancel: String,
}

impl Default for DictationShortcuts {
    fn default() -> Self {
        let default_hotkey = |key: SettingKey| match key.default_value() {
            SettingValue::Hotkey(text) => text,
            _ => "Ctrl+Alt+D".to_owned(),
        };
        Self {
            master_enabled: false,
            hold_enabled: false,
            toggle_enabled: false,
            hold: default_hotkey(SettingKey::DictationHoldShortcut),
            toggle: default_hotkey(SettingKey::DictationToggleShortcut),
            cancel: default_hotkey(SettingKey::DictationCancelShortcut),
        }
    }
}

impl DictationShortcuts {
    pub(crate) fn should_register(&self, kind: ShortcutKind) -> bool {
        if !self.master_enabled {
            return false;
        }
        match kind {
            ShortcutKind::DictationHold => self.hold_enabled,
            ShortcutKind::DictationToggle => self.toggle_enabled,
            // Keep Cancel available whenever dictation is enabled so both
            // shortcut and manual recordings can be cancelled.
            ShortcutKind::DictationCancel => true,
            _ => false,
        }
    }
}

struct Queued {
    kind: ShortcutKind,
    at: Instant,
    event: HotkeyEvent,
    /// True for hold-to-talk key-up.
    released: bool,
}

#[derive(Clone, Default)]
pub(crate) struct HotkeyQueue {
    inner: Arc<Mutex<VecDeque<Queued>>>,
}

impl HotkeyQueue {
    pub(crate) fn push(&self, kind: ShortcutKind, event: HotkeyEvent, released: bool) {
        if let Ok(mut queue) = self.inner.lock() {
            if queue.len() >= 64 {
                queue.pop_front();
            }
            queue.push_back(Queued {
                kind,
                at: Instant::now(),
                event,
                released,
            });
        }
    }

    pub(crate) fn drain(&self) -> Vec<(ShortcutKind, Instant, HotkeyEvent, bool)> {
        let mut out = Vec::new();
        if let Ok(mut queue) = self.inner.lock() {
            while let Some(item) = queue.pop_front() {
                out.push((item.kind, item.at, item.event, item.released));
            }
        }
        out
    }
}

#[derive(Default)]
pub(crate) struct Hotkeys {
    pub(crate) queue: HotkeyQueue,
    pub(crate) primary: Option<HotkeyRegistration>,
    pub(crate) history: Option<HotkeyRegistration>,
    pub(crate) sequential: Option<HotkeyRegistration>,
    pub(crate) dictation_hold: Option<HotkeyRegistration>,
    pub(crate) dictation_toggle: Option<HotkeyRegistration>,
    pub(crate) dictation_cancel: Option<HotkeyRegistration>,
    notice: Option<String>,
    pub(crate) history_error: Option<String>,
    pub(crate) sequential_error: Option<String>,
    pub(crate) dictation_hold_error: Option<String>,
    pub(crate) dictation_toggle_error: Option<String>,
    pub(crate) dictation_cancel_error: Option<String>,
    pub(crate) win_tap: bool,
}

impl std::fmt::Debug for Hotkeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hotkeys")
            .field("primary", &self.primary.is_some())
            .field("history", &self.history.is_some())
            .field("sequential", &self.sequential.is_some())
            .field("dictation_hold", &self.dictation_hold.is_some())
            .field("dictation_toggle", &self.dictation_toggle.is_some())
            .field("dictation_cancel", &self.dictation_cancel.is_some())
            .field("win_tap", &self.win_tap)
            .finish()
    }
}

impl Hotkeys {
    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    fn registration(&self, kind: ShortcutKind) -> Option<&HotkeyRegistration> {
        match kind {
            ShortcutKind::Summon => self.primary.as_ref(),
            ShortcutKind::ClipboardHistory => self.history.as_ref(),
            ShortcutKind::ClipboardSequential => self.sequential.as_ref(),
            ShortcutKind::DictationHold => self.dictation_hold.as_ref(),
            ShortcutKind::DictationToggle => self.dictation_toggle.as_ref(),
            ShortcutKind::DictationCancel => self.dictation_cancel.as_ref(),
        }
    }

    fn registration_mut(&mut self, kind: ShortcutKind) -> Option<&mut HotkeyRegistration> {
        match kind {
            ShortcutKind::Summon => self.primary.as_mut(),
            ShortcutKind::ClipboardHistory => self.history.as_mut(),
            ShortcutKind::ClipboardSequential => self.sequential.as_mut(),
            ShortcutKind::DictationHold => self.dictation_hold.as_mut(),
            ShortcutKind::DictationToggle => self.dictation_toggle.as_mut(),
            ShortcutKind::DictationCancel => self.dictation_cancel.as_mut(),
        }
    }

    pub(crate) fn accepts(&self, kind: ShortcutKind, event: HotkeyEvent) -> bool {
        self.registration(kind)
            .is_some_and(|registration| registration.accepts(event))
    }

    pub(crate) fn binding(&self, kind: ShortcutKind) -> Option<HotkeyBinding> {
        self.registration(kind).map(HotkeyRegistration::binding)
    }

    pub(crate) fn label(&self, kind: ShortcutKind) -> String {
        let fallback = kind
            .setting_key()
            .and_then(|key| match key.default_value() {
                SettingValue::Hotkey(text) => HotkeyBinding::parse(&text).ok(),
                _ => None,
            })
            .unwrap_or(HotkeyBinding::DEFAULT);
        self.binding(kind)
            .unwrap_or(fallback)
            .display(HostBackend::current())
    }

    pub(crate) fn status(&self, kind: ShortcutKind) -> Option<HotkeyStatus> {
        self.registration(kind).map(HotkeyRegistration::status)
    }

    pub(crate) fn primary_registered(&self) -> bool {
        self.primary
            .as_ref()
            .is_some_and(|registration| registration.status() == HotkeyStatus::Registered)
    }

    pub(crate) fn install(
        &mut self,
        saved_primary: Option<&str>,
        dictation: &DictationShortcuts,
        wake: impl Fn() + Send + Sync + 'static,
    ) {
        let queue = self.queue.clone();
        let wake = Arc::new(wake);
        let callback = move |kind: ShortcutKind, released: bool| {
            let queue = queue.clone();
            let wake = wake.clone();
            move |event: HotkeyEvent| {
                queue.push(kind, event, released);
                wake();
            }
        };
        let primary_cb = callback(ShortcutKind::Summon, false);
        match HotkeyRegistration::register_saved(saved_primary, primary_cb) {
            Ok((registration, warning)) => {
                if let Some(warning) = warning {
                    self.notice = Some(warning.to_string());
                }
                let binding = registration.binding();
                if registration.status() != HotkeyStatus::Registered {
                    self.notice = Some(format!(
                        "Launcher shortcut {} is unavailable: {}",
                        binding.display(HostBackend::current()),
                        match registration.status() {
                            HotkeyStatus::Degraded(reason) | HotkeyStatus::Unsupported(reason) =>
                                reason.to_owned(),
                            _ => "suspended".to_owned(),
                        }
                    ));
                }
                self.primary = Some(registration);
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                // Keep the route available for rebinding even if the saved
                // shortcut couldn't be acquired during startup.
                let binding = saved_primary
                    .and_then(|saved| HotkeyBinding::parse(saved).ok())
                    .unwrap_or(HotkeyBinding::DEFAULT);
                self.primary = Some(HotkeyRegistration::suspended(
                    binding,
                    callback(ShortcutKind::Summon, false),
                ));
            }
        }
        for (kind, raw) in [
            (
                ShortcutKind::ClipboardHistory,
                SettingKey::ClipboardHistoryShortcut.default_value(),
            ),
            (
                ShortcutKind::ClipboardSequential,
                SettingKey::ClipboardSequentialShortcut.default_value(),
            ),
        ] {
            let text = match raw {
                SettingValue::Hotkey(text) => Some(text),
                _ => None,
            };
            let (binding, parse_error) = match text.as_deref().map(HotkeyBinding::parse) {
                Some(Ok(binding)) => (binding, None),
                Some(Err(error)) => (
                    HotkeyBinding::parse("Ctrl+Shift+V").unwrap_or(HotkeyBinding::DEFAULT),
                    Some(error.to_string()),
                ),
                None => (
                    HotkeyBinding::parse("Ctrl+Shift+V").unwrap_or(HotkeyBinding::DEFAULT),
                    None,
                ),
            };
            let mut registration = HotkeyRegistration::suspended(binding, callback(kind, false));
            let resume_error = if parse_error.is_none() {
                registration.resume().err().map(|error| error.to_string())
            } else {
                None
            };
            let error = parse_error.or(resume_error);
            match kind {
                ShortcutKind::ClipboardHistory => {
                    self.history_error = error;
                    self.history = Some(registration);
                }
                ShortcutKind::ClipboardSequential => {
                    self.sequential_error = error;
                    self.sequential = Some(registration);
                }
                _ => {}
            }
        }

        // Dictation shortcuts are opt-in: parse and store a registration for
        // each so the settings recorder can rebind it, but only acquire the
        // native chord when its toggle is enabled.
        for (kind, saved, active) in [
            (
                ShortcutKind::DictationHold,
                dictation.hold.clone(),
                dictation.should_register(ShortcutKind::DictationHold),
            ),
            (
                ShortcutKind::DictationToggle,
                dictation.toggle.clone(),
                dictation.should_register(ShortcutKind::DictationToggle),
            ),
            (
                ShortcutKind::DictationCancel,
                dictation.cancel.clone(),
                dictation.should_register(ShortcutKind::DictationCancel),
            ),
        ] {
            let default_text = kind
                .setting_key()
                .and_then(|key| match key.default_value() {
                    SettingValue::Hotkey(text) => Some(text),
                    _ => None,
                })
                .unwrap_or_else(|| "Ctrl+Alt+D".to_owned());
            let fallback = HotkeyBinding::parse(&default_text).unwrap_or(HotkeyBinding::DEFAULT);
            let (binding, parse_error) = match HotkeyBinding::parse(&saved) {
                Ok(binding) => (binding, None),
                Err(error) => (fallback, Some(error.to_string())),
            };
            let mut registration = if kind == ShortcutKind::DictationHold {
                HotkeyRegistration::suspended_with_release(
                    binding,
                    callback(kind, false),
                    Some(callback(kind, true)),
                )
            } else {
                HotkeyRegistration::suspended(binding, callback(kind, false))
            };
            let resume_error = if active && parse_error.is_none() {
                registration.resume().err().map(|error| error.to_string())
            } else {
                None
            };
            let error = parse_error.or(resume_error);
            match kind {
                ShortcutKind::DictationHold => {
                    self.dictation_hold_error = error;
                    self.dictation_hold = Some(registration);
                }
                ShortcutKind::DictationToggle => {
                    self.dictation_toggle_error = error;
                    self.dictation_toggle = Some(registration);
                }
                ShortcutKind::DictationCancel => {
                    self.dictation_cancel_error = error;
                    self.dictation_cancel = Some(registration);
                }
                _ => {}
            }
        }
    }

    /// Acquire or release dictation shortcut registrations after settings
    /// change. Returns an error message when a chord could not be acquired.
    pub(crate) fn apply_dictation(&mut self, dictation: &DictationShortcuts) -> Option<String> {
        let mut errors = Vec::new();
        for kind in [
            ShortcutKind::DictationHold,
            ShortcutKind::DictationToggle,
            ShortcutKind::DictationCancel,
        ] {
            let active = dictation.should_register(kind);
            let Some(registration) = self.registration_mut(kind) else {
                continue;
            };
            let result = if active {
                match registration.status() {
                    HotkeyStatus::Registered => Ok(()),
                    _ => registration.resume().map_err(|error| error.to_string()),
                }
            } else {
                registration.suspend();
                Ok(())
            };
            let error = result.err();
            match kind {
                ShortcutKind::DictationHold => self.dictation_hold_error = error.clone(),
                ShortcutKind::DictationToggle => self.dictation_toggle_error = error.clone(),
                ShortcutKind::DictationCancel => self.dictation_cancel_error = error.clone(),
                _ => {}
            }
            if let Some(error) = error {
                errors.push(format!("{}: {error}", kind.label()));
            }
        }
        (!errors.is_empty()).then(|| errors.join("; "))
    }

    fn check_conflicts(&self, kind: ShortcutKind, binding: HotkeyBinding) -> Result<(), String> {
        for other in ShortcutKind::ALL {
            if other == kind {
                continue;
            }
            if self.binding(other) == Some(binding) {
                return Err(format!(
                    "{} is already assigned to {}.",
                    binding.display(HostBackend::current()),
                    other.label()
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn probe(&self, kind: ShortcutKind, binding: HotkeyBinding) -> Result<(), String> {
        self.check_conflicts(kind, binding)?;
        let registration = self
            .registration(kind)
            .ok_or_else(|| "Global shortcut registration is unavailable.".to_owned())?;
        registration
            .probe_binding(binding)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn rebind(
        &mut self,
        kind: ShortcutKind,
        binding: HotkeyBinding,
        save: impl FnOnce(HotkeyBinding) -> Result<(), String>,
    ) -> Result<(), String> {
        self.check_conflicts(kind, binding)?;
        let registration = self
            .registration_mut(kind)
            .ok_or_else(|| "Global shortcut registration is unavailable.".to_owned())?;
        registration
            .rebind(binding, save)
            .map_err(|error| error.to_string())?;
        match kind {
            ShortcutKind::Summon => {
                self.notice = None;
            }
            ShortcutKind::ClipboardHistory => {
                self.history_error = None;
            }
            ShortcutKind::ClipboardSequential => {
                self.sequential_error = None;
            }
            ShortcutKind::DictationHold => {
                self.dictation_hold_error = None;
            }
            ShortcutKind::DictationToggle => {
                self.dictation_toggle_error = None;
            }
            ShortcutKind::DictationCancel => {
                self.dictation_cancel_error = None;
            }
        }
        Ok(())
    }

    pub(crate) fn shortcut_error(&self, kind: ShortcutKind) -> Option<&str> {
        match kind {
            ShortcutKind::DictationHold => self.dictation_hold_error.as_deref(),
            ShortcutKind::DictationToggle => self.dictation_toggle_error.as_deref(),
            ShortcutKind::DictationCancel => self.dictation_cancel_error.as_deref(),
            ShortcutKind::ClipboardHistory => self.history_error.as_deref(),
            ShortcutKind::ClipboardSequential => self.sequential_error.as_deref(),
            ShortcutKind::Summon => self.notice(),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn startup_conflict_keeps_launcher_shortcut_editable() {
        let saved = "Ctrl+Alt+Shift+F23";
        let binding = HotkeyBinding::parse(saved).unwrap();
        let reservation = HotkeyRegistration::register_binding(binding, |_| {}).unwrap();
        let mut hotkeys = Hotkeys::default();
        hotkeys.install(Some(saved), &DictationShortcuts::default(), || {});
        assert!(!hotkeys.primary_registered());
        assert_eq!(hotkeys.binding(ShortcutKind::Summon), Some(binding));

        drop(reservation);
        hotkeys
            .rebind(ShortcutKind::Summon, binding, |confirmed| {
                assert_eq!(confirmed, binding);
                Ok(())
            })
            .unwrap();
        assert!(hotkeys.primary_registered());
    }

    #[test]
    fn disabled_dictation_shortcuts_stay_suspended_until_opted_in() {
        let mut hotkeys = Hotkeys::default();
        let cfg = DictationShortcuts::default();
        hotkeys.install(None, &cfg, || {});
        assert_eq!(
            hotkeys.status(ShortcutKind::DictationHold),
            Some(HotkeyStatus::Suspended)
        );
        assert_eq!(
            hotkeys.status(ShortcutKind::DictationToggle),
            Some(HotkeyStatus::Suspended)
        );
        assert!(hotkeys.apply_dictation(&cfg).is_none());
        assert_eq!(
            hotkeys.status(ShortcutKind::DictationHold),
            Some(HotkeyStatus::Suspended)
        );
    }
}

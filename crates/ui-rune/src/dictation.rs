//! Local dictation state and orchestration.
//!
//! Dictation mirrors Vicinae's feature surface: a catalogue of local Whisper and
//! Parakeet models with resumable downloads, a selected transcription model and
//! language, copy-or-paste delivery, and explicit setup notices when no model is
//! installed or selected. The overlay itself is the single Saydraft-style bar.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use ansa_clipboard::InsertionTarget;
use ansa_dictation::wav::{MAX_RECORDING_MS, classify_clip};
use ansa_dictation::{
    CaptureError, CaptureState, DEFAULT_MODEL_ID, DictationEntry, DownloadProgress, HistoryStore,
    MODELS, MicrophoneDevice, ModelError, ModelInfo, NO_MODEL, Recorder, TranscribeError,
    Transcript, find_model, model_installed, model_path, next_entry_id, now_ms, prune_entries,
    remove_model, transcribe,
};
use ansa_platform_api::foreground::{ForegroundApplication, foreground_application};
use ansa_platform_api::insertion::capture_insertion_target;
use ansa_storage::{SettingKey, SettingValue};
use rune::Tx;

use crate::Launcher;
use crate::dictation_model::download_model;
use crate::settings::{DICTATION_SECTION_INDEX, MODELS_SECTION_INDEX};

/// Logical size of the always-on-top dictation bar window. The visible pill or
/// message card is drawn centred inside this transparent canvas.
pub(crate) const BAR_WIDTH: f32 = 620.0;
pub(crate) const BAR_HEIGHT: f32 = 112.0;
const RETENTION_CHOICES: [u32; 5] = [1, 7, 30, 90, 365];

/// Language choices for Whisper (language code, display name). Parakeet detects
/// its European languages itself. `auto` is always the first entry.
pub(crate) const LANGUAGES: [(&str, &str); 101] = [
    ("auto", "Auto-detect"),
    ("en", "English"),
    ("zh", "Chinese"),
    ("de", "German"),
    ("es", "Spanish"),
    ("ru", "Russian"),
    ("ko", "Korean"),
    ("fr", "French"),
    ("ja", "Japanese"),
    ("pt", "Portuguese"),
    ("tr", "Turkish"),
    ("pl", "Polish"),
    ("ca", "Catalan"),
    ("nl", "Dutch"),
    ("ar", "Arabic"),
    ("sv", "Swedish"),
    ("it", "Italian"),
    ("id", "Indonesian"),
    ("hi", "Hindi"),
    ("fi", "Finnish"),
    ("vi", "Vietnamese"),
    ("he", "Hebrew"),
    ("uk", "Ukrainian"),
    ("el", "Greek"),
    ("ms", "Malay"),
    ("cs", "Czech"),
    ("ro", "Romanian"),
    ("da", "Danish"),
    ("hu", "Hungarian"),
    ("ta", "Tamil"),
    ("no", "Norwegian"),
    ("th", "Thai"),
    ("ur", "Urdu"),
    ("hr", "Croatian"),
    ("bg", "Bulgarian"),
    ("lt", "Lithuanian"),
    ("la", "Latin"),
    ("mi", "Maori"),
    ("ml", "Malayalam"),
    ("cy", "Welsh"),
    ("sk", "Slovak"),
    ("te", "Telugu"),
    ("fa", "Persian"),
    ("lv", "Latvian"),
    ("bn", "Bengali"),
    ("sr", "Serbian"),
    ("az", "Azerbaijani"),
    ("sl", "Slovenian"),
    ("kn", "Kannada"),
    ("et", "Estonian"),
    ("mk", "Macedonian"),
    ("br", "Breton"),
    ("eu", "Basque"),
    ("is", "Icelandic"),
    ("hy", "Armenian"),
    ("ne", "Nepali"),
    ("mn", "Mongolian"),
    ("bs", "Bosnian"),
    ("kk", "Kazakh"),
    ("sq", "Albanian"),
    ("sw", "Swahili"),
    ("gl", "Galician"),
    ("mr", "Marathi"),
    ("pa", "Punjabi"),
    ("si", "Sinhala"),
    ("km", "Khmer"),
    ("sn", "Shona"),
    ("yo", "Yoruba"),
    ("so", "Somali"),
    ("af", "Afrikaans"),
    ("oc", "Occitan"),
    ("ka", "Georgian"),
    ("be", "Belarusian"),
    ("tg", "Tajik"),
    ("sd", "Sindhi"),
    ("gu", "Gujarati"),
    ("am", "Amharic"),
    ("yi", "Yiddish"),
    ("lo", "Lao"),
    ("uz", "Uzbek"),
    ("fo", "Faroese"),
    ("ht", "Haitian Creole"),
    ("ps", "Pashto"),
    ("tk", "Turkmen"),
    ("nn", "Nynorsk"),
    ("mt", "Maltese"),
    ("sa", "Sanskrit"),
    ("lb", "Luxembourgish"),
    ("my", "Myanmar"),
    ("bo", "Tibetan"),
    ("tl", "Tagalog"),
    ("mg", "Malagasy"),
    ("as", "Assamese"),
    ("tt", "Tatar"),
    ("haw", "Hawaiian"),
    ("ln", "Lingala"),
    ("ha", "Hausa"),
    ("ba", "Bashkir"),
    ("jw", "Javanese"),
    ("su", "Sundanese"),
    ("yue", "Cantonese"),
];

pub(crate) fn language_label(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find_map(|&(value, label)| (value == code).then_some(label))
        .unwrap_or("Auto-detect")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DictationAction {
    Copy,
    Paste,
}

impl DictationAction {
    fn parse(value: &str) -> Self {
        if value == "paste" {
            Self::Paste
        } else {
            Self::Copy
        }
    }

    pub(crate) fn setting_value(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Paste => "paste",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy to clipboard",
            Self::Paste => "Paste into active app",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Copy => Self::Paste,
            Self::Paste => Self::Copy,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DictationSettings {
    pub enabled: bool,
    pub hold_enabled: bool,
    pub toggle_enabled: bool,
    pub hold_shortcut: String,
    pub toggle_shortcut: String,
    pub cancel_shortcut: String,
    pub microphone: String,
    pub model: String,
    pub language: String,
    pub action: DictationAction,
    pub history_enabled: bool,
    pub retention_days: u32,
}

impl Default for DictationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hold_enabled: false,
            toggle_enabled: false,
            hold_shortcut: "Ctrl+Alt+H".to_owned(),
            toggle_shortcut: "Ctrl+Alt+D".to_owned(),
            cancel_shortcut: "Ctrl+Alt+Escape".to_owned(),
            microphone: "system-default".to_owned(),
            model: DEFAULT_MODEL_ID.to_owned(),
            language: "auto".to_owned(),
            action: DictationAction::Copy,
            history_enabled: false,
            retention_days: 7,
        }
    }
}

impl DictationSettings {
    pub(crate) fn load(driver: &ansa_alpha::DailyDriver) -> Self {
        let bool_value = |key: SettingKey| {
            matches!(
                driver.get_or_default(key).map(|snapshot| snapshot.value),
                Ok(SettingValue::Bool(true))
            )
        };
        let hotkey =
            |key: SettingKey| match driver.get_or_default(key).map(|snapshot| snapshot.value) {
                Ok(SettingValue::Hotkey(text)) => text,
                _ => match key.default_value() {
                    SettingValue::Hotkey(text) => text,
                    _ => String::new(),
                },
            };
        let text = |key: SettingKey| match driver.get_or_default(key).map(|snapshot| snapshot.value)
        {
            Ok(SettingValue::Text(value)) => value,
            _ => match key.default_value() {
                SettingValue::Text(value) => value,
                _ => String::new(),
            },
        };
        let microphone = text(SettingKey::DictationMicrophone);
        let microphone = if microphone.trim().is_empty() {
            "system-default".to_owned()
        } else {
            microphone
        };
        let model_raw = text(SettingKey::DictationModel);
        let model = if model_raw == NO_MODEL || find_model(&model_raw).is_some() {
            model_raw
        } else {
            NO_MODEL.to_owned()
        };
        let language_raw = text(SettingKey::DictationLanguage);
        let language = if LANGUAGES.iter().any(|&(code, _)| code == language_raw) {
            language_raw
        } else {
            "auto".to_owned()
        };
        let action = DictationAction::parse(&text(SettingKey::DictationAction));
        let retention_days = match driver
            .get_or_default(SettingKey::DictationHistoryRetentionDays)
            .map(|snapshot| snapshot.value)
        {
            Ok(SettingValue::Days(days)) => days.clamp(1, 365),
            _ => 7,
        };
        Self {
            enabled: bool_value(SettingKey::DictationEnabled),
            hold_enabled: bool_value(SettingKey::DictationHoldEnabled),
            toggle_enabled: bool_value(SettingKey::DictationToggleEnabled),
            hold_shortcut: hotkey(SettingKey::DictationHoldShortcut),
            toggle_shortcut: hotkey(SettingKey::DictationToggleShortcut),
            cancel_shortcut: hotkey(SettingKey::DictationCancelShortcut),
            microphone,
            model,
            language,
            action,
            history_enabled: bool_value(SettingKey::DictationHistoryEnabled),
            retention_days,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DictationMode {
    Hold,
    Toggle,
    Manual,
}

impl DictationMode {
    pub(crate) fn hands_free(self) -> bool {
        !matches!(self, Self::Hold)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DictationNoticeAction {
    OpenDictationSettings,
    OpenModelsSettings,
}

impl DictationNoticeAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::OpenDictationSettings => "Fix",
            Self::OpenModelsSettings => "Open",
        }
    }
}

/// Final or error state shown as the Saydraft message bar.
#[derive(Clone, Debug)]
pub(crate) enum DictationNoticeKind {
    Delivered {
        words: usize,
        label: &'static str,
    },
    NotInserted {
        detail: String,
    },
    Error {
        title: String,
        message: String,
        action: Option<DictationNoticeAction>,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum DictationPhase {
    Idle,
    Preparing {
        mode: DictationMode,
    },
    Recording {
        mode: DictationMode,
    },
    Transcribing,
    Notice {
        kind: DictationNoticeKind,
        since: Instant,
        auto_close: Option<Duration>,
    },
}

pub(crate) enum DictationWorkerEvent {
    RecorderStarted {
        generation: u64,
        result: Result<Recorder, CaptureError>,
    },
    Transcribed {
        generation: u64,
        result: Result<Transcript, TranscribeError>,
    },
}

pub(crate) enum ModelDownloadEvent {
    Progress {
        id: String,
        progress: DownloadProgress,
    },
    Finished {
        id: String,
        result: Result<(), ModelError>,
    },
}

pub(crate) struct ModelDownloadState {
    pub progress: DownloadProgress,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) struct DictationUi {
    pub settings: DictationSettings,
    pub phase: DictationPhase,
    pub phase_started: Instant,
    last_bar_frame: Instant,
    pub recorder: Option<Recorder>,
    pub hud_window: Option<rune::WindowHandle>,
    pub devices: Vec<MicrophoneDevice>,
    pub devices_error: Option<String>,
    pub devices_rx: Option<Receiver<Result<Vec<MicrophoneDevice>, CaptureError>>>,
    pub last_devices: Instant,
    pub model_downloads: HashMap<String, ModelDownloadState>,
    pub download_tx: Sender<ModelDownloadEvent>,
    pub download_rx: Receiver<ModelDownloadEvent>,
    pub delete_confirm: Option<String>,
    pub picker: Option<DictationPicker>,
    pub history_store: Option<HistoryStore>,
    pub history: Vec<DictationEntry>,
    pub history_error: Option<String>,
    pub history_confirm_clear: bool,
    pub notice: Option<String>,
    pub worker_rx: Option<Receiver<DictationWorkerEvent>>,
    pub worker_cancel: Option<Arc<AtomicBool>>,
    pub generation: u64,
    pub target: Option<InsertionTarget>,
    pub target_app: Option<ForegroundApplication>,
    pub last_foreign_app: Option<ForegroundApplication>,
    pub focus_changed: bool,
    pub last_focus_poll: Instant,
    pub pending_duration_ms: u64,
    pub finish_pending: bool,
    pub data_dir: PathBuf,
}

impl Default for DictationUi {
    fn default() -> Self {
        let (download_tx, download_rx) = mpsc::channel();
        Self {
            settings: DictationSettings::default(),
            phase: DictationPhase::Idle,
            phase_started: Instant::now(),
            last_bar_frame: Instant::now(),
            recorder: None,
            hud_window: None,
            devices: Vec::new(),
            devices_error: None,
            devices_rx: None,
            last_devices: Instant::now() - Duration::from_secs(60),
            model_downloads: HashMap::new(),
            download_tx,
            download_rx,
            delete_confirm: None,
            picker: None,
            history_store: None,
            history: Vec::new(),
            history_error: None,
            history_confirm_clear: false,
            notice: None,
            worker_rx: None,
            worker_cancel: None,
            generation: 0,
            target: None,
            target_app: None,
            last_foreign_app: None,
            focus_changed: false,
            last_focus_poll: Instant::now(),
            pending_duration_ms: 0,
            finish_pending: false,
            data_dir: PathBuf::new(),
        }
    }
}

impl DictationUi {
    pub(crate) fn hotkey_config(&self) -> crate::hotkeys::DictationShortcuts {
        crate::hotkeys::DictationShortcuts {
            master_enabled: self.settings.enabled,
            hold_enabled: self.settings.hold_enabled,
            toggle_enabled: self.settings.toggle_enabled,
            hold: self.settings.hold_shortcut.clone(),
            toggle: self.settings.toggle_shortcut.clone(),
            cancel: self.settings.cancel_shortcut.clone(),
        }
    }

    pub(crate) fn is_recording(&self) -> bool {
        matches!(self.phase, DictationPhase::Recording { .. })
    }

    pub(crate) fn is_preparing(&self) -> bool {
        matches!(self.phase, DictationPhase::Preparing { .. })
    }

    pub(crate) fn is_active_capture(&self) -> bool {
        matches!(
            self.phase,
            DictationPhase::Preparing { .. } | DictationPhase::Recording { .. }
        )
    }

    pub(crate) fn microphone_label(&self) -> String {
        if self.settings.microphone == "system-default" {
            return "System default".to_owned();
        }
        self.devices
            .iter()
            .find(|device| device.id == self.settings.microphone)
            .map(|device| device.name.clone())
            .unwrap_or_else(|| format!("{} (not connected)", self.settings.microphone))
    }

    pub(crate) fn current_mode(&self) -> Option<DictationMode> {
        match &self.phase {
            DictationPhase::Preparing { mode } | DictationPhase::Recording { mode } => Some(*mode),
            _ => None,
        }
    }

    /// Model selected in settings if it is present on disk.
    pub(crate) fn selected_model(&self) -> Option<&'static ModelInfo> {
        if self.settings.model == NO_MODEL {
            return None;
        }
        let model = find_model(&self.settings.model)?;
        model_installed(&self.data_dir, model).then_some(model)
    }

    /// Selected model row even when its file is missing (for settings copy).
    pub(crate) fn selected_model_info(&self) -> Option<&'static ModelInfo> {
        if self.settings.model == NO_MODEL {
            return None;
        }
        find_model(&self.settings.model)
    }

    pub(crate) fn any_model_installed(&self) -> bool {
        MODELS
            .iter()
            .any(|model| model_installed(&self.data_dir, model))
    }

    pub(crate) fn model_is_installed(&self, id: &str) -> bool {
        find_model(id).is_some_and(|model| model_installed(&self.data_dir, model))
    }

    pub(crate) fn download_progress(&self, id: &str) -> Option<DownloadProgress> {
        self.model_downloads.get(id).map(|state| state.progress)
    }
}

fn persist_setting(
    driver: &ansa_alpha::DailyDriver,
    key: SettingKey,
    value: SettingValue,
) -> Result<(), String> {
    let revision = driver
        .get_setting(key)
        .map_err(|error| error.to_string())?
        .and_then(|snapshot| snapshot.revision);
    driver
        .set_setting(key, &value, revision)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn own_application(app: &ForegroundApplication) -> bool {
    app.process_id == Some(std::process::id())
}

fn same_application(a: &ForegroundApplication, b: &ForegroundApplication) -> bool {
    match (a.process_id, b.process_id) {
        (Some(left), Some(right)) => left == right,
        _ => a.id.eq_ignore_ascii_case(&b.id) || a.name.eq_ignore_ascii_case(&b.name),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeliveryOutcome {
    Delivered(&'static str),
    AlreadyCopied,
    NeedsClipboard,
    ClipboardUnavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DictationPicker {
    Model,
    Language,
}

impl Launcher {
    pub(crate) fn dictation_load(&mut self) {
        let settings = self
            .driver
            .as_ref()
            .map(DictationSettings::load)
            .unwrap_or_default();
        self.dictation.settings = settings;
        self.dictation.data_dir = self.data_dir.clone();
        if self.dictation.settings.history_enabled {
            self.dictation_open_history_store();
            if let Some(store) = self.dictation.history_store.as_ref() {
                match store.load() {
                    Ok(mut entries) => {
                        prune_entries(
                            &mut entries,
                            self.dictation.settings.retention_days,
                            now_ms(),
                        );
                        self.dictation.history = entries;
                        self.dictation.history_error = None;
                    }
                    Err(error) => self.dictation.history_error = Some(error.to_string()),
                }
            }
        }
        self.dictation_spawn_devices();
    }

    fn dictation_open_history_store(&mut self) {
        if self.dictation.history_store.is_some() {
            return;
        }
        match HistoryStore::open(&self.data_dir) {
            Ok(store) => {
                self.dictation.history_store = Some(store);
                self.dictation.history_error = None;
            }
            Err(error) => {
                self.dictation.history_error = Some(error.to_string());
            }
        }
    }

    pub(crate) fn dictation_spawn_devices(&mut self) {
        if self.dictation.devices_rx.is_some() {
            return;
        }
        self.dictation.last_devices = Instant::now();
        let (tx, rx) = mpsc::channel();
        let wake = self.handle.clone();
        std::thread::spawn(move || {
            let result =
                std::panic::catch_unwind(ansa_dictation::list_devices).unwrap_or_else(|_| {
                    Err(CaptureError::Failed("Microphone list failed.".to_owned()))
                });
            let _ = tx.send(result);
            wake.wake();
        });
        self.dictation.devices_rx = Some(rx);
    }

    pub(crate) fn dictation_refresh_backend(&mut self) {
        self.dictation_spawn_devices();
    }

    fn dictation_persist(&mut self, key: SettingKey, value: SettingValue) -> bool {
        let result = self
            .driver
            .as_ref()
            .ok_or_else(|| "Storage is unavailable".to_owned())
            .and_then(|driver| persist_setting(driver, key, value));
        match result {
            Ok(()) => true,
            Err(error) => {
                self.dictation.notice = Some(format!("Could not save dictation setting: {error}"));
                false
            }
        }
    }

    fn dictation_apply_hotkeys(&mut self) {
        let cfg = self.dictation.hotkey_config();
        if let Some(error) = self.hotkeys.apply_dictation(&cfg) {
            self.dictation.notice = Some(error);
        }
    }

    pub(crate) fn dictation_set_enabled(&mut self, enabled: bool) {
        if !self.dictation_persist(SettingKey::DictationEnabled, SettingValue::Bool(enabled)) {
            return;
        }
        self.dictation.settings.enabled = enabled;
        self.dictation.notice = if enabled {
            None
        } else {
            Some("Dictation is off.".to_owned())
        };
        self.dictation_apply_hotkeys();
        if enabled {
            self.dictation_refresh_backend();
        }
    }

    pub(crate) fn dictation_set_hold_enabled(&mut self, enabled: bool) {
        if !self.dictation.settings.enabled {
            self.dictation.notice = Some("Enable Dictation first.".to_owned());
            return;
        }
        if !self.dictation_persist(
            SettingKey::DictationHoldEnabled,
            SettingValue::Bool(enabled),
        ) {
            return;
        }
        self.dictation.settings.hold_enabled = enabled;
        self.dictation.notice = None;
        self.dictation_apply_hotkeys();
    }

    pub(crate) fn dictation_set_toggle_enabled(&mut self, enabled: bool) {
        if !self.dictation.settings.enabled {
            self.dictation.notice = Some("Enable Dictation first.".to_owned());
            return;
        }
        if !self.dictation_persist(
            SettingKey::DictationToggleEnabled,
            SettingValue::Bool(enabled),
        ) {
            return;
        }
        self.dictation.settings.toggle_enabled = enabled;
        self.dictation.notice = None;
        self.dictation_apply_hotkeys();
    }

    pub(crate) fn dictation_select_microphone(&mut self, id: String) {
        if !self.dictation_persist(
            SettingKey::DictationMicrophone,
            SettingValue::Text(id.clone()),
        ) {
            return;
        }
        self.dictation.settings.microphone = id;
        self.dictation.notice = None;
    }

    pub(crate) fn dictation_cycle_microphone(&mut self) {
        if self.dictation.devices.is_empty() {
            self.dictation_spawn_devices();
            self.dictation.notice = Some("Looking for microphones\u{2026}".to_owned());
            return;
        }
        let mut ids: Vec<String> = vec!["system-default".to_owned()];
        ids.extend(
            self.dictation
                .devices
                .iter()
                .map(|device| device.id.clone()),
        );
        let current = ids
            .iter()
            .position(|id| *id == self.dictation.settings.microphone)
            .unwrap_or(0);
        let next = ids[(current + 1) % ids.len()].clone();
        self.dictation_select_microphone(next);
    }

    pub(crate) fn dictation_toggle_picker(&mut self, picker: DictationPicker) {
        self.dictation.picker = (self.dictation.picker != Some(picker)).then_some(picker);
    }

    pub(crate) fn dictation_select_model(&mut self, id: &'static str) {
        if self.dictation.is_active_capture()
            || matches!(self.dictation.phase, DictationPhase::Transcribing)
        {
            self.dictation.notice = Some("Stop dictation before changing the model.".to_owned());
            return;
        }
        if id != NO_MODEL && !self.dictation.model_is_installed(id) {
            return;
        }
        if !self.dictation_persist(
            SettingKey::DictationModel,
            SettingValue::Text(id.to_owned()),
        ) {
            return;
        }
        self.dictation.settings.model = id.to_owned();
        self.dictation.picker = None;
        self.dictation.notice = None;
    }

    pub(crate) fn dictation_select_language(&mut self, code: &'static str) {
        if !self.dictation_persist(
            SettingKey::DictationLanguage,
            SettingValue::Text(code.to_owned()),
        ) {
            return;
        }
        self.dictation.settings.language = code.to_owned();
        self.dictation.picker = None;
        self.dictation.notice = None;
    }

    pub(crate) fn dictation_cycle_action(&mut self) {
        let next = self.dictation.settings.action.next();
        if !self.dictation_persist(
            SettingKey::DictationAction,
            SettingValue::Text(next.setting_value().to_owned()),
        ) {
            return;
        }
        self.dictation.settings.action = next;
        self.dictation.notice = None;
    }

    // --- Model download page -------------------------------------------------

    pub(crate) fn dictation_model_download(&mut self, id: String) {
        let Some(model) = find_model(&id).filter(|model| !model_installed(&self.data_dir, model))
        else {
            return;
        };
        if self.dictation.model_downloads.contains_key(&id) {
            return;
        }
        if self.dictation.is_active_capture()
            || matches!(self.dictation.phase, DictationPhase::Transcribing)
        {
            self.dictation.notice = Some("Stop dictation before downloading a model.".to_owned());
            return;
        }
        let total = model.download_size();
        let cancel = Arc::new(AtomicBool::new(false));
        self.dictation.model_downloads.insert(
            id.clone(),
            ModelDownloadState {
                progress: DownloadProgress {
                    downloaded: 0,
                    total,
                },
                cancel: Arc::clone(&cancel),
            },
        );
        self.dictation.delete_confirm = None;
        self.dictation.notice = None;
        let data_dir = self.data_dir.clone();
        let events = self.dictation.download_tx.clone();
        let wake = self.handle.clone();
        std::thread::spawn(move || {
            let progress_tx = events.clone();
            let progress_wake = wake.clone();
            let progress_id = id.clone();
            let result = download_model(&data_dir, model, &cancel, move |progress| {
                let _ = progress_tx.send(ModelDownloadEvent::Progress {
                    id: progress_id.clone(),
                    progress,
                });
                progress_wake.wake();
            });
            let _ = events.send(ModelDownloadEvent::Finished { id, result });
            wake.wake();
        });
    }

    pub(crate) fn dictation_model_cancel_download(&mut self, id: &str) {
        if let Some(state) = self.dictation.model_downloads.get(id) {
            state.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn dictation_model_delete_request(&mut self, id: String) {
        if self.dictation.model_downloads.contains_key(&id) {
            return;
        }
        self.dictation.delete_confirm = Some(id);
        self.dictation.notice = None;
    }

    pub(crate) fn dictation_model_delete_cancel(&mut self) {
        self.dictation.delete_confirm = None;
    }

    pub(crate) fn dictation_model_delete_confirm(&mut self, id: &str) {
        if self.dictation.model_downloads.contains_key(id) {
            return;
        }
        let Some(model) = find_model(id) else {
            return;
        };
        self.dictation.delete_confirm = None;
        match remove_model(&self.data_dir, model) {
            Ok(()) => {
                if self.dictation.settings.model == id {
                    let _ = self.dictation_persist(
                        SettingKey::DictationModel,
                        SettingValue::Text(NO_MODEL.to_owned()),
                    );
                    self.dictation.settings.model = NO_MODEL.to_owned();
                }
                self.dictation.notice = Some(format!("Removed {}.", model.name));
            }
            Err(error) => {
                self.dictation.notice = Some(format!("Could not remove {}: {error}", model.name));
            }
        }
    }

    // --- History -------------------------------------------------------------

    pub(crate) fn dictation_history_set_enabled(&mut self, enabled: bool) {
        if enabled {
            if self.dictation.history_store.is_none() {
                match HistoryStore::open(&self.data_dir) {
                    Ok(store) => self.dictation.history_store = Some(store),
                    Err(error) => {
                        self.dictation.history_error = Some(error.to_string());
                        return;
                    }
                }
            }
            let loaded = self
                .dictation
                .history_store
                .as_ref()
                .map(HistoryStore::load)
                .transpose();
            if let Err(error) = loaded {
                self.dictation.history_error = Some(error.to_string());
                return;
            }
        }
        if !self.dictation_persist(
            SettingKey::DictationHistoryEnabled,
            SettingValue::Bool(enabled),
        ) {
            return;
        }
        self.dictation.settings.history_enabled = enabled;
        if enabled {
            if let Some(Ok(mut entries)) = self
                .dictation
                .history_store
                .as_ref()
                .map(HistoryStore::load)
            {
                prune_entries(
                    &mut entries,
                    self.dictation.settings.retention_days,
                    now_ms(),
                );
                if let Some(store) = self.dictation.history_store.as_ref() {
                    let _ = store.save(&entries);
                }
                self.dictation.history = entries;
                self.dictation.history_error = None;
            }
        } else {
            self.dictation.history.clear();
            if self.dictation.history_store.is_none() {
                self.dictation_open_history_store();
            }
            if let Some(store) = self.dictation.history_store.as_ref() {
                let _ = store.save(&[]);
            }
            self.dictation.history_confirm_clear = false;
        }
    }

    pub(crate) fn dictation_history_cycle_retention(&mut self) {
        let current = self.dictation.settings.retention_days;
        let index = RETENTION_CHOICES
            .iter()
            .position(|days| *days == current)
            .unwrap_or(1);
        let next = RETENTION_CHOICES[(index + 1) % RETENTION_CHOICES.len()];
        if !self.dictation_persist(
            SettingKey::DictationHistoryRetentionDays,
            SettingValue::Days(next),
        ) {
            return;
        }
        self.dictation.settings.retention_days = next;
        self.dictation_history_prune_and_save();
    }

    fn dictation_history_prune_and_save(&mut self) {
        prune_entries(
            &mut self.dictation.history,
            self.dictation.settings.retention_days,
            now_ms(),
        );
        self.dictation_save_history();
    }

    fn dictation_save_history(&mut self) {
        if let Some(store) = self.dictation.history_store.as_ref() {
            if let Err(error) = store.save(&self.dictation.history) {
                self.dictation.history_error = Some(error.to_string());
            } else {
                self.dictation.history_error = None;
            }
        }
    }

    pub(crate) fn dictation_history_delete(&mut self, id: u64) {
        self.dictation.history.retain(|entry| entry.id != id);
        self.dictation_save_history();
    }

    pub(crate) fn dictation_history_clear_request(&mut self) {
        if self.dictation.history.is_empty() {
            return;
        }
        if self.dictation.history_confirm_clear {
            self.dictation.history.clear();
            self.dictation.history_confirm_clear = false;
            self.dictation_save_history();
            self.dictation.notice = Some("Dictation history cleared.".to_owned());
        } else {
            self.dictation.history_confirm_clear = true;
        }
    }

    pub(crate) fn dictation_history_cancel_clear(&mut self) {
        self.dictation.history_confirm_clear = false;
    }

    fn dictation_record_history(&mut self, text: &str, duration_ms: u64) {
        if !self.dictation.settings.history_enabled {
            return;
        }
        if self.dictation.history_store.is_none() {
            self.dictation_open_history_store();
        }
        let now = now_ms();
        let id = next_entry_id(&self.dictation.history, now);
        self.dictation.history.insert(
            0,
            DictationEntry {
                id,
                text: text.to_owned(),
                created_at_ms: now,
                duration_ms,
            },
        );
        prune_entries(
            &mut self.dictation.history,
            self.dictation.settings.retention_days,
            now,
        );
        self.dictation_save_history();
    }

    // --- Recording flow ------------------------------------------------------

    pub(crate) fn dictation_shortcut_pressed(&mut self, mode: DictationMode, tx: &mut Tx) {
        if mode == DictationMode::Hold {
            if matches!(
                self.dictation.phase,
                DictationPhase::Idle | DictationPhase::Notice { .. }
            ) {
                self.dictation_start(mode, tx);
            }
            return;
        }
        match &self.dictation.phase {
            DictationPhase::Preparing { .. } | DictationPhase::Recording { .. } => {
                self.dictation_finish(tx);
            }
            DictationPhase::Transcribing => self.dictation_cancel(tx),
            DictationPhase::Idle | DictationPhase::Notice { .. } => {
                self.dictation_start(mode, tx);
            }
        }
    }

    pub(crate) fn dictation_hold_released(&mut self, tx: &mut Tx) {
        if self.dictation.current_mode() != Some(DictationMode::Hold) {
            return;
        }
        if self.dictation.is_preparing() {
            self.dictation.finish_pending = true;
            return;
        }
        if self.dictation.is_recording() {
            self.dictation_finish(tx);
        }
    }

    pub(crate) fn dictation_cancel_shortcut(&mut self, tx: &mut Tx) {
        if matches!(self.dictation.phase, DictationPhase::Idle) {
            return;
        }
        self.dictation_cancel(tx);
    }

    pub(crate) fn dictation_start_manual(&mut self, tx: &mut Tx) {
        match &self.dictation.phase {
            DictationPhase::Preparing { .. } | DictationPhase::Recording { .. } => {
                self.dictation_finish(tx);
            }
            DictationPhase::Transcribing => self.dictation_cancel(tx),
            DictationPhase::Idle | DictationPhase::Notice { .. } => {
                self.dictation_start(DictationMode::Manual, tx);
            }
        }
    }

    pub(crate) fn dictation_finish_from_ui(&mut self, tx: &mut Tx) {
        self.dictation_finish(tx);
    }

    pub(crate) fn dictation_cancel_from_ui(&mut self, tx: &mut Tx) {
        self.dictation_cancel(tx);
    }

    fn dictation_start(&mut self, mode: DictationMode, tx: &mut Tx) {
        self.dictation.notice = None;
        if !self.dictation.settings.enabled {
            self.dictation_show_notice(
                DictationNoticeKind::Error {
                    title: "Dictation is off".to_owned(),
                    message: "Turn it on in Settings \u{2192} Dictation.".to_owned(),
                    action: Some(DictationNoticeAction::OpenDictationSettings),
                },
                None,
                tx,
            );
            return;
        }
        self.dictation.picker = None;
        if self.dictation.selected_model().is_none()
            && (self.dictation.selected_model_info().is_some()
                || !self.dictation.any_model_installed())
        {
            self.dictation_show_notice(
                DictationNoticeKind::Error {
                    title: "Speech model isn't installed".to_owned(),
                    message: "Download it in Settings \u{2192} Models.".to_owned(),
                    action: Some(DictationNoticeAction::OpenModelsSettings),
                },
                None,
                tx,
            );
            return;
        }
        if self.dictation.selected_model().is_none() {
            self.dictation_show_notice(
                DictationNoticeKind::Error {
                    title: "Choose a transcription model".to_owned(),
                    message: "Pick one in Settings \u{2192} Dictation.".to_owned(),
                    action: Some(DictationNoticeAction::OpenDictationSettings),
                },
                None,
                tx,
            );
            return;
        }

        self.dictation.generation = self.dictation.generation.wrapping_add(1);
        let generation = self.dictation.generation;
        let launcher_in_front = self.visible || self.settings_open;
        let foreground = foreground_application();
        let (target, app) = if launcher_in_front {
            (
                self.local.insertion_target.clone(),
                self.dictation.last_foreign_app.clone(),
            )
        } else {
            let target = capture_insertion_target(self.native_hwnd(), generation);
            let app = foreground.filter(|candidate| !own_application(candidate));
            (target, app)
        };
        self.dictation.last_foreign_app = app.clone();
        self.dictation.target = target;
        self.dictation.target_app = app;
        self.dictation.focus_changed = false;
        self.dictation.finish_pending = false;
        self.dictation.recorder = None;
        self.dictation.pending_duration_ms = 0;
        self.dictation.phase = DictationPhase::Preparing { mode };
        self.dictation.phase_started = Instant::now();
        self.dictation.last_focus_poll = Instant::now();
        let device = if self.dictation.settings.microphone == "system-default" {
            None
        } else {
            Some(self.dictation.settings.microphone.clone())
        };
        let (worker_tx, worker_rx) = mpsc::channel();
        let wake = self.handle.clone();
        std::thread::spawn(move || {
            let result = Recorder::start(device.as_deref());
            let _ = worker_tx.send(DictationWorkerEvent::RecorderStarted { generation, result });
            wake.wake();
        });
        self.dictation.worker_rx = Some(worker_rx);
        if launcher_in_front {
            // Hide the launcher; Settings stays usable during manual recording.
            self.dismiss(false);
        }
        self.dictation_open_bar();
        tx.wake_after(Duration::from_millis(40));
    }

    pub(crate) fn dictation_finish(&mut self, tx: &mut Tx) {
        match &self.dictation.phase {
            DictationPhase::Preparing { .. } => {
                self.dictation.finish_pending = true;
                tx.wake_after(Duration::from_millis(30));
                return;
            }
            DictationPhase::Recording { .. } => {}
            _ => return,
        }
        let Some(recorder) = self.dictation.recorder.take() else {
            self.dictation.phase = DictationPhase::Idle;
            self.dictation_close_bar();
            return;
        };
        match recorder.stop() {
            Ok(mut recording) => {
                let duration_ms = recording.duration_ms;
                let samples = std::mem::take(&mut recording.samples);
                recording.zeroize();
                if let Err(error) = validate_recording(&samples) {
                    self.dictation_show_notice(
                        DictationNoticeKind::Error {
                            title: "Nothing to transcribe".to_owned(),
                            message: error,
                            action: None,
                        },
                        None,
                        tx,
                    );
                    return;
                }
                let Some(model) = self.dictation.selected_model() else {
                    self.dictation_show_notice(
                        DictationNoticeKind::Error {
                            title: "Choose a transcription model".to_owned(),
                            message: "Pick one in Settings \u{2192} Dictation.".to_owned(),
                            action: Some(DictationNoticeAction::OpenDictationSettings),
                        },
                        None,
                        tx,
                    );
                    return;
                };
                let model_path = model_path(&self.data_dir, model);
                let language = self.dictation.settings.language.clone();
                let generation = self.dictation.generation;
                let cancel = Arc::new(AtomicBool::new(false));
                self.dictation.worker_cancel = Some(Arc::clone(&cancel));
                let (worker_tx, worker_rx) = mpsc::channel();
                let wake = self.handle.clone();
                std::thread::spawn(move || {
                    let mut samples = samples;
                    let result = transcribe(model, &model_path, &samples, &language, "", &cancel);
                    samples.fill(0);
                    let _ =
                        worker_tx.send(DictationWorkerEvent::Transcribed { generation, result });
                    wake.wake();
                });
                self.dictation.worker_rx = Some(worker_rx);
                self.dictation.pending_duration_ms = duration_ms;
                self.dictation.phase = DictationPhase::Transcribing;
                self.dictation.phase_started = Instant::now();
                self.dictation_open_bar();
                tx.wake_after(Duration::from_millis(40));
            }
            Err(error) => {
                self.dictation_show_notice(
                    DictationNoticeKind::Error {
                        title: if matches!(error, CaptureError::DeviceLost(_)) {
                            "Microphone disconnected".to_owned()
                        } else {
                            "Recording failed".to_owned()
                        },
                        message: error.to_string(),
                        action: Some(DictationNoticeAction::OpenDictationSettings),
                    },
                    None,
                    tx,
                );
            }
        }
    }

    pub(crate) fn dictation_cancel(&mut self, _tx: &mut Tx) {
        self.dictation.generation = self.dictation.generation.wrapping_add(1);
        if let Some(recorder) = self.dictation.recorder.take() {
            recorder.cancel();
        }
        if let Some(cancel) = self.dictation.worker_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.dictation.worker_rx = None;
        self.dictation.finish_pending = false;
        self.dictation.pending_duration_ms = 0;
        self.dictation.target = None;
        self.dictation.target_app = None;
        self.dictation.focus_changed = false;
        self.dictation.phase = DictationPhase::Idle;
        self.dictation_close_bar();
    }

    // --- Saydraft bar notices -------------------------------------------------

    fn dictation_open_bar(&mut self) {
        if self.dictation.hud_window.is_none() {
            let display = self
                .main_window
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().and_then(|window| window.display()));
            self.dictation.hud_window = Some(
                self.handle
                    .open_shared_window(dictation_bar_spec(display.as_ref())),
            );
        }
        if let Some(window) = self.dictation.hud_window.as_ref() {
            window.show();
        }
    }

    pub(crate) fn dictation_close_bar(&mut self) {
        if let Some(window) = &self.dictation.hud_window {
            window.hide();
        }
    }

    fn dictation_show_notice(
        &mut self,
        kind: DictationNoticeKind,
        auto_close: Option<Duration>,
        tx: &mut Tx,
    ) {
        self.dictation.generation = self.dictation.generation.wrapping_add(1);
        if let Some(recorder) = self.dictation.recorder.take() {
            recorder.cancel();
        }
        if let Some(cancel) = self.dictation.worker_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.dictation.worker_rx = None;
        self.dictation.recorder = None;
        self.dictation.finish_pending = false;
        self.dictation.target = None;
        self.dictation.target_app = None;
        self.dictation.focus_changed = false;
        self.dictation.phase = DictationPhase::Notice {
            kind,
            since: Instant::now(),
            auto_close,
        };
        self.dictation.phase_started = Instant::now();
        self.dictation_open_bar();
        tx.wake_after(Duration::from_millis(40));
    }

    pub(crate) fn dictation_dismiss_notice(&mut self, tx: &mut Tx) {
        if matches!(self.dictation.phase, DictationPhase::Notice { .. }) {
            self.dictation.phase = DictationPhase::Idle;
            self.dictation_close_bar();
            tx.wake_after(Duration::from_millis(30));
        }
    }

    pub(crate) fn dictation_notice_action(&mut self, tx: &mut Tx) {
        let action = match &self.dictation.phase {
            DictationPhase::Notice {
                kind:
                    DictationNoticeKind::Error {
                        action: Some(action),
                        ..
                    },
                ..
            } => *action,
            _ => return,
        };
        self.dictation.phase = DictationPhase::Idle;
        self.dictation_close_bar();
        let section = match action {
            DictationNoticeAction::OpenDictationSettings => DICTATION_SECTION_INDEX,
            DictationNoticeAction::OpenModelsSettings => MODELS_SECTION_INDEX,
        };
        self.dictation_open_section(section, tx);
    }

    pub(crate) fn dictation_open_section(&mut self, section: usize, tx: &mut Tx) {
        self.dictation.picker = None;
        self.settings.section = section;
        self.settings.extension = None;
        self.settings.selected_command = None;
        if self.settings_open {
            self.settings.reset_open();
            if let Some(window) = self.settings_window.as_ref() {
                window.focus();
            }
            tx.instant();
        } else {
            self.show_settings(tx);
        }
    }

    // --- Delivery ------------------------------------------------------------

    fn dictation_target_still_valid(&mut self) -> bool {
        if let Some(current) = foreground_application()
            && !own_application(&current)
            && let Some(target_app) = self.dictation.target_app.as_ref()
            && !same_application(&current, target_app)
        {
            self.dictation.focus_changed = true;
        }
        if let Some(target_app) = self.dictation.target_app.as_ref()
            && let Some(last) = self.dictation.last_foreign_app.as_ref()
            && !same_application(last, target_app)
        {
            self.dictation.focus_changed = true;
        }
        self.dictation.target.is_some() && !self.dictation.focus_changed
    }

    fn deliver_transcript(&mut self, text: &str) -> DeliveryOutcome {
        if self.dictation.settings.action == DictationAction::Copy {
            return if self.copy_text(text).is_ok() {
                DeliveryOutcome::Delivered("Copied")
            } else {
                DeliveryOutcome::ClipboardUnavailable
            };
        }
        if !self.dictation_target_still_valid() {
            return DeliveryOutcome::NeedsClipboard;
        }
        let Some(target) = self.dictation.target.clone() else {
            return DeliveryOutcome::NeedsClipboard;
        };
        match crate::features::run_insertion_paste(
            text.to_owned(),
            Some(target),
            true,
            self.native_hwnd(),
        ) {
            Ok(ansa_clipboard::InsertionOutcome::Inserted { .. }) => {
                DeliveryOutcome::Delivered("Inserted")
            }
            Ok(ansa_clipboard::InsertionOutcome::Unverified { .. }) => {
                DeliveryOutcome::Delivered("Paste sent")
            }
            Ok(ansa_clipboard::InsertionOutcome::CopyFallback { .. })
            | Ok(ansa_clipboard::InsertionOutcome::Copied { .. })
            | Ok(ansa_clipboard::InsertionOutcome::Denied { copied: true, .. }) => {
                DeliveryOutcome::AlreadyCopied
            }
            Ok(ansa_clipboard::InsertionOutcome::ClipboardConflict) => {
                DeliveryOutcome::ClipboardUnavailable
            }
            Ok(ansa_clipboard::InsertionOutcome::Denied { copied: false, .. }) | Err(_) => {
                DeliveryOutcome::NeedsClipboard
            }
        }
    }

    fn dictation_handle_transcript(&mut self, transcript: Transcript, tx: &mut Tx) {
        let text = transcript.text.trim().to_owned();
        if text.is_empty() {
            self.dictation_show_notice(
                DictationNoticeKind::Error {
                    title: "No speech detected".to_owned(),
                    message: "No speech was heard in the recording.".to_owned(),
                    action: None,
                },
                None,
                tx,
            );
            return;
        }
        let duration_ms = self.dictation.pending_duration_ms;
        self.dictation.pending_duration_ms = 0;
        self.dictation_record_history(&text, duration_ms);
        let words = text.split_whitespace().count();
        let outcome = self.deliver_transcript(&text);
        let kind = match outcome {
            DeliveryOutcome::Delivered(label) => DictationNoticeKind::Delivered { words, label },
            DeliveryOutcome::ClipboardUnavailable
                if self.dictation.settings.action == DictationAction::Copy =>
            {
                DictationNoticeKind::Error {
                    title: "Couldn't copy dictation".to_owned(),
                    message: "The clipboard wasn't available.".to_owned(),
                    action: None,
                }
            }
            DeliveryOutcome::AlreadyCopied
            | DeliveryOutcome::NeedsClipboard
            | DeliveryOutcome::ClipboardUnavailable => {
                let detail = if outcome == DeliveryOutcome::AlreadyCopied
                    || (outcome == DeliveryOutcome::NeedsClipboard && self.copy_text(&text).is_ok())
                {
                    "Saved to clipboard.".to_owned()
                } else {
                    "Couldn't copy to the clipboard.".to_owned()
                };
                DictationNoticeKind::NotInserted { detail }
            }
        };
        let auto_close = match &kind {
            DictationNoticeKind::Delivered { .. } => Some(Duration::from_millis(1900)),
            DictationNoticeKind::NotInserted { .. } => Some(Duration::from_millis(3400)),
            DictationNoticeKind::Error { .. } => None,
        };
        self.dictation_show_notice(kind, auto_close, tx);
    }

    // --- Polling -------------------------------------------------------------

    pub(crate) fn poll_dictation(&mut self, tx: &mut Tx) -> (bool, bool) {
        let mut changed = false;
        let mut active = false;

        // Microphone list result.
        let devices = self
            .dictation
            .devices_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());
        if let Some(result) = devices {
            self.dictation.devices_rx = None;
            match result {
                Ok(devices) => {
                    self.dictation.devices = devices;
                    self.dictation.devices_error = None;
                }
                Err(error) => {
                    self.dictation.devices.clear();
                    self.dictation.devices_error = Some(error.to_string());
                }
            }
            changed = true;
        }

        // Model download progress and completion (multiple downloads allowed).
        let mut download_events = Vec::new();
        while let Ok(event) = self.dictation.download_rx.try_recv() {
            download_events.push(event);
        }
        for event in download_events {
            match event {
                ModelDownloadEvent::Progress { id, progress } => {
                    if let Some(state) = self.dictation.model_downloads.get_mut(&id) {
                        state.progress = progress;
                        changed = true;
                    }
                }
                ModelDownloadEvent::Finished { id, result } => {
                    self.dictation.model_downloads.remove(&id);
                    let name = find_model(&id).map_or("Model", |model| model.name);
                    match result {
                        Ok(()) => {
                            self.dictation.notice =
                                Some(format!("{name} downloaded and verified."));
                            if self.dictation.settings.model == NO_MODEL
                                && let Some(model) = find_model(&id)
                                && self.dictation_persist(
                                    SettingKey::DictationModel,
                                    SettingValue::Text(id),
                                )
                            {
                                self.dictation.settings.model = model.id.to_owned();
                            }
                        }
                        Err(ModelError::Cancelled) => {
                            self.dictation.notice =
                                Some(format!("{name} download paused; download again to resume."));
                        }
                        Err(error) => {
                            self.dictation.notice =
                                Some(format!("{name} download failed: {error}"));
                        }
                    }
                    changed = true;
                }
            }
        }

        // Worker events.
        let worker_event = self
            .dictation
            .worker_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());
        match worker_event {
            Some(DictationWorkerEvent::RecorderStarted { generation, result }) => {
                self.dictation.worker_rx = None;
                if generation == self.dictation.generation {
                    match result {
                        Ok(recorder) => {
                            if let DictationPhase::Preparing { mode } = self.dictation.phase {
                                let finish = self.dictation.finish_pending;
                                self.dictation.finish_pending = false;
                                self.dictation.recorder = Some(recorder);
                                self.dictation.phase = DictationPhase::Recording { mode };
                                self.dictation.phase_started = Instant::now();
                                self.dictation.last_focus_poll = Instant::now();
                                if finish {
                                    self.dictation_finish(tx);
                                }
                            } else {
                                recorder.cancel();
                            }
                        }
                        Err(error) => {
                            let title = match error {
                                CaptureError::PermissionDenied(_) => "Microphone access is needed",
                                CaptureError::NoDevices | CaptureError::DeviceNotFound(_) => {
                                    "No microphone found"
                                }
                                CaptureError::Busy => "Microphone is busy",
                                _ => "Microphone unavailable",
                            };
                            self.dictation_show_notice(
                                DictationNoticeKind::Error {
                                    title: title.to_owned(),
                                    message: error.to_string(),
                                    action: Some(DictationNoticeAction::OpenDictationSettings),
                                },
                                None,
                                tx,
                            );
                        }
                    }
                } else if let Ok(recorder) = result {
                    recorder.cancel();
                }
                changed = true;
            }
            Some(DictationWorkerEvent::Transcribed { generation, result }) => {
                self.dictation.worker_rx = None;
                self.dictation.worker_cancel = None;
                if generation == self.dictation.generation {
                    match result {
                        Ok(transcript) => self.dictation_handle_transcript(transcript, tx),
                        Err(TranscribeError::Cancelled) => {
                            self.dictation.phase = DictationPhase::Idle;
                            self.dictation_close_bar();
                        }
                        Err(error) => {
                            let (title, action) = match &error {
                                TranscribeError::ModelMissing => (
                                    "Speech model isn't installed",
                                    Some(DictationNoticeAction::OpenModelsSettings),
                                ),
                                TranscribeError::LoadFailed(_) => (
                                    "Speech model couldn't load",
                                    Some(DictationNoticeAction::OpenModelsSettings),
                                ),
                                TranscribeError::NoSpeech => ("No speech detected", None),
                                TranscribeError::Failed(_) => ("Transcription failed", None),
                                TranscribeError::Cancelled => ("Dictation cancelled", None),
                            };
                            self.dictation_show_notice(
                                DictationNoticeKind::Error {
                                    title: title.to_owned(),
                                    message: error.to_string(),
                                    action,
                                },
                                None,
                                tx,
                            );
                        }
                    }
                    changed = true;
                }
            }
            None => {}
        }

        // Live capture health, duration cap and focus tracking.
        if let DictationPhase::Preparing { .. } = self.dictation.phase {
            active = true;
        } else if let DictationPhase::Recording { .. } = self.dictation.phase {
            active = true;
            if let Some(recorder) = self.dictation.recorder.as_ref() {
                let stats = recorder.stats();
                if let CaptureState::Failed(message) = stats.state {
                    self.dictation_show_notice(
                        DictationNoticeKind::Error {
                            title: "Microphone disconnected".to_owned(),
                            message: format!("Recording stopped: {message}"),
                            action: Some(DictationNoticeAction::OpenDictationSettings),
                        },
                        None,
                        tx,
                    );
                    changed = true;
                } else if stats.limit_reached {
                    self.dictation_finish(tx);
                    changed = true;
                }
            }
        } else if let DictationPhase::Transcribing = self.dictation.phase {
            active = true;
        } else if let DictationPhase::Notice {
            since, auto_close, ..
        } = &self.dictation.phase
        {
            if let Some(limit) = auto_close
                && since.elapsed() >= *limit
            {
                self.dictation.phase = DictationPhase::Idle;
                self.dictation_close_bar();
                changed = true;
            } else {
                active = true;
            }
        }

        // Focus monitoring while listening or finishing. Ansa's own bar and
        // windows are ignored.
        if !matches!(self.dictation.phase, DictationPhase::Idle)
            && !matches!(self.dictation.phase, DictationPhase::Notice { .. })
            && self.dictation.last_focus_poll.elapsed() >= Duration::from_millis(100)
        {
            self.dictation.last_focus_poll = Instant::now();
            if let Some(current) = foreground_application() {
                if !own_application(&current) {
                    if let Some(original) = self.dictation.target_app.as_ref()
                        && !same_application(&current, original)
                    {
                        self.dictation.focus_changed = true;
                    }
                    self.dictation.last_foreign_app = Some(current);
                }
            } else if self.dictation.target_app.is_some()
                && matches!(self.dictation.phase, DictationPhase::Transcribing)
            {
                self.dictation.focus_changed = true;
            }
        }

        // Refresh device list while dictation-related settings are visible.
        if self.settings_open
            && matches!(
                self.settings.section,
                DICTATION_SECTION_INDEX | MODELS_SECTION_INDEX
            )
            && self.dictation.last_devices.elapsed() >= Duration::from_secs(4)
            && self.dictation.devices_rx.is_none()
        {
            self.dictation_spawn_devices();
        }

        (changed, active)
    }

    pub(crate) fn poll_dictation_hud(&mut self, tx: &mut Tx) -> bool {
        let interval = match self.dictation.phase {
            DictationPhase::Recording { .. } => Duration::from_millis(50),
            DictationPhase::Preparing { .. } | DictationPhase::Transcribing => {
                Duration::from_millis(240)
            }
            DictationPhase::Idle | DictationPhase::Notice { .. } => return false,
        };
        let remaining = interval.saturating_sub(self.dictation.last_bar_frame.elapsed());
        if remaining.is_zero() {
            self.dictation.last_bar_frame = Instant::now();
            tx.wake_after(interval);
            return true;
        }
        tx.wake_after(remaining);
        false
    }
}

fn validate_recording(samples: &[i16]) -> Result<(), String> {
    match classify_clip(samples) {
        ansa_dictation::wav::ClipQuality::Ok => Ok(()),
        ansa_dictation::wav::ClipQuality::TooShort => {
            Err("The recording was too short. Hold the shortcut a little longer.".to_owned())
        }
        ansa_dictation::wav::ClipQuality::Silent => {
            Err("No speech was detected. Check the microphone level and try again.".to_owned())
        }
    }
}

/// Build the always-on-top Saydraft-style dictation bar window.
pub(crate) fn dictation_bar_spec(
    display: Option<&rune::Display>,
) -> rune::SharedWindowSpec<Launcher> {
    let scale = display.map_or(1.0, |display| display.scale.max(0.5)) as f32;
    let width = BAR_WIDTH * scale;
    let position = display.map(|display| {
        let x =
            display.position.0 + ((display.size.0 as f32 - width).max(0.0) / 2.0).round() as i32;
        let y = display.position.1 + (20.0 * scale).round() as i32;
        (x, y)
    });
    let mut options = rune::WindowOptions::default()
        .visible(false)
        .borderless(true)
        .transparent(true)
        .always_on_top(true)
        .resizable(false)
        .min_size((0.0, 0.0))
        .macos(|mac| mac.nonactivating_panel(true))
        .windows(|windows| {
            windows
                .no_activate(true)
                .tool_window(true)
                .skip_taskbar(true)
        })
        .linux(|linux| linux.skip_taskbar(true));
    if let Some(position) = position {
        options = options.position(position);
    }
    rune::SharedWindowSpec::new(
        "dictation-bar",
        "ansa dictation",
        (BAR_WIDTH, BAR_HEIGHT),
        crate::views::dictation::bar_view,
    )
    .options(options)
    .open_inactive()
    .keep_running()
    .on_open_failed(|s: &mut Launcher, _error, _tx: &mut Tx| {
        s.dictation.hud_window = None;
    })
    .poll(|s: &mut Launcher, _now: f64, tx: &mut Tx| s.poll_dictation_hud(tx))
}

/// The recording cap is exposed to the bar view for the "1 min left" state.
pub(crate) const DICTATION_MAX_RECORDING_MS: u64 = MAX_RECORDING_MS;

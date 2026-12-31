# Offline dictation with TinyASR, Whisper and Parakeet

Ansa's dictation follows Vicinae's local transcription feature: a catalogue of
downloadable local models, resumable model downloads in a dedicated **Settings
→ Models** page, a selected model/language/delivery action in **Settings →
Dictation**, and setup prompts when a model is missing or not selected. Audio is
captured and transcribed entirely on this computer. TinyASR is the recommended
default; Whisper and Parakeet are available as alternatives. No model weights
ship in this repository or in installers.

The overlay is a single Saydraft-style bar coloured with Ansa theme tokens. It
replaces the previous multi-window HUD/preview UI.

## Setup

1. Open **Settings → Dictation** and turn on **Enable Dictation**.
2. Open **Settings → Models** and choose **Download** next to **TinyASR** (34 MB
   including voice detection). On a new profile it is selected as soon as it is
   installed. Choose **Use** on another installed model to switch.
3. In **Settings → Dictation**, **Transcription model** opens a list of installed
   models. Set **Spoken language** and choose **After dictation** (Copy to
   clipboard or Paste into active app). TinyASR starts with English and also
   supports Spanish, Italian and Portuguese. Existing model selections are
   preserved.
4. Pick a microphone (System default or a detected input) and enable one or
   both shortcuts: **Hold-to-talk** (hold while speaking, release to finish) and
   **Toggle** (press to start, press again to finish). A separate **Cancel
   recording** shortcut defaults to `Ctrl+Alt+Escape`. Both shortcut toggles are
   off until explicitly enabled. **Start recording** in the same pane starts a
   hands-free recording without a shortcut.

Dictation checks readiness before opening the microphone:

- **No model installed:** the bar shows **Speech model isn't installed —
  Download it in Settings → Models** with an **Open** button that jumps to
  Settings → Models.
- **Models installed but none selected:** the bar shows **Choose a transcription
  model — Pick one in Settings → Dictation** with an **Open** button that jumps
  to Settings → Dictation.
- **Dictation turned off:** the bar shows **Dictation is off** with an **Open**
  button for the Dictation pane.

## Local models

The catalogue adds TinyASR to Vicinae's local transcription models. Files are
stored under `<data_dir>/models/` using their upstream names.

| Name | Id | Engine | File | Size | Quant |
| --- | --- | --- | --- | ---: | --- |
| TinyASR (recommended) | `tinyasr-en-es-it-pt` | TinyASR | `en-es-it-pt.tzf.gz` + `silero_vad.onnx.gz` | 34 MB | INT4 |
| Whisper Large v3 Turbo (compact) | `whisper-large-v3-turbo-q5_0` | Whisper | `ggml-large-v3-turbo-q5_0.bin` | 574 MB | q5_0 |
| Whisper Large v3 Turbo | `whisper-large-v3-turbo` | Whisper | `ggml-large-v3-turbo.bin` | 1.62 GB | f16 |
| Whisper Large v3 | `whisper-large-v3-q5_0` | Whisper | `ggml-large-v3-q5_0.bin` | 1.08 GB | q5_0 |
| Whisper Small | `whisper-small-q5_1` | Whisper | `ggml-small-q5_1.bin` | 190 MB | q5_1 |
| Whisper Small (English) | `whisper-small.en-q5_1` | Whisper | `ggml-small.en-q5_1.bin` | 190 MB | q5_1 |
| Parakeet v3 | `parakeet-tdt-0.6b-v3-q8_0` | Parakeet | `ggml-parakeet-tdt-0.6b-v3-q8_0.bin` | 669 MB | q8_0 |
| Parakeet v3 (full precision) | `parakeet-tdt-0.6b-v3-f16` | Parakeet | `ggml-parakeet-tdt-0.6b-v3-f16.bin` | 1.26 GB | f16 |

Sources and pinned revisions:

- TinyASR model and Silero VAD: `TelegramMessenger/TinyASR` at
  `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`, under `models/`. Both files
  are required.
- Whisper models: `ggerganov/whisper.cpp` at
  `5359861c739e955e79d9a303bcbc70fb988958b1` (files under Hugging Face
  `https://huggingface.co/ggerganov/whisper.cpp/resolve/<revision>/<file>`).
- Parakeet models: `ggml-org/parakeet-GGUF` at
  `35156454d1a39de06863303dd209fd2bed6ee079` (files under Hugging Face
  `https://huggingface.co/ggml-org/parakeet-GGUF/resolve/<revision>/<file>`).
- Every entry in `crates/dictation/src/model.rs` pins its byte size and SHA-256
  digest. Model weights are not bundled by Ansa; their upstream licences apply
  (see the Hugging Face repositories).

### Download page

**Settings → Models** lists the models with a vendor icon, name, description,
language/size/quantization metadata, and an action slot that switches between:

- **Download** for absent models;
- **Cancel · N%** with a progress bar while downloading;
- **Use** for installed alternatives and **Delete** with inline Cancel/Remove
  confirmation.

Downloads are resumable: cancelled or interrupted transfers keep a `.part`
file and the next attempt sends a `Range` request. The completed file is only
renamed into place after its byte size and SHA-256 digest match the catalogue
entry. `HF_ENDPOINT` and `HF_TOKEN` environment variables override the download
endpoint and bearer token for managed deployments. An installed file is
considered present when every required file matches the catalogue size. TinyASR
also verifies both digests before loading them for inference.

## Local inference and build requirements

TinyASR is built as a native Rust dependency pinned to upstream revision
`c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (Apache-2.0). Its model and Silero
voice detector are decompressed in memory; TinyASR decodes the finished clip
in pieces in the selected language. Its language identifier is not downloaded.

For the alternative models, Ansa compiles whisper.cpp **v1.9.3** from source through `crates/dictation/build.rs`
and links its `whisper` and `parakeet` static libraries plus a small C shim. No
separate inference process is launched and no audio file is written.

Build prerequisites:

- **CMake 3.16 or newer** and a C++17 compiler for the target platform (Visual
  Studio Build Tools on Windows, Xcode command-line tools on macOS, g++/clang on
  Linux). On Windows the build script also looks in the standard Visual Studio
  2022 CMake location when `cmake` is not on `PATH`.
- The first build downloads the pinned whisper.cpp v1.9.3 source archive
  (10,061,853 bytes, SHA-256
  `41648f6c238fef1b8035224a7b4cfdecbbc18f7acd4d98978013c2e1993d53d6`) from
  GitHub and caches it under `target/whispercpp-prebuilt/v1.9.3/`. For
  air-gapped builds set `WHISPER_CPP_SOURCE_DIR` to an already extracted
  whisper.cpp v1.9.3 source tree.

At runtime inference is local CPU inference: audio is captured into memory at
16 kHz mono, converted to `f32` samples, and passed to the selected model on a
background worker. Whisper receives the chosen language (or `auto`) and returns
its detected language; Parakeet detects its European languages automatically.
There is no streaming partial transcript: the bar shows the listening state, then
the transcribing state while the clip is processed, then the delivery state.

## Dictation bar (Saydraft states)

The bar is a borderless, always-on-top, non-activating pill/card at the top
centre of the display. It uses Ansa's solid light/dark theme palette (`surface`,
`text`, `muted_text`, `border_strong`, `tile`, `surface_raised`, `accent` and
`danger`) rather than fixed poster colours; the theme's danger token serves as
the signal colour while the microphone is open. Implemented states from the
Saydraft reference:

| Reference | State | What Ansa shows |
| --- | --- | --- |
| 03 Preparing | opening microphone/model path | dark mic circle, dotted progress, **Getting ready** |
| 04 Listening | hold-to-talk recording | danger-coloured mic circle, live waveform, timer, subtle Cancel |
| 05 Hands-free | toggle or manual recording | danger-coloured lock circle, waveform, timer, stop square, Cancel |
| 06 Long recording | last minute of the 10-minute cap | danger-token timer and **1 min left** |
| 07 Transcribing | local inference running | mic circle, dotted progress, **Writing it down**, Cancel |
| 10 Delivered | clipboard/paste finished | **Copied**, **Inserted**, or **Paste sent** when the target cannot confirm insertion |
| 11 Microphone error | capture failed | warning card, specific microphone error, **Fix** opens Dictation settings, dismiss × |
| 12 Model error | missing/not selected model or disabled dictation | warning card, setup message, **Open** opens Models or Dictation settings, dismiss × |
| 13 Not inserted | paste was unavailable or focus changed | info card **Couldn't type into that app — Saved to clipboard.** with dismiss × |

Not implemented from the reference: 01 Idle (no persistent resting bar), 02
Hover shortcut hint, 08 Tidying (AI rewrite/style pass), 09 Command (voice
commands). Cancel recording (shortcut or the bar's × button where shown)
discards the clip and hides the bar immediately. Delivered/Not inserted cards
auto-dismiss after a short moment; errors stay until dismissed or acted on.

### Delivery

**After dictation** chooses the action:

- **Copy to clipboard** copies the final transcript and shows **Copied N WORDS**.
- **Paste into active app** pastes into the target captured when dictation
  started, using the existing checked insertion transaction. If focus or the
  target application changed, no target was captured, or insertion is denied or
  unavailable, Ansa copies the transcript instead and shows the Not inserted
  card.

The transcript is recorded in sealed history (when enabled) before delivery.
There is no editable preview window and no automatic AI rewrite.

## Privacy

- **Local-only:** recognition runs in-process on local model files. After the
  model is downloaded there is no network request during dictation, no cloud
  fallback, and no remote inference.
- **No audio files:** capture is in memory; the final clip is zeroized after the
  PCM samples are converted for inference. No temporary WAV is written and no
  audio is logged or retained.
- **Network only for models:** the Models page downloads the explicitly chosen
  file from Hugging Face (or `HF_ENDPOINT`) over HTTPS and verifies its pinned
  SHA-256 before installing it. No transcript or audio is sent with that
  request.
- **No transcript logs:** transcripts only leave Ansa through the selected
  Copy/Paste action or the opt-in sealed history vault.

## History and follow-ups

- **History is opt-in and off by default.** When enabled, transcript text,
  timestamp and duration are sealed in `<data_dir>/dictation/history.sealed.json`
  using the existing Ansa vault (`dictation-history` context). Audio is never
  retained. Retention choices are 1, 7, 30, 90 or 365 days (default 7), bounded
  to 500 entries. Individual entries can be deleted, and **Clear history** asks
  for confirmation. Turning history off deletes saved transcripts immediately.
- **Follow-ups:** custom Whisper initial-prompt vocabulary, dictation styles/AI
  rewrite (Tidying), voice command mode, sound effects, pause-media control,
  and hovering/idle bar states are not implemented yet.

## Cross-platform notes

| Area | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Microphone capture | WASAPI shared mode (`IAudioClient` + `IAudioCaptureClient`), 16-bit/24-bit/32-bit int, float32 mix formats, resampled to 16 kHz mono | AVAudioEngine input tap with CoreAudio current-device selection, AVAudioEngine float buffers resampled to 16 kHz mono | Runtime `dlopen("libasound.so.2")` + ALSA `snd_pcm_set_params` (plug resampling) to 16 kHz mono PCM16; no ALSA build headers needed |
| Hold-to-talk release | `GetAsyncKeyState` watcher thread tied to the registered chord; dropped with the registration | Carbon `EVENT_HOTKEY_RELEASED` delivered through `HotkeyRegistration` release callbacks | X11 `KeyRelease` (plus stuck-key check) delivered through the same callbacks |
| Hotkey caveat | n/a | n/a | Global shortcuts are unsupported by the existing X11 grab architecture on Wayland; the Dictation settings pane can still start/stop manually if an X11 display is unavailable |
| Inference build | MSVC Build Tools + CMake; builds `whisper.lib`, `parakeet.lib`, `ggml*.lib` | Xcode CLT + CMake; links `c++` | g++/clang + CMake; links `stdc++`, `m`, `pthread`, `dl` |

Native runtime verification was performed on Windows only. The macOS and Linux
platform backends are covered by the existing CI matrix (native builds run with
CMake); cross-compiling `ansa-dictation` from Windows now requires a cross C++
toolchain because whisper.cpp is compiled from source. The full `ansa-ui-rune`
cross-target check additionally needs a cross C compiler for `ring`.

## Verification checklist

Host-tested on Windows 11 x64:

- `cargo test -p ansa-dictation --lib` – catalogue ids/files/sizes/hashes,
  install-size check and removal, download progress units, size labels, missing
  model load failure without panicking, empty-audio no-speech, sealed history,
  WAV/resampling helpers, missing microphone error.
- `cargo test -p ansa-dictation --lib engine::tests::local_model_transcribes_test_wav
  -- --ignored` with `ANSA_DICTATION_MODEL_PATH` pointing to `en-es-it-pt.tzf.gz`
  alongside `silero_vad.onnx.gz`, and `ANSA_DICTATION_TEST_WAV` pointing at a
  16 kHz WAV – transcribed `"Hello, this is an offline dictation test."` with
  TinyASR in English. Set `ANSA_DICTATION_MODEL_ID` to exercise another model.
- `cargo test -p ansa-ui-rune --lib` – dictation/Models panes build with safe
  defaults, language catalogue and UI tests.
- `cargo test -p ansa-ui-rune --lib dictation_model::tests::online_download --
  --ignored` – real Hugging Face download of TinyASR (34 MB), cancel after
  the first bytes preserving `.part`, resume via Range, SHA-256 verification
  of both files and removal.
- `cargo test -p ansa-dictation --lib -- --ignored` – real microphone list and
  in-memory capture (Windows WASAPI on the validation host).
- Real Windows desktop checks: starting with no model showed the setup notice.
  **Open** led to Models, where the default TinyASR download completed and
  showed as selected. The Dictation pane offered the installed-model picker and
  all four TinyASR language choices. Themed dark and light bars were captured
  at 125% scaling, including reopening the recording bar after cancellation
  and reaching transcription from **Stop recording** in Settings.
- Interaction smoke test (`--interaction-smoke-test`) still lists the
  `Start Dictation` command without starting recording or enabling dictation,
  and the command cannot be triggered by a public `ansa:` link.

Still expected on each OS release host:

- Native Linux/macOS builds (including CMake/compiler prerequisites) and
  microphone capture; download progress/cancel through the Models UI; deletion
  confirmation; microphone-permission and disconnected-device cards; focus
  change before Paste; Not inserted card on unavailable insertion; no-network
  run after model installation.

## Quick local checks

```powershell
cargo fmt --all -- --check
cargo test -p ansa-dictation --locked
cargo test -p ansa-ui-rune --lib --locked
cargo clippy -p ansa-ui-rune --all-targets --locked -- -D warnings
cargo build -p ansa-desktop --locked
```

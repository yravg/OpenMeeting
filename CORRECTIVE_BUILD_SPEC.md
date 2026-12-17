# Meetily Pro corrective build specification

## Non-negotiable constraints

- Continue in `/Users/ricodmarlon/Documents/Craft Anything/meetily-pro`.
- **Do not overwrite** `/Users/ricodmarlon/Applications/Meetily Pro.app`. It is the installed Meetily Pro v1.11.2 reference. Build and test to a separate output path.
- Reuse the upstream open-source implementation at `https://github.com/Zackriya-Solutions/meetily` and the reference app. Do not reinvent working foundations.
- A control must not claim to work unless it works. Prefer an explicit unsupported/demo state over simulated success.
- Keep one source of truth for application state.

## Why this build is required

The current generated app is a static mock:

- `app/src/main.rs` has no wry JavaScript-to-Rust IPC.
- `app/web/index.html` uses in-memory sample data and `setInterval` simulations.
- Recording, import, summary, export, gateway and detection behavior are canned or display-only.
- Settings are not persisted; several controls have no handlers.
- `app/src/ui.rs` and much of `app/src/engine.rs` are dead code.
- `cargo test --all-targets` runs 0 tests.
- Craft's current “mechanics” check explicitly says behavior was not measured.

Do not report the present build as a functional recreation.

## P0: truthful, persistent application

1. Add a working wry IPC bridge and connect the live web UI to Rust. Reuse `AppData` and related model shapes where practical. Remove the obsolete egui path or remove it from the active build so it cannot mislead the audit.
2. Persist meetings, transcript edits, speaker assignments, summaries, templates, speaker profiles, settings, Simple/Full mode, gateway keys and audit history automatically under the macOS Application Support directory. Load them on restart and use atomic writes.
3. Every form control must update and persist state. Fix the current `innerHTML` re-render/caret-loss problem for global search and transcript filtering.
4. Implement real clipboard copy and real MD/JSON/TXT file export. Use a native file picker for import; inspect the chosen file, persist its metadata, and make import/retranscription jobs show real progress, cancel correctly and update the meeting. Do not fabricate filenames, duration or transcripts.
5. Summary generation must follow the selected template's real sections and instructions, not one fixed skeleton. If no AI provider is configured, label the result clearly as a deterministic/local template summary. API keys must be stored safely and redacted from UI, toasts and logs.
6. Replace hardcoded VU meters with real values when capture is available. If capture/backend support is unavailable, show an explicit unsupported/demo state and never claim that audio was saved.

## P1: persistent Simple / Full mode

Add a labelled segmented control in **Settings > General**: `Simple` and `Full`. Persist it. Default to `Simple`.

### Simple mode

Simple mode must reproduce the installed Meetily Pro v1.11.2 UI. Use the installed app as the visual and behavioral reference.

Simple sidebar:

- Search meeting content
- Home
- Meeting Notes
- Red **Start Recording**
- Light-blue **Import Audio**
- Gray **Settings**
- About and version
- No Speaker Profiles, Templates, or Integrations & API navigation

Simple settings must expose the installed five tabs:

1. **General**
   - Notifications switch
   - Recordings Location & Data Management: path, usage/free space, Open Folder, Change Location, Copy to, Delete All Recordings
   - Data Retention: Automatically delete after (Never / 7 / 30 / 90 days)
2. **Recordings**
   - Floating Recording Pill
   - Start Recording Automatically, default 15 seconds, range 3..300 seconds
   - Stop Recording Automatically, default 60 seconds, range 10..300 seconds
   - Save Audio Recordings
   - Recording Start Notification
   - Default Audio Devices: Microphone and System Audio selectors
3. **Transcription**
   - Provider selector and current model
   - Lightning / Compact / Precise model cards with readiness and download actions where supported
4. **Summary**
   - Auto Summary switch
   - Summary Language quick-switch list
   - Provider families: Built-in AI, Hosted AI, Custom, Ollama, Claude, OpenAI, Groq, OpenRouter
   - Summary Templates with Import, New, View, Make a copy and Export
5. **PRO**
   - Speaker Diarization and Meeting Detection toggles
   - Integrations entry
   - Masked license key with Unlock / Reveal / Copy
   - License status, generated/activated/expiry dates, unlocked PRO features and free-tier access

Simple meeting view must match the reference structure:

- AI Summary and Transcript top tabs
- Editable meeting title and date/time
- Transcript lines with timestamps and speakers
- Summary toolbar: Copy Summary, Model Settings, Summary Template, Re-generate Summary, summary-language selector
- Reference search, export and tool icons

### Full mode

Retain the richer reconstruction:

- Speaker Profiles
- Templates
- Integrations & API
- Detailed advanced settings

Do not remove Full-mode capabilities while adding Simple mode. The older six-tab advanced settings may remain inside Full mode where useful, but the installed five-tab structure must be present in Simple mode.

## P1: complete missing product behavior

Wire, rather than merely display:

- API-key fields, custom endpoints, language and model readiness/download
- Custom words CRUD and threshold; initial prompt
- VAD/audio processing controls
- Auto-detect config, ignored apps, clamped start/end delays
- Pill anchor and global shortcut
- Notification toggles, reminders and DND
- Speaker profile CRUD
- Template CRUD/import/export
- Gateway enable, scoped key mint/revoke, pairing and audit log
- Onboarding, permission, error and empty states
- About

Keep exact installed defaults from `app/mechanics.json` and `MECHANICS.md`. Reconcile the ignored-app count inconsistency (sheet says 9, list contains 8) from evidence and record the source.

## P2: mandatory verification

Add real automated tests, not only screenshots.

Rust unit tests must cover at least:

- persistence round-trip
- custom-word fuzzy matching
- template-driven summary structure
- auto-record delay clamping
- speaker-label preservation on retranscription
- API-key redaction
- Simple/Full mode visibility

Add a DOM/browser test covering:

- Simple/Full persistence
- all five Settings tabs and their controls
- changing a setting, reloading/restarting and seeing it retained
- meeting create/edit/delete
- transcript speaker edit
- template selection changing summary structure
- real export file creation
- import selection/progress/cancel
- no Pro navigation in Simple mode

Run and report:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
# DOM/browser test command
```

Also produce a release build/package step, launch the rebuilt app, inspect every mode and every Settings tab, compare against the installed reference and capture final screenshots. A screenshot that merely renders is not sufficient.

Update `mechanics.json` and `MECHANICS.md` only with evidenced values, and make tests assert values that are actually used.

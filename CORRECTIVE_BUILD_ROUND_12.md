# Meetily Pro corrective build round 12: reference-exact Simple Settings and the Aside-style provider page

Two fidelity requirements:

1. **Simple mode must be the original app, screen for screen.** The five Settings tabs must match the
   installed Meetily Pro v1.11.2 exactly: same headings, same helper copy, same order, same badges, same
   control types, same button labels, same layout. Do not add our own cards to a Simple-mode screen.
2. **The Cloud AI provider experience must follow the Aside agent's Models page verbatim** in behaviour and
   layout: Defaults with a model picker, a Providers list with per-provider account and usage, a per-row
   overflow menu, and a `+ Connect` flow.

## 1. Simple-mode Settings must match the reference exactly

The installed reference is at `/Users/ricodmarlon/Applications/Meetily Pro.app`. Match these five screens.

### General
- Card **Notifications**: copy `Enable or disable notifications of start and end of meeting`, toggle on the right.
- Card **Recordings Location & Data Management** with the small orange badge: copy `Move, copy, or delete
  your saved recordings.`, the storage path, the `used · free` line, then buttons **Open Folder**,
  **Change Location…**, **Copy to…** and the red **Delete All Recordings**.
- Card **Data Retention**: copy `Automatically delete old recordings to save space and reduce data footprint.
  Off by default; deletion is irreversible.`, the row `Automatically delete after` with the `Never` select on
  the right.
- Nothing else. The `Interface Mode / Workspace Mode` card must NOT appear in Simple mode; the mode switch
  lives in the sidebar header and on Home. Keep that card in Full mode under Advanced.

### Recordings
- Heading **Recording Settings** with copy `Configure how your audio recordings are saved during meetings.`
- Rows with the toggle on the right:
  - **Floating Recording Pill** — `Show a small draggable control on screen while recording, so you can pause
    or stop without switching back to Meetily. Hidden from screen sharing on most systems.`
  - **Start Recording Automatically** with a `PRO` badge — `Begin recording when a meeting is detected,
    without asking first. Needs Automatic Meeting Detection, turned on automatically when you enable this.` —
    then the label `Wait before starting: 15s` above a slider whose ends read `3s` and `5 min`.
  - **Stop Recording Automatically** with a `PRO` badge — `End the recording when the meeting app releases your
    microphone. Needs Automatic Meeting Detection, turned on automatically when you enable this.` — then
    `Wait before stopping: 60s` above a slider whose ends read `10s` and `5 min`.
  - **Save Audio Recordings** — `Automatically save audio files when recording stops.`
  - **Recording Start Notification** — `Show reminder to inform participants when recording starts.`
- Heading **Default Audio Devices** with copy `Set your preferred microphone and system audio devices for
  recording. These will be automatically selected when starting new recordings.`
- Card **Audio Devices** with a refresh button, a **Microphone** dropdown and a **System Audio** dropdown, both
  listing the real devices.

### Transcription
- Label **Transcription Provider** with a provider dropdown.
- Model cards, one per row, each with a leading icon circle, the model name, a `Recommended` pill on
  **Lightning**, the description, and the real state on the right (`Active` with a green `Ready` dot, or a
  **Download** button):
  - **Lightning** — `Real-time · Best for speed, great accuracy` — Recommended
  - **Compact** — `Real-time · Smaller size`
  - **Precise** — `20x real-time · Higher accuracy`
- Footer line `Using Lightning for transcription` naming the active tier.
- Map the tiers onto the real local models so the state is honest: Lightning = `ggml-tiny.en.bin`,
  Compact = `ggml-base.en.bin`, Precise = `ggml-large-v3-turbo.bin`. `Ready` only when that file exists on
  disk; otherwise the card shows **Download** and the existing download action fetches the real file with
  real progress. The footer must name the tier that is actually in use.

### Summary
- **Auto Summary** with copy `Auto Generating summary after meeting completion(Stopping)` and a toggle.
- Card **Summary Language** with copy `Recently used languages appear as quick-switch options in the summary
  generator. The transcription language always appears first regardless of this list.`, the line
  `Quick-switch options in the summary generator (max 5)` and an `+ Add language` control.
- **AI Provider** heading with copy `Choose your AI provider for summary generation`, then the provider grid
  (three columns). Each card carries an icon, the name, the subtitle, and the actions
  `About this provider` and `Configure provider`. The cards are exactly:
  - **Built-in AI** — `Offline, no API key needed`
  - **Hosted AI** — `Managed cloud AI by Meetily`
  - **Custom** — `OpenAI-compatible endpoint`
  - **Ollama** — `Local LLMs · Private & offline`
  - **Claude** — `Anthropic AI models`
  - **OpenAI** — `GPT models`
  - **Groq** — `Fast inference`
  - **OpenRouter** — `Access to all models`
  The selected card is outlined and shows a filled radio on the right.
- **Summary Templates** heading with copy `Choose how your meeting summaries are structured`, **Import** and
  **New** on the right, then the template cards in a grid. Each card has a drag handle, the template name, its
  description, and a `…` menu with `View template`, `Make a copy` and `Export template`. The selected card is
  outlined with a filled check. The six reference templates are Daily Standup, Project Sync / Status Update,
  Psychiatric Session Note (SOAP + AI Hybrid), Retrospective (Agile), Client / Sales Meeting and
  Standard Meeting Notes, plus Standard Meeting Notes (Lean).

### PRO
- **PRO Features** heading with copy `Unlock advanced features with a PRO license`.
- **Speaker Diarization** with `PRO` and `Beta` badges and copy `Know who said what. Meetily detects each
  voice in your recording automatically. You listen, add names, and your transcript comes out labelled by
  speaker.`
- **Meeting Detection** with a `PRO` badge and copy `Automatically detect when meeting apps use your
  microphone`.
- **Integrations** card with the orange badge, copy `Connect Jira, Notion, Claude Desktop and more. Each one
  gets only the permissions you approve, and you can take them back at any time.` and a **Turn on** button.
- **License Key** heading with `Current License Key`, the masked key field and the lock, reveal and copy
  icons, plus **Unlock to edit**.
- The green **PRO License Active** panel with `Your PRO features are currently active`, `Time Remaining`,
  `Generated On`, `Activated On` and `Expires On`.
- **Unlocked PRO Features:** and **Free Tier Access:** lists with the reference entries.

## 2. Cloud AI providers follow the Aside agent's Models page

Recreate the Aside Models page behaviour, not a paraphrase:

- Page header **Models** with a back arrow.
- **Defaults** card: rows with a label, an info icon, and a model picker on the right:
  - `Default model` — the model used for summaries
  - `Light model` — the fast/cheap model
  - `Transcription model` — the model used for transcription
- **Providers** list. Each row has: the provider logo, the provider name, the account label below it (the
  account email or a friendly account name), a usage meter on the right showing real usage when the provider
  reports it (`0%` with an empty meter otherwise, never invented usage), and a `…` overflow menu on the far
  right with `Configure`, `Set as default`, `Set as light model` and `Remove provider`.
- A **+ Connect** row at the bottom that opens an add-provider flow: pick a provider, paste the API key, and
  the provider is added with its account label and becomes selectable as a default.
- Providers to support: the local built-in LLM, Ollama, OpenAI, Anthropic, Groq, OpenRouter and any custom
  OpenAI-compatible endpoint. Keys go into the existing `0600` secrets file, are never shown again after
  saving, and are never logged.
- Choosing a provider in **AI Provider** in Settings > Summary must select the same provider here, and the
  Defaults pickers must reflect what the app actually uses.

## 3. Verification rules

- Do not use Chrome for any verification. The browser-based check must run through the Aside browser, and
  the in-repo DOM harness must stay the primary automated UI check.
- Add DOM assertions for the reference-exact copy: the General, Recordings, Transcription, Summary and PRO
  screen labels, the `PRO` and `Beta` badges, the slider end labels `3s`/`5 min` and `10s`/`5 min`, the three
  model cards with `Recommended`, the provider card names and subtitles, the template card names, and the
  license panel labels.
- Add DOM assertions for the provider page: Defaults rows, provider rows with account and usage, the `…`
  menu, the `+ Connect` flow and the sync with Settings > Summary.
- Run and report:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/dom.test.mjs
cargo build --release
bash scripts/package_macos_app.sh
bash scripts/smoke_test_bundle.sh
```

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app`.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

# Meetily Pro corrective build round 6: real local LLM summaries and real cloud providers

Round 5 wires local Whisper transcription. This round makes **summaries genuinely model-generated** with a
verified local LLM, and makes the hosted providers real HTTP calls instead of labels.

## Verified facts about this machine

- A working local LLM runtime is installed and verified:
  - CLI: `~/Library/Application Support/MeetilyProRebuild/llama/llama-cli`
    (with `libllama` and `libggml` dylibs in the same folder; use the CPU build, the Metal build aborts here)
  - Model: `~/Library/Application Support/MeetilyProRebuild/models/Qwen2.5-0.5B-Instruct-Q4_K_M.gguf` (379 MB)
  - Verified invocation and output:

    ```
    llama-cli -m MODEL -p "PROMPT" -n 512 --temp 0.3 --no-display-prompt --single-turn
    ```

    It prints the generated text after the prompt echo. Verified result: `Hello! It's a pleasure to meet you.`
    at roughly 250 tokens per second on CPU.
  - `llama-cli` has no `-no-cnv` flag in this build; `--single-turn` is the correct way to run one completion.
- Real transcript fixtures for testing live in
  `~/Library/Application Support/MeetilyProRebuild/fixtures/`:
  `sp_LDC93S1.wav` (2.92 s clean speech, real sentence), `podcast_16k.wav` (16.17 s spoken phrases),
  `long_music.mp3` (348.06 s real audio).

## What to build

### 1. Built-in local LLM summary provider (default for `Built-in AI`)

- Settings > Summary: provider `Built-in AI (Local LLM)` with a model selector that lists the GGUF files found
  in the configured model directory, real readiness checks on each file (real size and GGUF magic header
  `GGUF`), a configurable llama binary path and model directory, and a **Download Model** action with real
  progress and a real post-download verification.
- Generating a summary must:
  1. build a prompt from the **selected template**: its sections, each section instruction and its table
     format, plus the **real transcript text** of the meeting, plus the user's custom prompt when present;
  2. run `llama-cli` with that prompt and the selected model;
  3. parse the model output back into the template structure (headings, lists and tables) and store it as the
     meeting summary;
  4. record in the summary that it was produced by the local model, with the model name and the generation
     time.
- A summary produced by the model must be labelled `Local LLM` with the model name. A summary produced without
  a model must be labelled `Deterministic Local Summary`. Never mix the two labels.
- If the llama binary or model is missing, report exactly which one is missing and how to fix it, and offer the
  deterministic template summary as an explicit fallback.
- Keep the 35 s cancel-drain timeout from `mechanics.json` and support cancelling a running generation.

### 2. Real hosted providers

- Implement real HTTP calls for the hosted summary providers the settings already list:
  Ollama (`POST http://localhost:11434/api/generate`), OpenAI, Anthropic, Groq, OpenRouter and any
  OpenAI-compatible endpoint (`POST {endpoint}/chat/completions` with the stored API key).
- Use a lightweight blocking HTTP client (for example `ureq`) with a real timeout.
- API keys stay in the `0600` secrets file, are never logged, and never appear in the snapshot, toasts or
  exports.
- When a provider is selected but not configured, say so plainly and offer the local provider instead of
  silently falling back.
- Ollama model discovery must call the real `/api/tags` endpoint when Ollama is running, and show that Ollama
  is not running when it is not.

### 3. Transcript to summary flow

- The summary must be built from the **real** transcript produced by transcription, including real speaker
  names when they are known and `Unattributed` when they are not.
- Action-item tables must carry the real reference timestamp of the segment they came from.

## Verification

- Rust tests:
  - the template prompt builder includes every section title, instruction and the transcript text
  - the model output parser turns a model reply into the template structure, including a table section
  - the provider reports `missing llama binary` and `missing model` distinctly and `ready` when both exist
  - an end-to-end test runs the real `llama-cli` with the real Qwen model on a short prompt and asserts a
    non-empty completion, then asserts a summary built from a real transcript is labelled `Local LLM` and
    differs from the deterministic template summary
- DOM test: the summary provider states, the model selector and the summary label render and are wired.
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

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app` and capture a screenshot of a meeting
  whose summary was produced by the local model, with the transcript visible.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

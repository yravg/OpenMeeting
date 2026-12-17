# Meetily Pro corrective build round 13: every provider appears on the Models page

The Aside-style Models page is in place and verified in the Aside browser: Models header with a back arrow,
a Defaults card with `Default model`, `Light model` and `Transcription model` pickers, a Providers list with
the logo, the provider name, the account label, a real usage meter and a `…` menu holding `Configure`,
`Set as default`, `Set as light model` and `Remove provider`, and a `+ Connect` row.

One fidelity gap remains: the Aside Models page lists **every available provider**, not only the connected
ones. This build lists only `Built-in AI` and `Ollama`, because the others are not connected yet.

## Required change

- The Providers list must always contain a row for **every provider the app supports**, in this order:
  `Built-in AI`, `Ollama`, `Claude`, `OpenAI`, `Groq`, `OpenRouter`, `Custom`.
- Each row keeps the exact anatomy of the Aside page:
  - the provider logo
  - the provider name
  - the account label underneath: the local runtime description for `Built-in AI` (`Local GGUF Runtime
    (Offline)`), the real endpoint for `Ollama` (`http://localhost:11434`) and for `Custom` (its configured
    endpoint), and for a provider without an account a truthful `Not connected`
  - a usage meter on the right showing the real usage when the provider reports it and `0%` otherwise,
    never an invented figure
  - the `…` overflow menu on the far right
- Menu behaviour by state:
  - a connected provider: `Configure`, `Set as default`, `Set as light model`, `Remove provider`
  - a provider without an account: `Configure` (which opens the connect flow for that provider),
    `Set as default` and `Set as light model` disabled, and no `Remove provider`
- `+ Connect` must open the add-provider flow for any provider that has no account yet, so a user can
  connect Claude, OpenAI, Groq, OpenRouter or a custom endpoint and see the row fill in with its account
  label. The key is stored in the existing `0600` secrets file, never shown again after saving, and never
  logged. `Remove provider` clears it.
- The Default and Light model pickers must list the real local models and the real models discovered from a
  running Ollama service, as they already do, and choosing a provider on this page must stay in sync with the
  `AI Provider` selection in Settings > Summary.

## Verification

- DOM test: the Providers list contains a row for all seven providers; an unconnected provider shows
  `Not connected`, has no `Remove provider` and has its `Set as default` disabled; a connected provider shows
  the full four-item menu; `+ Connect` opens the flow.
- Rust test: connecting a provider stores its key in the secrets file, never in `state.json`, and removing it
  clears the key; the secrets file keeps mode `0600`.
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

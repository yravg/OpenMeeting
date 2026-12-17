# Meetily Pro corrective build round 11: make the mode switcher permanently visible

The Simple/Full switch works and persists, but it is only reachable through Settings > General >
Interface Mode > Workspace Mode, so a user landing on the app in another Settings tab, or on Home, does not
see it and reasonably believes the feature is missing. The earlier Craft Anything demo had a visible
mode switcher, and that discoverability must come back.

## 1. A permanent switcher in the sidebar header

- Add a compact segmented control in the sidebar header, next to the theme toggle, labelled `Simple` and
  `Full`. It must be visible in every view and in both modes, without opening Settings.
- It switches the mode immediately, persists the choice, and the current mode is visually obvious
  (the active segment is highlighted).
- Give it a tooltip that explains the two modes in one line: `Simple: the Meetily Pro v1.11.2 layout.
  Full: adds Speaker Profiles, Templates, Integrations & API and Advanced settings.`
- Keep the Settings > General > Workspace Mode card working, and both controls must always agree. Changing
  either one updates the other.

## 2. A switcher on the Home view

- The Home view already explains what the app can do; add the same compact `Simple | Full` control there so
  the mode can be changed without going to Settings at all.
- When the mode changes, show a short toast naming what changed, for example
  `Full mode: Speaker Profiles, Templates, Integrations & API and Advanced settings are available` and
  `Simple mode: Meetily Pro v1.11.2 layout`.

## 3. Keep every existing behaviour

- The mode must still persist across restarts, default to Simple on a fresh install, and Full mode must still
  expose Speaker Profiles, Templates, Integrations & API and the Advanced settings tab while Simple mode
  hides only those.
- Nothing else may change.

## 4. Verification

- DOM test: the sidebar switcher exists in both modes, clicking `Full` adds the Pro navigation entries and the
  Advanced tab, clicking `Simple` removes them, the sidebar control and the Settings control stay in sync,
  and the choice survives a reload.
- Rust test: the mode change is persisted and both UI controls read the same value.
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

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app` and capture screenshots of the
  sidebar switcher in Simple mode and in Full mode.

# Meetily Pro corrective build round 3

Rounds 1 and 2 are verified working: real IPC, atomic persistence, Simple/Full mode, five-tab Simple Settings, true switches, Ready/Record status pill, packaged `.app`, passing Rust and DOM/IPC tests, and a live restart test showing mode and settings survive relaunch.

Close these four remaining gaps against the installed reference.

## A. Home and Meeting Notes are separate surfaces

In the installed reference the sidebar has a `Home` entry (no count badge) and a separate `Meeting Notes` section listing meetings. Clicking `Home` opens the live/home workspace with the recording controls; clicking a meeting opens the meeting detail. In this build `Home` is currently the meeting list and shows a count badge.

- Make `Home` a distinct view in both Simple and Full modes: live/home workspace with the Start Recording control, the truthful capability notice, live notes/transcript area, and the Ready/Record status control.
- Keep `Meeting Notes` as the meeting list; opening a meeting still shows the meeting detail.
- Remove the count badge next to `Home` and remove the transcript count from the `Transcript` tab label so the labels match the reference (`AI Summary`, `Transcript`).
- In Simple mode, keep the reference sidebar order: Home, Meeting Notes, then the footer Start Recording, Import Audio, Settings, About and version.

## B. License reveal and copy must be correct

Today `Reveal` shows the masked string plus "(stored safely)" and `Copy` copies the masked value, and the unlock button writes a hardcoded key. That is misleading.

- Add a dedicated IPC action that returns the real stored license key only for an explicit user action (reveal or copy), and never return it in the regular snapshot.
- `Copy` must copy the real stored key, and `Reveal` must show the real key with a hide toggle.
- The unlock control must not fabricate a vendor license. Label it honestly, for example a local build license for this recreation, and make it clear no third-party license is being emulated.
- Never print the raw key into toasts, logs, the snapshot, or exported files. Keep the secrets file at 0600.

## C. Data directory identity and migration

The app stores state in `~/Library/Application Support/pro.meetnote.rebuild` while the product is named Meetily Pro and the bundle id is `pro.meetily.rebuild`.

- Move the data directory to `pro.meetily.rebuild` and migrate an existing `pro.meetnote.rebuild` folder on first launch without losing data.
- Add a Rust test that covers the migration and the 0600 secrets permissions.

## D. Empty state

- When there are no meetings, show a proper empty state with a clear call to action, in both Simple and Full modes, instead of an empty list.
- The Home view and the Meeting Notes list must both handle the zero-meeting case.

## Verification for round 3

- Extend the DOM/IPC test to assert: Home and Meeting Notes are separate destinations, no Home count badge, `Transcript` label has no count, the license reveal/copy path returns the real key only on explicit action and never leaks into the snapshot, the data directory migration, and the empty state.
- Re-run and report:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/dom.test.mjs
cargo build --release
bash scripts/package_macos_app.sh
bash scripts/smoke_test_bundle.sh
```

- Repackage the `.app`, reinstall it to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app`, and capture fresh Simple Home, Simple Meeting Notes, Simple Settings and Full Home screenshots from the packaged app.

Keep all current truthful capability notices. Do not claim audio capture, diarization, model inference or cloud AI are live.

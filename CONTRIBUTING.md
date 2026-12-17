# Contributing to OpenMeeting

Thanks for helping. OpenMeeting is rebuilt from the MIT-licensed
[Meetily](https://github.com/Zackriya-Solutions/meetily) project, and it stays MIT licensed.

## Before you start

- Search the existing issues and pull requests so you do not duplicate work.
- For anything larger than a bug fix, open an issue first and describe the change you want to make.
- Keep audio and transcripts local. Features that send user content to a remote service must be opt-in and
  must say so in the interface.

## Development

```bash
cd app
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/dom.test.mjs
cargo build --release
```

Interface work is verified through the harnesses in `qa/`:

```bash
bash qa/verify_rebuild.sh          # real-audio import and feature checks
python3 qa/verify_full_pipeline.py # audio -> transcript -> model summary -> exports
node qa/aside_browser_harness.mjs   # serves the UI on loopback for browser-driven checks
```

## Pull requests

- One topic per pull request.
- Add or update the tests that cover your change.
- Update `app/FEATURE_PARITY.md` when you add, move or remove a user-facing feature.
- Describe what a user will see change, and note anything that is not yet real.

## Reporting a bug

Include your macOS version and CPU architecture, the OpenMeeting version, what you expected, what happened, and
the relevant part of the log in `~/Library/Application Support/ai.openmeeting.app/`.

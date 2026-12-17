# Meetily Pro corrective build round 10: robust interpreter invocation and concise errors

One defect remains from independent verification of the real diarization path.

## 1. The configured Python must be invoked with a clean environment

Verified failure: with `PYTHONHOME` inherited from an unrelated virtualenv in the parent environment, the
diarization helper fails with

```
Fatal Python error: init_fs_encoding: failed to get the Python codec of the filesystem encoding
ModuleNotFoundError: No module named 'encodings'
```

and the whole transcript falls back to `Unattributed`, even though the configured interpreter, the ONNX
Runtime and the model are all present and correct.

Any user who launches the app from a shell with `pyenv`, `conda` or an activated virtualenv can hit this.

- When the app runs the configured Python (readiness probe and the diarization helper), remove the inherited
  `PYTHONHOME`, `PYTHONPATH`, `PYTHONSTARTUP` and `VIRTUAL_ENV` from the child environment, and set
  `PYTHONNOUSERSITE=1` and `PYTHONUTF8=1`.
- The same treatment applies to any other helper the app shells out to.
- The readiness probe must use exactly the same sanitized environment as the real run, so "ready" can never
  disagree with the actual run.

## 2. Errors shown in the UI must be concise

The stored transcript note above embedded a 30-line Python traceback. Errors surfaced to the user must be
short and actionable: one line for the cause and at most a couple of lines of detail, never a raw Python
startup dump. Keep the full detail in a log file under the app data directory when it is needed.

## 3. Verification

- A Rust test that runs the diarization readiness probe and the real helper with a deliberately polluted
  environment (`PYTHONHOME` pointing at a bogus path, `VIRTUAL_ENV` set) and asserts that diarization still
  succeeds and still finds the real speakers in the two-speaker fixture.
- A test asserting that the user-visible error string is short (for example under 240 characters) and contains
  no Python traceback markers.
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

- Reinstall to `/Users/ricodmarlon/Applications/Meetily Pro Rebuild.app` and confirm the real two-speaker
  fixture still yields two speakers through the installed app.

## Ground rules

- Nothing from earlier rounds may be removed.
- Do not claim anything works that is not covered by a passing test.
- Do not touch `/Users/ricodmarlon/Applications/Meetily Pro.app`.

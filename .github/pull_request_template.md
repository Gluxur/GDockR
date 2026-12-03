## What and why

<!-- What does this change, and why? Link the issue: "Fixes #123". -->

## How it was tested

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test`
- [ ] Manual test on a real desktop (apps used, Windows version, display scaling):
- [ ] `smoke_app` run (if runtime behaviour changed), result:

## Safety

- [ ] Any change to a third-party window (owner, visibility, style, position) is recorded in the
      safety journal and undone on exit / rescue, or this PR does not touch that.

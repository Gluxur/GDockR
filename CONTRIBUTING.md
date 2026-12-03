# Contributing to GDockR

Thanks for your interest! Bug reports, ideas and pull requests are welcome.

## Before you start

- For anything bigger than a small fix, please open an issue first to discuss the approach.
- GDockR must never lose a window: any change to a third-party window has to be recorded in
  the safety journal and be reversible (see `src/safety.rs` and the README). Pull requests that
  touch docking, hiding or ownership should explain how this still holds.
- No `SetParent`, no DLL injection, no hooks inside other processes.

## Development setup

- Windows 10/11, Rust stable (MSRV is `rust-version` in `Cargo.toml`), MSVC toolchain.
- `cargo build --release` builds `target\release\gdockr.exe`.

## Checks (same as CI)

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --examples
```

Logic that does not need Win32 (layout tree, guides, hit-testing, journal, controller) is
unit tested with fake window operations (`FakeOps`). Please add tests there.

The programs in `examples/` (spikes and the `smoke_app` end-to-end harness) drive real windows
with simulated input and need an interactive, unlocked desktop. They are not run in CI; if your
change affects runtime behaviour, mention whether you ran `smoke_app` and the result.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat: ...`, `fix(controller): ...`,
  `docs: ...`, `refactor: ...`, `test: ...`, `ci: ...`, `chore: ...`.
- Keep pull requests focused, one logical change per commit.
- Fill in the pull request template (what, why, how it was tested, Windows version / DPI).

## Documentation language

The README and these guides are in English. Code comments are a mix of English and French
(new comments preferably in English). The design notes in `docs/` are in French; contributions
to them can be in English or French.

## License

By contributing, you agree that your contributions are dual licensed under MIT OR Apache-2.0,
as described in the README, without any additional terms or conditions.

Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

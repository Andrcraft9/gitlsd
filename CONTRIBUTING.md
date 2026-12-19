# Contributing

This document defines general project workflow guidelines for both people and agents.

## Validation

Before committing, run all tests, Clippy, and the formatting and diff checks:

```console
cargo test --all-targets --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
git diff --check
```

Clippy enables the pedantic lint group through `Cargo.toml`. All compiler and
Clippy warnings are errors. All checks must pass. Review the diff for unintended
changes before committing.

## Commits

- Treat each commit as a small project iteration that should not break anything.
- Keep each commit minimal and focused on one logical change.
- Split large changes into multiple commits when that makes the history easier to review or revert.
- Use a concise commit subject.
- Keep commit description lines at 80 characters or fewer.
- Use the commit description to explain important details, context, or tradeoffs behind the change.

## Documentation

- Update documentation when a change affects project behavior, usage, setup, architecture, or workflow.
- Keep `README.md`, `ARCHITECTURE.md`, `AGENTS.md`, `CONTRIBUTING.md`, and other relevant docs consistent with the code.

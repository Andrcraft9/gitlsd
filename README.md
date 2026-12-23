# gitlsd

<p>
  <img src="logo.png" alt="gitlsd logo" width="120" align="left">
  <code>gitlsd</code> is a minimal terminal UI for Git designed around three essential operations: git log, git status, and git diff - l,s,d. It aims to be a modern, minimal, and focused alternative to <code>tig</code>.
</p>
<br clear="left">

## Install

With Git and Rust 1.85 or later installed, run this from the `gitlsd` source directory.

```console
cargo install --path .
```

## Use

Inside a Git repository, run `gitlsd` to browse history or pass a branch name to browse commits reachable from that branch.

```console
gitlsd
gitlsd feature/topic
```

- **Log** — Browse commit history and preview the selected commit.
- **Status** — Review staged and unstaged changes, and stage or unstage files or chunks.
- **Diff** — Inspect a commit’s changes by file.

Press `?` in the app for help. Run `gitlsd --help` for command-line options.

To customize gitlsd, run `gitlsd --create-config` and edit `~/.config/gitlsd/config.toml`.

## Debugging

Debug builds accept `--debug KEYS` to replay key presses without a TTY and print a stable plain-text snapshot for integration tests. Separate keys with semicolons and use `semicolon` for the key itself.

```console
cargo run -- --debug 'down;down;up'
```

## Development

- [Contributing](CONTRIBUTING.md)
- [Architecture](ARCHITECTURE.md)
- [Project plan](PLAN.md)
- [Instructions for coding agents](AGENTS.md)

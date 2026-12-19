# Architecture

`gitlsd` is a modular terminal application built around the Git CLI. Git owns repository semantics; `gitlsd` provides configuration, application behavior, and presentation.

## Principles

- **Git-based.** Repository data and behavior come from Git commands. `gitlsd` does not reimplement Git.
- **Configuration-driven.** Commands, pagination, and key bindings are runtime policy rather than application behavior.
- **Modular.** Configuration, repository access, application behavior, and presentation have narrow boundaries. Each can evolve or be replaced without redefining the others.
- **Debug mode is the testing foundation.** Interactive and debug frontends use the same application behavior. Scripted input and stable snapshots make the complete path testable without a terminal.

## Modules

```mermaid
flowchart TD
    Main[main] --> CLI[cli]
    Main --> Config[config]
    Main --> App[app]
    Main --> Git[git]
    Main --> UI[ui]
    Main -. debug build .-> Debug[debug]
    Config --> ConfigFile["config::file"]
    UI --> App
    UI --> Editor[editor]
    Debug --> App
    App --> Config
    App --> Editor
    App --> Git
    Git --> Config
    Git --> GitCLI[Git CLI]
```

- `main` handles startup and config generation, wires the app to the Git adapter, and selects a frontend.
- `cli` defines startup arguments.
- `config` owns defaults, settings, key bindings, and config file I/O. Its private `file` module parses, validates, and serializes TOML.
- `app` owns view state, navigation, search, and actions. It uses `HistorySource` for repository operations and hands editor requests to the frontend.
- `editor` expands editor placeholders and runs the command in the repository root.
- `git` implements `HistorySource` through the Git CLI. It loads repository data, optionally filters diff output, and provides indexes for displayed diffs. Status chunk actions use raw Git patches.
- `ui` handles terminal input and rendering, defers log previews during navigation, and suspends the terminal for editor commands.
- `debug` drives the same app with scripted input and prints stable snapshots for integration tests.

Detailed module responsibilities and implementation contracts are documented in the code.

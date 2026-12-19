//! Deterministic frontend for integration testing.
//!
//! Script tokens become the same keys used by the interactive frontend and
//! drive the same [`App`]. The resulting stable, plain-text snapshot avoids a
//! TTY while preserving the real configuration and Git process boundaries,
//! including show and status metadata, file rows, selections, and diff state.

use std::fmt::Write;

use crate::app::{App, Screen, ShowFocus, ShowState, StatusFocus, StatusGroup, StatusState};
use crate::config::Key;
use crate::git::HistorySource;

const HORIZONTAL_VIEWPORT_WIDTH: usize = 80;

/// Apply scripted keys and return a deterministic application snapshot.
///
/// # Errors
///
/// Returns an error if a script token is empty or is not a recognized key.
pub fn run_script(
    app: &mut App,
    source: &mut impl HistorySource,
    script: &str,
) -> Result<String, String> {
    app.set_horizontal_viewport_width(HORIZONTAL_VIEWPORT_WIDTH);
    if !script.is_empty() {
        for (index, token) in script.split(';').enumerate() {
            if token.is_empty() {
                return Err(format!("script key {} is empty", index + 1));
            }
            let key: Key = token
                .parse()
                .map_err(|reason| format!("script key {}: {reason}", index + 1))?;
            app.handle_key(key, source);
            if !app.is_running() {
                break;
            }
        }
    }
    Ok(snapshot(app))
}

#[must_use]
pub fn snapshot(app: &App) -> String {
    let mut output = String::new();
    let screen = match app.screen() {
        Screen::Log => "log",
        Screen::Help(_) => "help",
        Screen::Show(_) => "show",
        Screen::Status(_) => "status",
    };
    writeln!(output, "screen={screen}").unwrap();
    let log = app.log_state();
    writeln!(output, "running={}", app.is_running()).unwrap();
    writeln!(output, "wrap={}", app.wrap_lines()).unwrap();
    if let Some(request) = app.editor_request() {
        writeln!(output, "editor.directory={}", request.directory().display()).unwrap();
        let command = request
            .command()
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        writeln!(output, "editor.command={command:?}").unwrap();
    }
    writeln!(output, "loaded={}", log.records().len()).unwrap();
    writeln!(output, "selected={}", log.selected()).unwrap();
    writeln!(output, "preview.visible={}", log.preview_visible()).unwrap();
    writeln!(output, "preview.focused={}", log.preview_focused()).unwrap();
    writeln!(output, "preview.offset={}", log.preview_offset()).unwrap();
    writeln!(
        output,
        "log.horizontal-offset={}",
        log.log_horizontal_offset()
    )
    .unwrap();
    writeln!(
        output,
        "preview.horizontal-offset={}",
        log.preview_horizontal_offset()
    )
    .unwrap();
    writeln!(
        output,
        "help.horizontal-offset={}",
        match app.screen() {
            Screen::Help(help) => help.horizontal_offset(),
            _ => 0,
        }
    )
    .unwrap();
    if let Screen::Show(show) = app.screen() {
        write_show_state(&mut output, show);
    }
    if let Some(record) = app.selected_record() {
        writeln!(output, "commit={}", record.id).unwrap();
        writeln!(
            output,
            "display={}",
            crate::git::safe_text(&record.display, false)
        )
        .unwrap();
    } else {
        writeln!(output, "commit=").unwrap();
        writeln!(output, "display=").unwrap();
    }
    writeln!(output, "status={}", app.status().replace('\n', " ")).unwrap();
    if matches!(app.screen(), Screen::Help(_)) {
        writeln!(output, "help:").unwrap();
        for line in app.help_lines() {
            writeln!(output, "  {line}").unwrap();
        }
    } else if let Screen::Show(show) = app.screen() {
        write_show_content(&mut output, show);
    } else if let Screen::Status(status) = app.screen() {
        write_status_state(&mut output, status);
        write_status_content(&mut output, status);
    } else {
        if log.preview_visible() {
            writeln!(output, "preview:").unwrap();
            for line in log.preview_lines() {
                writeln!(output, "  {}", crate::git::safe_text(line, false)).unwrap();
            }
        }
        writeln!(output, "rows:").unwrap();
        for (index, record) in log.records().iter().enumerate() {
            let marker = if index == log.selected() { '>' } else { ' ' };
            writeln!(
                output,
                "{marker} {index} {}",
                crate::git::safe_text(&record.display, false)
            )
            .unwrap();
        }
    }
    output
}

fn write_show_state(output: &mut String, show: &ShowState) {
    let focus = match show.focus() {
        ShowFocus::Explorer => "explorer",
        ShowFocus::Diff => "diff",
    };
    writeln!(output, "show.focus={focus}").unwrap();
    writeln!(output, "show.diff.fullscreen={}", show.diff_fullscreen()).unwrap();
    writeln!(
        output,
        "show.selected={}",
        show.selected()
            .map_or_else(String::new, |selected| selected.to_string())
    )
    .unwrap();
    writeln!(output, "show.explorer.offset={}", show.explorer_offset()).unwrap();
    writeln!(
        output,
        "show.explorer.horizontal-offset={}",
        show.explorer_horizontal_offset()
    )
    .unwrap();
    writeln!(output, "show.diff.offset={}", show.diff_offset()).unwrap();
    writeln!(
        output,
        "show.diff.horizontal-offset={}",
        show.diff_horizontal_offset()
    )
    .unwrap();
}

fn write_show_content(output: &mut String, show: &ShowState) {
    writeln!(output, "show.metadata:").unwrap();
    for line in show.metadata() {
        writeln!(output, "  {}", crate::git::safe_text(line, false)).unwrap();
    }
    writeln!(output, "show.files:").unwrap();
    for (index, file) in show.files().iter().enumerate() {
        let marker = if show.selected() == Some(index) {
            '>'
        } else {
            ' '
        };
        writeln!(
            output,
            "{marker} {index} {}",
            crate::git::safe_text(&file.display, false)
        )
        .unwrap();
    }
    writeln!(output, "show.diff:").unwrap();
    for line in show.diff_lines() {
        writeln!(output, "  {}", crate::git::safe_text(line, false)).unwrap();
    }
}

fn write_status_state(output: &mut String, status: &StatusState) {
    let focus = match status.focus() {
        StatusFocus::Explorer => "explorer",
        StatusFocus::Diff => "diff",
    };
    let group = match status.group() {
        StatusGroup::Staged => "staged",
        StatusGroup::Unstaged => "unstaged",
    };
    writeln!(output, "status.focus={focus}").unwrap();
    writeln!(
        output,
        "status.diff.fullscreen={}",
        status.diff_fullscreen()
    )
    .unwrap();
    writeln!(output, "status.group={group}").unwrap();
    writeln!(
        output,
        "status.selected={}",
        status
            .selected()
            .map_or_else(String::new, |selected| selected.to_string())
    )
    .unwrap();
    writeln!(
        output,
        "status.staged.selected={}",
        status
            .staged_selected()
            .map_or_else(String::new, |selected| selected.to_string())
    )
    .unwrap();
    writeln!(
        output,
        "status.unstaged.selected={}",
        status
            .unstaged_selected()
            .map_or_else(String::new, |selected| selected.to_string())
    )
    .unwrap();
    writeln!(
        output,
        "status.explorer.offset={}",
        status.explorer_offset()
    )
    .unwrap();
    writeln!(
        output,
        "status.staged.offset={}",
        status.staged_explorer_offset()
    )
    .unwrap();
    writeln!(
        output,
        "status.unstaged.offset={}",
        status.unstaged_explorer_offset()
    )
    .unwrap();
    writeln!(output, "status.diff.offset={}", status.diff_offset()).unwrap();
    writeln!(
        output,
        "status.explorer.horizontal-offset={}",
        status.explorer_horizontal_offset()
    )
    .unwrap();
    writeln!(
        output,
        "status.diff.horizontal-offset={}",
        status.diff_horizontal_offset()
    )
    .unwrap();
}

fn write_status_content(output: &mut String, status: &StatusState) {
    writeln!(output, "status.staged:").unwrap();
    for (index, file) in status.staged().iter().enumerate() {
        let marker = if status.staged_selected() == Some(index) {
            '>'
        } else {
            ' '
        };
        writeln!(
            output,
            "{marker} {index} {}",
            crate::git::safe_text(&file.display, false)
        )
        .unwrap();
    }
    writeln!(output, "status.unstaged:").unwrap();
    for (index, file) in status.unstaged().iter().enumerate() {
        let marker = if status.unstaged_selected() == Some(index) {
            '>'
        } else {
            ' '
        };
        writeln!(
            output,
            "{marker} {index} {}",
            crate::git::safe_text(&file.display, false)
        )
        .unwrap();
    }
    writeln!(output, "status.diff:").unwrap();
    for line in status.diff_lines() {
        writeln!(output, "  {}", crate::git::safe_text(line, false)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::Config;
    use crate::git::{CommitRecord, GitError, HistorySource};

    use super::*;

    struct Empty;

    impl HistorySource for Empty {
        fn load(&mut self, _offset: usize, _limit: usize) -> Result<Vec<CommitRecord>, GitError> {
            Ok(Vec::new())
        }
    }

    struct Fixture {
        records: Vec<CommitRecord>,
        preview: Vec<String>,
    }

    impl HistorySource for Fixture {
        fn load(&mut self, offset: usize, limit: usize) -> Result<Vec<CommitRecord>, GitError> {
            Ok(self
                .records
                .iter()
                .skip(offset)
                .take(limit)
                .cloned()
                .collect())
        }

        fn load_preview(&mut self, _id: &str) -> Result<Vec<String>, GitError> {
            Ok(self.preview.clone())
        }
    }

    #[test]
    fn invalid_script_key_is_actionable() {
        let mut app = App::new(Config::default());
        let error = run_script(&mut app, &mut Empty, "not-a-key").unwrap_err();
        assert!(error.contains("script key 1"));
        assert!(error.contains("unknown key"));
    }

    #[test]
    fn wrap_binding_toggles_and_can_be_rebound() {
        let mut app = App::new(Config::default());
        assert!(snapshot(&app).contains("wrap=false\n"));
        assert!(
            run_script(&mut app, &mut Empty, "w")
                .unwrap()
                .contains("wrap=true\n")
        );
        assert!(
            run_script(&mut app, &mut Empty, "w")
                .unwrap()
                .contains("wrap=false\n")
        );

        let config =
            Config::parse("[bindings]\nx = \"toggle-wrap\"\n", Path::new("debug.toml")).unwrap();
        assert!(
            config
                .help_lines()
                .contains(&"binding.x=toggle-wrap".into())
        );
        let mut app = App::new(config);
        assert!(
            run_script(&mut app, &mut Empty, "x")
                .unwrap()
                .contains("wrap=true\n")
        );
    }

    #[test]
    fn named_semicolon_key_is_scriptable() {
        let config = Config::parse(
            "[bindings]\nsemicolon = \"quit\"\n",
            Path::new("debug.toml"),
        )
        .unwrap();
        let mut app = App::new(config);
        let snapshot = run_script(&mut app, &mut Empty, "semicolon").unwrap();
        assert!(snapshot.contains("running=false\n"));
    }

    #[test]
    fn preview_snapshot_strips_unsafe_controls_and_sgr() {
        let mut app = App::new(Config::default());
        let mut history = Fixture {
            records: vec![CommitRecord {
                id: "id".into(),
                display: "row".into(),
            }],
            preview: vec!["\x1b[31mred\x1b[m\x1b[2J".into()],
        };
        app.initialize(&mut history).unwrap();
        assert_eq!(
            crate::git::safe_text(&app.log_state().preview_lines()[0], true),
            "\x1b[31mred\x1b[m"
        );
        let output = snapshot(&app);
        assert!(output.contains("red"));
        assert!(!output.contains("�[2J"));
        assert!(!output.contains('\x1b'));
    }

    #[test]
    fn scripted_horizontal_navigation_exposes_view_offsets() {
        let mut app = App::new(Config::default());
        let mut history = Fixture {
            records: vec![CommitRecord {
                id: "id".into(),
                display: "x".repeat(200),
            }],
            preview: Vec::new(),
        };
        app.initialize(&mut history).unwrap();
        let output = run_script(&mut app, &mut history, "shift-right;right;left").unwrap();
        assert!(output.contains("log.horizontal-offset=10\n"));
        assert!(output.contains("preview.horizontal-offset=0\n"));
        assert!(output.contains("help.horizontal-offset=0\n"));
    }

    #[test]
    fn scripted_home_and_end_jump_horizontal_offsets() {
        let mut app = App::new(Config::default());
        let mut history = Fixture {
            records: vec![CommitRecord {
                id: "id".into(),
                display: "x".repeat(200),
            }],
            preview: Vec::new(),
        };
        app.initialize(&mut history).unwrap();
        let end = run_script(&mut app, &mut history, "end").unwrap();
        assert!(end.contains("log.horizontal-offset=120\n"));
        let start = run_script(&mut app, &mut history, "home").unwrap();
        assert!(start.contains("log.horizontal-offset=0\n"));
    }
}

//! Runtime policy and frontend-independent input vocabulary.
//!
//! This module owns defaults, configuration discovery, creation and parsing, effective
//! settings (including typed diff presentation recognition), and the mapping from
//! physical [`Key`] values to domain-grouped application [`Action`] values. The grouped runtime vocabulary retains the
//! same user-facing action names for configuration and effective help.

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Action {
    Navigation(NavigationAction),
    Search(SearchAction),
    Global(GlobalAction),
    Preview(PreviewAction),
    Show(ShowAction),
    Status(StatusAction),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum NavigationAction {
    MoveDown,
    MoveUp,
    NextChunk,
    PreviousChunk,
    NextFile,
    PreviousFile,
    PageDown,
    PageUp,
    ScrollStart,
    ScrollEnd,
    ScrollRight,
    ScrollLeft,
    ScrollRightFast,
    ScrollLeftFast,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum SearchAction {
    Start,
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum GlobalAction {
    Command,
    Help,
    Log,
    OpenEditor,
    ToggleWrap,
    Refresh,
    Back,
    Quit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum PreviewAction {
    Toggle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ShowAction {
    Open,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum StatusAction {
    Open,
    SwitchGroup,
    ToggleStage,
    Revert,
}

impl Action {
    pub const ALL: [Self; 31] = [
        Self::Navigation(NavigationAction::MoveDown),
        Self::Navigation(NavigationAction::MoveUp),
        Self::Navigation(NavigationAction::NextChunk),
        Self::Navigation(NavigationAction::PreviousChunk),
        Self::Navigation(NavigationAction::NextFile),
        Self::Navigation(NavigationAction::PreviousFile),
        Self::Navigation(NavigationAction::PageDown),
        Self::Navigation(NavigationAction::PageUp),
        Self::Navigation(NavigationAction::ScrollStart),
        Self::Navigation(NavigationAction::ScrollEnd),
        Self::Navigation(NavigationAction::ScrollRight),
        Self::Navigation(NavigationAction::ScrollLeft),
        Self::Navigation(NavigationAction::ScrollRightFast),
        Self::Navigation(NavigationAction::ScrollLeftFast),
        Self::Search(SearchAction::Start),
        Self::Search(SearchAction::Next),
        Self::Search(SearchAction::Previous),
        Self::Global(GlobalAction::Command),
        Self::Global(GlobalAction::Help),
        Self::Global(GlobalAction::Log),
        Self::Global(GlobalAction::OpenEditor),
        Self::Global(GlobalAction::ToggleWrap),
        Self::Global(GlobalAction::Refresh),
        Self::Global(GlobalAction::Back),
        Self::Global(GlobalAction::Quit),
        Self::Preview(PreviewAction::Toggle),
        Self::Show(ShowAction::Open),
        Self::Status(StatusAction::Open),
        Self::Status(StatusAction::SwitchGroup),
        Self::Status(StatusAction::ToggleStage),
        Self::Status(StatusAction::Revert),
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Navigation(action) => action.name(),
            Self::Search(action) => action.name(),
            Self::Global(action) => action.name(),
            Self::Preview(action) => action.name(),
            Self::Show(action) => action.name(),
            Self::Status(action) => action.name(),
        }
    }
}

impl NavigationAction {
    const fn name(self) -> &'static str {
        match self {
            Self::MoveDown => "move-down",
            Self::MoveUp => "move-up",
            Self::NextChunk => "next-chunk",
            Self::PreviousChunk => "previous-chunk",
            Self::NextFile => "next-file",
            Self::PreviousFile => "previous-file",
            Self::PageDown => "page-down",
            Self::PageUp => "page-up",
            Self::ScrollStart => "scroll-start",
            Self::ScrollEnd => "scroll-end",
            Self::ScrollRight => "scroll-right",
            Self::ScrollLeft => "scroll-left",
            Self::ScrollRightFast => "scroll-right-fast",
            Self::ScrollLeftFast => "scroll-left-fast",
        }
    }
}

impl SearchAction {
    const fn name(self) -> &'static str {
        match self {
            Self::Start => "search",
            Self::Next => "search-next",
            Self::Previous => "search-previous",
        }
    }
}

impl GlobalAction {
    const fn name(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Help => "help",
            Self::Log => "log-mode",
            Self::OpenEditor => "open-editor",
            Self::ToggleWrap => "toggle-wrap",
            Self::Refresh => "refresh",
            Self::Back => "back",
            Self::Quit => "quit",
        }
    }
}

impl PreviewAction {
    const fn name(self) -> &'static str {
        match self {
            Self::Toggle => "toggle-preview",
        }
    }
}

impl ShowAction {
    const fn name(self) -> &'static str {
        match self {
            Self::Open => "show-mode",
        }
    }
}

impl StatusAction {
    const fn name(self) -> &'static str {
        match self {
            Self::Open => "status-mode",
            Self::SwitchGroup => "status-switch-group",
            Self::ToggleStage => "status-toggle-stage",
            Self::Revert => "status-revert",
        }
    }
}

impl FromStr for Action {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|action| action.name() == value)
            .ok_or_else(|| format!("unknown action `{value}`"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Key {
    Char(char),
    Up,
    Down,
    ShiftUp,
    ShiftDown,
    PageUp,
    PageDown,
    Home,
    End,
    Left,
    Right,
    ShiftLeft,
    ShiftRight,
    Escape,
    Enter,
    Backspace,
    Tab,
    Ctrl(char),
}

impl Key {
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            Self::Char(' ') => "space".into(),
            Self::Char(';') => "semicolon".into(),
            Self::Char(value) => value.to_string(),
            Self::Up => "up".into(),
            Self::Down => "down".into(),
            Self::ShiftUp => "shift-up".into(),
            Self::ShiftDown => "shift-down".into(),
            Self::PageUp => "page-up".into(),
            Self::PageDown => "page-down".into(),
            Self::Home => "home".into(),
            Self::End => "end".into(),
            Self::Left => "left".into(),
            Self::Right => "right".into(),
            Self::ShiftLeft => "shift-left".into(),
            Self::ShiftRight => "shift-right".into(),
            Self::Escape => "esc".into(),
            Self::Enter => "enter".into(),
            Self::Backspace => "backspace".into(),
            Self::Tab => "tab".into(),
            Self::Ctrl(value) => format!("ctrl-{value}"),
        }
    }
}

impl FromStr for Key {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "up" => Ok(Self::Up),
            "down" => Ok(Self::Down),
            "shift-up" => Ok(Self::ShiftUp),
            "shift-down" => Ok(Self::ShiftDown),
            "page-up" | "pgup" => Ok(Self::PageUp),
            "page-down" | "pgdn" => Ok(Self::PageDown),
            "home" => Ok(Self::Home),
            "end" => Ok(Self::End),
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "shift-left" => Ok(Self::ShiftLeft),
            "shift-right" => Ok(Self::ShiftRight),
            "esc" | "escape" => Ok(Self::Escape),
            "enter" | "return" => Ok(Self::Enter),
            "backspace" | "bs" => Ok(Self::Backspace),
            "tab" => Ok(Self::Tab),
            "space" => Ok(Self::Char(' ')),
            "semicolon" => Ok(Self::Char(';')),
            _ if value.starts_with("ctrl-") && value.chars().count() == 6 => {
                Ok(Self::Ctrl(value.chars().nth(5).expect("validated length")))
            }
            _ if value.chars().count() == 1 => {
                Ok(Self::Char(value.chars().next().expect("validated length")))
            }
            _ => Err(format!("unknown key `{value}`")),
        }
    }
}

/// Explicit recognition rules for unified diff presentation. Missing labels disable
/// a rule; empty labels enable unlabeled headers. Raw Git syntax is always supported.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DiffPresentation {
    pub file_added_label: Option<String>,
    pub file_modified_label: Option<String>,
    pub file_removed_label: Option<String>,
    pub file_renamed_label: Option<String>,
    pub file_copied_label: Option<String>,
    pub hunk_label: Option<String>,
    pub decoration_chars: String,
    pub line_separators: Option<[String; 2]>,
}

impl DiffPresentation {
    fn settings(&self) -> Vec<(&'static str, Vec<String>)> {
        let mut settings = Vec::new();
        for (name, label) in [
            ("file-added-label", &self.file_added_label),
            ("file-modified-label", &self.file_modified_label),
            ("file-removed-label", &self.file_removed_label),
            ("file-renamed-label", &self.file_renamed_label),
            ("file-copied-label", &self.file_copied_label),
            ("hunk-label", &self.hunk_label),
        ] {
            if let Some(label) = label {
                settings.push((name, vec![label.clone()]));
            }
        }
        settings.push(("decoration-chars", vec![self.decoration_chars.clone()]));
        if let Some(separators) = &self.line_separators {
            settings.push(("line-separators", separators.to_vec()));
        }
        settings
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub log_command: Vec<String>,
    pub preview_command: Vec<String>,
    pub show_commit_command: Vec<String>,
    pub show_command: Vec<String>,
    pub status_diff_command: Vec<String>,
    pub diff_filter: Option<Vec<String>>,
    pub diff_presentation: DiffPresentation,
    pub editor_command: Vec<String>,
    pub batch_size: usize,
    pub log_split_ratio: (u16, u16),
    pub show_split_ratio: (u16, u16),
    pub status_split_ratio: (u16, u16),
    pub bindings: BTreeMap<Key, Action>,
    pub source: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        use NavigationAction::{ScrollLeftFast, ScrollRightFast};

        let bindings = [
            (
                Key::Char('j'),
                Action::Navigation(NavigationAction::MoveDown),
            ),
            (Key::Down, Action::Navigation(NavigationAction::MoveDown)),
            (Key::Char('k'), Action::Navigation(NavigationAction::MoveUp)),
            (Key::Up, Action::Navigation(NavigationAction::MoveUp)),
            (
                Key::ShiftDown,
                Action::Navigation(NavigationAction::NextChunk),
            ),
            (
                Key::ShiftUp,
                Action::Navigation(NavigationAction::PreviousChunk),
            ),
            (
                Key::Char('}'),
                Action::Navigation(NavigationAction::NextFile),
            ),
            (
                Key::Char('{'),
                Action::Navigation(NavigationAction::PreviousFile),
            ),
            (
                Key::PageDown,
                Action::Navigation(NavigationAction::PageDown),
            ),
            (Key::PageUp, Action::Navigation(NavigationAction::PageUp)),
            (Key::Home, Action::Navigation(NavigationAction::ScrollStart)),
            (Key::End, Action::Navigation(NavigationAction::ScrollEnd)),
            (
                Key::Right,
                Action::Navigation(NavigationAction::ScrollRight),
            ),
            (Key::Left, Action::Navigation(NavigationAction::ScrollLeft)),
            (Key::ShiftRight, Action::Navigation(ScrollRightFast)),
            (Key::ShiftLeft, Action::Navigation(ScrollLeftFast)),
            (Key::Char('/'), Action::Search(SearchAction::Start)),
            (Key::Char('n'), Action::Search(SearchAction::Next)),
            (Key::Char('N'), Action::Search(SearchAction::Previous)),
            (Key::Char(':'), Action::Global(GlobalAction::Command)),
            (Key::Char('?'), Action::Global(GlobalAction::Help)),
            (Key::Char('m'), Action::Global(GlobalAction::Log)),
            (Key::Char('e'), Action::Global(GlobalAction::OpenEditor)),
            (Key::Char('w'), Action::Global(GlobalAction::ToggleWrap)),
            (Key::Escape, Action::Global(GlobalAction::Back)),
            (Key::Char('q'), Action::Global(GlobalAction::Back)),
            (Key::Ctrl('c'), Action::Global(GlobalAction::Quit)),
            (Key::Char('p'), Action::Preview(PreviewAction::Toggle)),
            (Key::Char('d'), Action::Show(ShowAction::Open)),
            (Key::Char('s'), Action::Status(StatusAction::Open)),
            (Key::Tab, Action::Status(StatusAction::SwitchGroup)),
            (Key::Char('u'), Action::Status(StatusAction::ToggleStage)),
            (Key::Char('r'), Action::Global(GlobalAction::Refresh)),
            (Key::Char('R'), Action::Status(StatusAction::Revert)),
        ]
        .into_iter()
        .collect();

        Self {
            log_command: vec![
                "git".into(),
                "log".into(),
                "--oneline".into(),
                "--decorate".into(),
                "--color=always".into(),
            ],
            preview_command: vec![
                "git".into(),
                "show".into(),
                "--stat".into(),
                "--patch".into(),
                "--color=always".into(),
            ],
            show_commit_command: vec![
                "git".into(),
                "show".into(),
                "--no-patch".into(),
                "--color=always".into(),
            ],
            show_command: vec![
                "git".into(),
                "show".into(),
                "--patch".into(),
                "--format=".into(),
                "--color=always".into(),
            ],
            status_diff_command: vec!["git".into(), "diff".into(), "--color=always".into()],
            diff_filter: None,
            diff_presentation: DiffPresentation::default(),
            editor_command: vec!["micro".into(), "+line".into(), "file".into()],
            batch_size: 100,
            log_split_ratio: (1, 1),
            show_split_ratio: (1, 2),
            status_split_ratio: (1, 2),
            bindings,
            source: None,
        }
    }
}

#[derive(Debug)]
pub struct ConfigError {
    location: String,
    reason: String,
}

#[derive(Debug, Eq, PartialEq)]
pub enum CreateDefaultConfig {
    Created(PathBuf),
    Exists(PathBuf),
}

impl ConfigError {
    fn new(location: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            location: location.into(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.location, self.reason)
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Create the default configuration without overwriting an existing file.
    ///
    /// # Errors
    ///
    /// Returns an error if HOME is unset or the directory or file cannot be written.
    pub fn create_default() -> Result<CreateDefaultConfig, ConfigError> {
        Self::create(&Self::default())
    }

    /// Create the delta and VS Code configuration without overwriting an existing file.
    ///
    /// # Errors
    ///
    /// Returns an error if HOME is unset or the directory or file cannot be written.
    pub fn create_delta() -> Result<CreateDefaultConfig, ConfigError> {
        Self::create(&Self::delta())
    }

    fn delta() -> Self {
        Self {
            preview_command: vec![
                "git".into(),
                "show".into(),
                "--stat".into(),
                "--color=always".into(),
            ],
            diff_filter: Some(vec![
                "delta".into(),
                "--paging".into(),
                "never".into(),
                "--line-numbers".into(),
                "--light".into(),
                "--no-gitconfig".into(),
                "--file-added-label=added:".into(),
                "--file-modified-label=modified:".into(),
                "--file-removed-label=removed:".into(),
                "--file-renamed-label=renamed:".into(),
                "--file-copied-label=copied:".into(),
                "--hunk-header-style=line-number syntax".into(),
                "--line-numbers-left-format={nm:^4}⋮".into(),
                "--line-numbers-right-format={np:^4}│".into(),
            ]),
            diff_presentation: DiffPresentation {
                file_added_label: Some("added:".into()),
                file_modified_label: Some("modified:".into()),
                file_removed_label: Some("removed:".into()),
                file_renamed_label: Some("renamed:".into()),
                file_copied_label: Some("copied:".into()),
                hunk_label: Some(String::new()),
                decoration_chars: "─━═│┃║┌┐└┘├┤┏┓┗┛┣┫╭╮╰╯╔╗╚╝".into(),
                line_separators: Some(["⋮".into(), "│".into()]),
            },
            editor_command: vec![
                "code".into(),
                "-g".into(),
                "--goto".into(),
                "file:line".into(),
            ],
            ..Self::default()
        }
    }

    fn create(config: &Self) -> Result<CreateDefaultConfig, ConfigError> {
        let path = default_path().ok_or_else(|| {
            ConfigError::new(
                "configuration",
                "cannot determine default path because HOME is not set",
            )
        })?;
        let directory = path
            .parent()
            .expect("default configuration path has a parent");
        fs::create_dir_all(directory).map_err(|error| {
            ConfigError::new(directory.display().to_string(), error.to_string())
        })?;

        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Ok(CreateDefaultConfig::Exists(path));
            }
            Err(error) => {
                return Err(ConfigError::new(
                    path.display().to_string(),
                    error.to_string(),
                ));
            }
        };
        file.write_all(config.file_contents().as_bytes())
            .map_err(|error| ConfigError::new(path.display().to_string(), error.to_string()))?;
        Ok(CreateDefaultConfig::Created(path))
    }

    /// Load an explicit configuration or discover the default configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if the selected file cannot be read or contains invalid configuration.
    pub fn load(explicit: Option<&Path>) -> Result<Self, ConfigError> {
        let path = match explicit {
            Some(path) => Some(path.to_path_buf()),
            None => default_path(),
        };
        let Some(path) = path else {
            return Ok(Self::default());
        };
        Self::load_path(&path, explicit.is_none())
    }

    fn load_path(path: &Path, missing_is_default: bool) -> Result<Self, ConfigError> {
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) if missing_is_default && error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(ConfigError::new(
                    path.display().to_string(),
                    error.to_string(),
                ));
            }
        };
        Self::parse(&contents, path)
    }

    /// Parse configuration text, using `source` in diagnostic locations.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid syntax, settings, commands, or key bindings.
    pub fn parse(contents: &str, source: &Path) -> Result<Self, ConfigError> {
        let mut config = Self {
            source: Some(source.to_path_buf()),
            ..Self::default()
        };
        for (index, line) in contents.lines().enumerate() {
            let location = format!("{}:{}", source.display(), index + 1);
            let tokens = tokenize(line).map_err(|reason| ConfigError::new(&location, reason))?;
            if tokens.is_empty() {
                continue;
            }
            match tokens[0].as_str() {
                "set" => config.parse_set(&tokens[1..], &location)?,
                "bind" => config.parse_bind(&tokens[1..], &location)?,
                directive => {
                    return Err(ConfigError::new(
                        location,
                        format!("unknown directive `{directive}`; expected `set` or `bind`"),
                    ));
                }
            }
        }
        Ok(config)
    }

    fn parse_set(&mut self, input: &[String], location: &str) -> Result<(), ConfigError> {
        let input = without_optional_separator(input);
        let Some((name, values)) = input.split_first() else {
            return Err(ConfigError::new(location, "`set` requires a setting name"));
        };
        match name.as_str() {
            "log" => {
                if values.get(..2) != Some(&["git".to_owned(), "log".to_owned()]) {
                    return Err(ConfigError::new(
                        location,
                        "required form: `set log git log <options>`",
                    ));
                }
                validate_log(values).map_err(|reason| ConfigError::new(location, reason))?;
                self.log_command = values.to_vec();
            }
            "log-split-ratio" | "show-split-ratio" | "status-split-ratio" => {
                let ratio = values.first().filter(|_| values.len() == 1)
                    .and_then(|value| value.split_once(':'))
                    .and_then(|(first, second)| {
                        Some((first.parse::<u16>().ok()?, second.parse::<u16>().ok()?))
                    })
                    .filter(|(first, second)| *first > 0 && *second > 0)
                    .ok_or_else(|| ConfigError::new(
                        location,
                        format!("`set {name}` requires two positive integers from 1 to 65535 separated by `:` (for example, 1:2)"),
                    ))?;
                match name.as_str() {
                    "log-split-ratio" => self.log_split_ratio = ratio,
                    "show-split-ratio" => self.show_split_ratio = ratio,
                    "status-split-ratio" => self.status_split_ratio = ratio,
                    _ => unreachable!(),
                }
            }
            "batch-size" => {
                if values.len() != 1 {
                    return Err(ConfigError::new(
                        location,
                        "`set batch-size` requires one positive integer",
                    ));
                }
                self.batch_size = values[0].parse().map_err(|_| {
                    ConfigError::new(location, "batch size must be a positive integer")
                })?;
                if self.batch_size == 0 {
                    return Err(ConfigError::new(
                        location,
                        "batch size must be greater than zero",
                    ));
                }
            }
            "preview" => {
                validate_show(values, "preview", location)?;
                self.preview_command = values.to_vec();
            }
            "show-commit" => {
                validate_show(values, "show-commit", location)?;
                self.show_commit_command = values.to_vec();
            }
            "show" => {
                validate_show(values, "show", location)?;
                self.show_command = values.to_vec();
            }
            "diff-filter" => {
                if values.first().is_some_and(String::is_empty)
                    || values.iter().any(|value| value.contains('\0'))
                {
                    return Err(ConfigError::new(
                        location,
                        "diff-filter requires a nonempty executable and arguments without NUL bytes",
                    ));
                }
                self.diff_filter = (!values.is_empty()).then(|| values.to_vec());
            }
            name if name.starts_with("diff-filter-") => {
                self.parse_diff_presentation(name, values, location)?;
            }
            "editor" => {
                self.parse_editor(values, location)?;
            }
            "status-diff" => {
                validate_status_diff(values, location)?;
                self.status_diff_command = values.to_vec();
            }
            _ => {
                return Err(ConfigError::new(
                    location,
                    format!("unknown setting `{name}`"),
                ));
            }
        }
        Ok(())
    }

    fn parse_editor(&mut self, values: &[String], location: &str) -> Result<(), ConfigError> {
        if values.first().is_none_or(String::is_empty)
            || values.iter().any(|value| value.contains('\0'))
        {
            return Err(ConfigError::new(
                location,
                "editor requires a nonempty executable and arguments without NUL bytes",
            ));
        }
        if !values.iter().any(|value| editor_placeholder(value, "file"))
            || !values.iter().any(|value| editor_placeholder(value, "line"))
        {
            return Err(ConfigError::new(
                location,
                "editor requires both file and line placeholders",
            ));
        }
        self.editor_command = values.to_vec();
        Ok(())
    }

    fn parse_diff_presentation(
        &mut self,
        name: &str,
        values: &[String],
        location: &str,
    ) -> Result<(), ConfigError> {
        if values
            .iter()
            .any(|value| value.chars().any(char::is_control))
        {
            return Err(ConfigError::new(
                location,
                "diff recognition settings cannot contain control characters",
            ));
        }
        let name = &name["diff-filter-".len()..];
        if name == "line-separators" {
            if values.len() != 2 || values.iter().any(String::is_empty) || values[0] == values[1] {
                return Err(ConfigError::new(
                    location,
                    "line-separators requires two nonempty, distinct strings",
                ));
            }
            self.diff_presentation.line_separators = Some([values[0].clone(), values[1].clone()]);
        } else {
            if values.len() != 1 {
                return Err(ConfigError::new(
                    location,
                    "diff recognition setting requires one string (which may be empty)",
                ));
            }
            let value = values[0].clone();
            match name {
                "file-added-label" => self.diff_presentation.file_added_label = Some(value),
                "file-modified-label" => {
                    self.diff_presentation.file_modified_label = Some(value);
                }
                "file-removed-label" => {
                    self.diff_presentation.file_removed_label = Some(value);
                }
                "file-renamed-label" => {
                    self.diff_presentation.file_renamed_label = Some(value);
                }
                "file-copied-label" => {
                    self.diff_presentation.file_copied_label = Some(value);
                }
                "hunk-label" => self.diff_presentation.hunk_label = Some(value),
                "decoration-chars" => self.diff_presentation.decoration_chars = value,
                _ => {
                    return Err(ConfigError::new(
                        location,
                        format!("unknown setting `diff-filter-{name}`"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn parse_bind(&mut self, input: &[String], location: &str) -> Result<(), ConfigError> {
        let input = without_optional_separator(input);
        if input.len() != 2 {
            return Err(ConfigError::new(
                location,
                "`bind` requires exactly a key and an action",
            ));
        }
        let key: Key = input[0]
            .parse()
            .map_err(|reason: String| ConfigError::new(location, reason))?;
        if matches!(key, Key::Enter | Key::Backspace) {
            return Err(ConfigError::new(
                location,
                "enter and backspace are reserved for text entry",
            ));
        }
        let action = input[1]
            .parse()
            .map_err(|reason: String| ConfigError::new(location, reason))?;
        self.bindings.insert(key, action);
        Ok(())
    }

    #[must_use]
    pub fn action_for(&self, key: &Key) -> Option<Action> {
        self.bindings.get(key).copied()
    }

    #[must_use]
    pub fn help_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "setting.log={}",
                self.log_command
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!("setting.batch-size={}", self.batch_size),
            format!(
                "setting.log-split-ratio={}:{}",
                self.log_split_ratio.0, self.log_split_ratio.1
            ),
            format!(
                "setting.show-split-ratio={}:{}",
                self.show_split_ratio.0, self.show_split_ratio.1
            ),
            format!(
                "setting.status-split-ratio={}:{}",
                self.status_split_ratio.0, self.status_split_ratio.1
            ),
            format!(
                "setting.diff-filter={}",
                self.diff_filter
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "setting.preview={}",
                self.preview_command
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "setting.show-commit={}",
                self.show_commit_command
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "setting.show={}",
                self.show_command
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "setting.status-diff={}",
                self.status_diff_command
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "setting.editor={}",
                self.editor_command
                    .iter()
                    .map(|argument| quote_argument(argument))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            format!(
                "setting.config={}",
                self.source
                    .as_ref()
                    .map_or_else(|| "defaults".into(), |path| path.display().to_string())
            ),
        ];
        for (name, values) in self.diff_presentation.settings() {
            lines.push(format!(
                "setting.diff-filter-{name}={}",
                format_arguments(&values)
            ));
        }
        lines.extend(
            self.bindings
                .iter()
                .map(|(key, action)| format!("binding.{}={}", key.display(), action.name())),
        );
        lines
    }

    fn file_contents(&self) -> String {
        let mut lines = vec![
            format!("set log = {}", format_arguments(&self.log_command)),
            format!("set batch-size = {}", self.batch_size),
            format!(
                "set log-split-ratio = {}:{}",
                self.log_split_ratio.0, self.log_split_ratio.1
            ),
            format!(
                "set show-split-ratio = {}:{}",
                self.show_split_ratio.0, self.show_split_ratio.1
            ),
            format!(
                "set status-split-ratio = {}:{}",
                self.status_split_ratio.0, self.status_split_ratio.1
            ),
            format!("set preview = {}", format_arguments(&self.preview_command)),
            format!(
                "set show-commit = {}",
                format_arguments(&self.show_commit_command)
            ),
            format!("set show = {}", format_arguments(&self.show_command)),
            format!(
                "set status-diff = {}",
                format_arguments(&self.status_diff_command)
            ),
            format!(
                "set diff-filter = {}",
                format_arguments(self.diff_filter.as_deref().unwrap_or_default())
            ),
            format!("set editor = {}", format_arguments(&self.editor_command)),
        ];
        for (name, values) in self.diff_presentation.settings() {
            lines.push(format!(
                "set diff-filter-{name} = {}",
                format_arguments(&values)
            ));
        }
        lines.extend(
            self.bindings
                .iter()
                .map(|(key, action)| format!("bind {} = {}", key.display(), action.name())),
        );
        format!("{}\n", lines.join("\n"))
    }
}

fn editor_placeholder(argument: &str, name: &str) -> bool {
    argument == name
        || argument == format!("+{name}")
        || argument == "file:line"
        || argument.contains(&format!("{{{name}}}"))
}

fn validate_show(arguments: &[String], setting: &str, location: &str) -> Result<(), ConfigError> {
    if arguments.get(..2) != Some(&["git".to_owned(), "show".to_owned()]) {
        return Err(ConfigError::new(
            location,
            format!("required form: `set {setting} git show <options>`"),
        ));
    }
    Ok(())
}

fn validate_status_diff(arguments: &[String], location: &str) -> Result<(), ConfigError> {
    if arguments.get(..2) != Some(&["git".to_owned(), "diff".to_owned()]) {
        return Err(ConfigError::new(
            location,
            "required form: `set status-diff git diff <options>`",
        ));
    }
    Ok(())
}

fn validate_log(arguments: &[String]) -> Result<(), String> {
    let mut one_line = false;
    let mut arguments = arguments[2..].iter();
    while let Some(argument) = arguments.next() {
        if argument == "--" {
            break;
        }
        let name = argument.split('=').next().unwrap_or(argument);
        if !argument.contains('=')
            && matches!(
                name,
                "--grep"
                    | "--author"
                    | "--committer"
                    | "--since"
                    | "--until"
                    | "--after"
                    | "--before"
                    | "--date"
                    | "--encoding"
                    | "--max-count"
                    | "--skip"
                    | "-n"
                    | "-S"
                    | "-G"
            )
        {
            arguments.next();
            continue;
        }
        if matches!(
            name,
            "--graph"
                | "-p"
                | "-u"
                | "--patch"
                | "--raw"
                | "--stat"
                | "--numstat"
                | "--shortstat"
                | "--summary"
                | "--name-only"
                | "--name-status"
                | "--patch-with-raw"
                | "--patch-with-stat"
                | "--full-diff"
                | "--binary"
                | "--check"
                | "--show-signature"
                | "--notes"
                | "--show-notes"
                | "--log-size"
                | "-c"
                | "--cc"
                | "-z"
                | "--null"
                | "--walk-reflogs"
        ) || name.starts_with("--dirstat")
            || name.starts_with("-U")
            || name.starts_with("-L")
            || name.starts_with("-p") && !name.starts_with("--")
            || name == "-g"
        {
            return Err(format!(
                "incompatible option `{argument}`; use a one-line `git log --oneline` or `--format` command"
            ));
        }
        if argument == "--oneline" {
            one_line = true;
        }
        if matches!(name, "--format" | "--pretty") {
            let format = if let Some((_, value)) = argument.split_once('=') {
                value
            } else {
                arguments.next().map_or("", String::as_str)
            };
            validate_log_format(format)?;
            one_line = true;
        }
    }
    if !one_line {
        return Err("multiline default format is incompatible; add `--oneline` or a one-line `--format` to `set log git log <options>`".into());
    }
    Ok(())
}

fn validate_log_format(format: &str) -> Result<(), String> {
    let format = format
        .strip_prefix("format:")
        .or_else(|| format.strip_prefix("tformat:"))
        .unwrap_or(format);
    let checked = format
        .replace("%%", "")
        .replace("% ", "%")
        .replace("%-", "%");
    let lower = checked.to_lowercase();
    if matches!(
        format,
        "short" | "medium" | "full" | "fuller" | "email" | "mboxrd" | "raw"
    ) || ["%n", "%b", "%B", "%N", "%GG", "%+", "%w("]
        .iter()
        .any(|token| checked.contains(token))
        || lower.contains("%x0a")
        || lower.contains("%x0d")
        || lower.contains("%x00")
        || format.contains(['\n', '\r'])
    {
        return Err(format!(
            "incompatible format `{format}`; use `--oneline` or a one-line format such as `--format=%h %s`"
        ));
    }
    Ok(())
}

fn without_optional_separator(input: &[String]) -> Vec<String> {
    let mut output = input.to_vec();
    if output.get(1).map(String::as_str) == Some("=") {
        output.remove(1);
    }
    output
}

fn default_path() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".config/gitlsd/config"))
}

fn quote_argument(argument: &str) -> String {
    format!(
        "\"{}\"",
        argument.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

fn format_arguments(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| quote_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut token_started = false;
    for character in line.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            token_started = true;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            escaped = true;
            token_started = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                token_started = true;
            }
            '#' => break,
            value if value.is_whitespace() => {
                if token_started {
                    tokens.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            _ => {
                current.push(character);
                token_started = true;
            }
        }
    }
    if escaped {
        return Err("trailing escape".into());
    }
    if quote.is_some() {
        return Err("unterminated quote".into());
    }
    if token_started {
        tokens.push(current);
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    #[test]
    fn presentation_settings_preserve_empty_labels_unicode_and_delimiters() {
        let config = Config::parse(
            "set diff-filter-file-modified-label = \"\"\nset diff-filter-file-added-label = \"新增：\"\nset diff-filter-hunk-label = \"区块 \"\nset diff-filter-decoration-chars = \"◆┃\"\nset diff-filter-line-separators = \" :: \" \" → \"\n",
            Path::new("presentation.conf"),
        ).unwrap();
        assert_eq!(
            config.diff_presentation.file_modified_label.as_deref(),
            Some("")
        );
        assert_eq!(
            config.diff_presentation.file_added_label.as_deref(),
            Some("新增：")
        );
        assert!(config.diff_presentation.file_removed_label.is_none());
        let parsed = Config::parse(&config.file_contents(), Path::new("roundtrip.conf")).unwrap();
        assert_eq!(parsed.diff_presentation, config.diff_presentation);
        assert!(
            config
                .help_lines()
                .contains(&"setting.diff-filter-file-modified-label=\"\"".into())
        );
        assert_eq!(
            Config::default().diff_presentation,
            DiffPresentation::default()
        );
    }

    #[test]
    fn malformed_presentation_settings_are_rejected() {
        for setting in [
            "file-added-label",
            "file-modified-label a b",
            "file-removed-label a b",
            "file-renamed-label",
            "file-copied-label",
            "hunk-label",
            "decoration-chars a b",
            "line-separators",
            "line-separators a",
            "line-separators a b c",
            "line-separators \"\" b",
            "line-separators a a",
            "hunk-label \"a\tb\"",
            "decoration-chars \"a\x1bb\"",
            "file-added-label \"a\rb\"",
            "unknown x",
        ] {
            assert!(
                Config::parse(
                    &format!("set diff-filter-{setting}\n"),
                    Path::new("bad.conf")
                )
                .is_err(),
                "{setting}"
            );
        }
    }

    #[test]
    fn chunk_defaults_and_explicit_file_overrides() {
        let default = Config::default();
        for (key, action) in [
            (Key::ShiftDown, NavigationAction::NextChunk),
            (Key::ShiftUp, NavigationAction::PreviousChunk),
            (Key::Char('}'), NavigationAction::NextFile),
            (Key::Char('{'), NavigationAction::PreviousFile),
        ] {
            assert_eq!(default.action_for(&key), Some(Action::Navigation(action)));
        }
        let config = Config::parse("bind shift-down next-file\nbind shift-up previous-file\nbind x next-chunk\nbind y previous-chunk\n", Path::new("chunks.conf")).unwrap();
        assert_eq!(
            config.action_for(&Key::ShiftDown),
            Some(Action::Navigation(NavigationAction::NextFile))
        );
        assert_eq!(
            config.action_for(&Key::ShiftUp),
            Some(Action::Navigation(NavigationAction::PreviousFile))
        );
        assert_eq!(
            config.action_for(&Key::Char('x')),
            Some(Action::Navigation(NavigationAction::NextChunk))
        );
        assert_eq!(
            config.action_for(&Key::Char('y')),
            Some(Action::Navigation(NavigationAction::PreviousChunk))
        );
        let parsed = Config::parse(&config.file_contents(), Path::new("roundtrip.conf")).unwrap();
        assert_eq!(parsed.bindings, config.bindings);
        assert!(config.help_lines().contains(&"binding.x=next-chunk".into()));
    }

    #[test]
    fn refresh_and_revert_have_distinct_defaults_and_refresh_can_be_rebound() {
        let config = Config::default();
        assert_eq!(
            config.action_for(&Key::Char('r')),
            Some(Action::Global(GlobalAction::Refresh))
        );
        assert_eq!(
            config.action_for(&Key::Char('R')),
            Some(Action::Status(StatusAction::Revert))
        );
        let config = Config::parse("bind x refresh", Path::new("refresh.conf")).unwrap();
        assert_eq!(
            config.action_for(&Key::Char('x')),
            Some(Action::Global(GlobalAction::Refresh))
        );
        assert!(config.help_lines().contains(&"binding.r=refresh".into()));
        assert!(
            config
                .help_lines()
                .contains(&"binding.R=status-revert".into())
        );
    }

    #[test]
    fn split_ratios_parse_independently_round_trip_and_appear_in_help() {
        let defaults = Config::default();
        for setting in ["log-split-ratio", "show-split-ratio", "status-split-ratio"] {
            for ratio in ["1:2", "3:1", "65535:65535"] {
                let config =
                    Config::parse(&format!("set {setting} = {ratio}"), Path::new("ratio.conf"))
                        .unwrap();
                let expected = ratio
                    .split_once(':')
                    .map(|(a, b)| (a.parse::<u16>().unwrap(), b.parse::<u16>().unwrap()))
                    .unwrap();
                assert_eq!(
                    config.log_split_ratio,
                    if setting == "log-split-ratio" {
                        expected
                    } else {
                        defaults.log_split_ratio
                    }
                );
                assert_eq!(
                    config.show_split_ratio,
                    if setting == "show-split-ratio" {
                        expected
                    } else {
                        defaults.show_split_ratio
                    }
                );
                assert_eq!(
                    config.status_split_ratio,
                    if setting == "status-split-ratio" {
                        expected
                    } else {
                        defaults.status_split_ratio
                    }
                );
                let parsed =
                    Config::parse(&config.file_contents(), Path::new("roundtrip.conf")).unwrap();
                assert_eq!(parsed.log_split_ratio, config.log_split_ratio);
                assert_eq!(parsed.show_split_ratio, config.show_split_ratio);
                assert_eq!(parsed.status_split_ratio, config.status_split_ratio);
                assert!(
                    config
                        .help_lines()
                        .contains(&format!("setting.{setting}={ratio}"))
                );
            }
            for ratio in [
                "",
                "1",
                "0:1",
                "1:0",
                "-1:2",
                "1:2:3",
                "1:2 extra",
                "65536:1",
                "1.5:2",
            ] {
                let error = Config::parse(
                    &format!("# comment\nset {setting} = {ratio}"),
                    Path::new("ratio.conf"),
                )
                .unwrap_err()
                .to_string();
                assert!(error.starts_with("ratio.conf:2:"), "{error}");
                assert!(error.contains("two positive integers"), "{error}");
            }
        }
    }

    #[test]
    fn default_config_file_round_trips() {
        let default = Config::default();
        let parsed = Config::parse(&default.file_contents(), Path::new("default.conf")).unwrap();

        assert_eq!(parsed.log_command, default.log_command);
        assert_eq!(parsed.preview_command, default.preview_command);
        assert_eq!(parsed.show_commit_command, default.show_commit_command);
        assert_eq!(parsed.show_command, default.show_command);
        assert_eq!(parsed.status_diff_command, default.status_diff_command);
        assert_eq!(parsed.diff_filter, default.diff_filter);
        assert_eq!(parsed.editor_command, default.editor_command);
        assert_eq!(parsed.batch_size, default.batch_size);
        assert_eq!(parsed.log_split_ratio, (1, 1));
        assert_eq!(parsed.show_split_ratio, (1, 2));
        assert_eq!(parsed.status_split_ratio, (1, 2));
        assert_eq!(parsed.bindings, default.bindings);
    }

    #[test]
    fn delta_config_file_round_trips() {
        let delta = Config::delta();
        let parsed = Config::parse(&delta.file_contents(), Path::new("delta.conf")).unwrap();

        assert_eq!(parsed.preview_command, delta.preview_command);
        assert_eq!(parsed.diff_filter, delta.diff_filter);
        assert_eq!(parsed.diff_presentation, delta.diff_presentation);
        assert_eq!(parsed.editor_command, delta.editor_command);
        assert_eq!(parsed.bindings, delta.bindings);
    }

    #[test]
    fn editor_defaults_to_micro_and_accepts_vscode_placeholders() {
        let default = Config::default();
        assert_eq!(default.editor_command, ["micro", "+line", "file"]);
        assert_eq!(
            default.action_for(&Key::Char('e')),
            Some(Action::Global(GlobalAction::OpenEditor))
        );

        let config = Config::parse(
            "set editor = code -g --goto file:line\nbind v open-editor\n",
            Path::new("editor.conf"),
        )
        .unwrap();
        assert_eq!(config.editor_command, ["code", "-g", "--goto", "file:line"]);
        assert_eq!(
            config.action_for(&Key::Char('v')),
            Some(Action::Global(GlobalAction::OpenEditor))
        );
        assert!(
            config
                .help_lines()
                .contains(&"setting.editor=\"code\" \"-g\" \"--goto\" \"file:line\"".into())
        );
    }

    #[test]
    fn editor_rejects_an_empty_command() {
        let error = Config::parse("set editor =\n", Path::new("editor.conf"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("editor requires a nonempty executable"));
        let error = Config::parse("set editor = '' file line\n", Path::new("editor.conf"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("editor requires a nonempty executable"));
        let error = Config::parse("set editor = vim\n", Path::new("editor.conf"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("requires both file and line placeholders"));
    }

    #[test]
    fn optional_diff_filter_parses_disables_and_round_trips() {
        let path = Path::new("filter.conf");
        assert!(Config::default().diff_filter.is_none());
        assert!(
            Config::default()
                .help_lines()
                .contains(&"setting.diff-filter=".into())
        );
        let config = Config::parse(
            r##"set diff-filter = "custom filter" "quoted argument" "" "#literal""##,
            path,
        )
        .unwrap();
        let arguments = config.diff_filter.as_ref().unwrap();
        assert_eq!(
            arguments,
            &["custom filter", "quoted argument", "", "#literal"]
        );
        let help = config
            .help_lines()
            .into_iter()
            .find(|line| line.starts_with("setting.diff-filter="))
            .unwrap();
        let value = help.strip_prefix("setting.diff-filter=").unwrap();
        assert_eq!(
            Config::parse(&format!("set diff-filter = {value}"), path)
                .unwrap()
                .diff_filter,
            config.diff_filter
        );
        assert!(
            Config::parse("set diff-filter = cat\nset diff-filter =", path)
                .unwrap()
                .diff_filter
                .is_none()
        );
        for malformed in [
            "set diff-filter = ''",
            "set diff-filter = 'unterminated",
            "set diff-filter = cat \0",
        ] {
            let error = Config::parse(malformed, path).unwrap_err().to_string();
            assert!(error.starts_with("filter.conf:1:"), "{error}");
        }
    }
    use super::*;

    #[test]
    fn parses_settings_bindings_quotes_and_comments() {
        let config = Config::parse(
            "set log = git log --oneline --all --author 'Grace Hopper' '' = # comment\nset batch-size 7\nbind x move-down\nbind = quit\nbind semicolon = help",
            Path::new("sample.conf"),
        )
        .unwrap();

        assert_eq!(
            config.log_command,
            [
                "git",
                "log",
                "--oneline",
                "--all",
                "--author",
                "Grace Hopper",
                "",
                "="
            ]
        );
        assert_eq!(config.batch_size, 7);
        assert_eq!(
            config.action_for(&Key::Char('x')),
            Some(Action::Navigation(NavigationAction::MoveDown))
        );
        assert_eq!(
            config.action_for(&Key::Char('=')),
            Some(Action::Global(GlobalAction::Quit))
        );
        assert_eq!(
            config.action_for(&Key::Char(';')),
            Some(Action::Global(GlobalAction::Help))
        );
        assert_eq!(
            config.help_lines()[0],
            "setting.log=\"git\" \"log\" \"--oneline\" \"--all\" \"--author\" \"Grace Hopper\" \"\" \"=\""
        );
    }

    #[test]
    fn parses_show_commands_and_action_with_reversible_help() {
        let config = Config::parse(
            "set show-commit = git show --format='%H' --no-patch\nset show git show --patch --format=\nbind x show-mode\n",
            Path::new("sample.conf"),
        )
        .unwrap();

        assert_eq!(
            config.show_commit_command,
            ["git", "show", "--format=%H", "--no-patch"]
        );
        assert_eq!(config.show_command, ["git", "show", "--patch", "--format="]);
        assert_eq!(
            config.action_for(&Key::Char('d')),
            Some(Action::Show(ShowAction::Open))
        );
        assert_eq!(
            config.action_for(&Key::Char('x')),
            Some(Action::Show(ShowAction::Open))
        );
        assert!(config.help_lines().contains(
            &"setting.show-commit=\"git\" \"show\" \"--format=%H\" \"--no-patch\"".into()
        ));
        assert!(
            config
                .help_lines()
                .contains(&"setting.show=\"git\" \"show\" \"--patch\" \"--format=\"".into())
        );
    }

    #[test]
    fn parses_status_diff_and_status_actions() {
        let config = Config::parse(
            "set status-diff = git diff --stat\nbind tab status-switch-group\nbind x status-toggle-stage\n",
            Path::new("sample.conf"),
        )
        .unwrap();
        assert_eq!(config.status_diff_command, ["git", "diff", "--stat"]);
        assert_eq!(
            config.action_for(&Key::Tab),
            Some(Action::Status(StatusAction::SwitchGroup))
        );
        assert_eq!(
            config.action_for(&Key::Char('x')),
            Some(Action::Status(StatusAction::ToggleStage))
        );
        assert!(
            config
                .help_lines()
                .contains(&"setting.status-diff=\"git\" \"diff\" \"--stat\"".into())
        );
    }

    #[test]
    fn horizontal_bindings_are_available_by_default_and_configurable() {
        let config = Config::parse(
            "bind x scroll-right\nbind y scroll-left\n",
            Path::new("sample.conf"),
        )
        .unwrap();
        assert_eq!(
            config.action_for(&Key::Right),
            Some(Action::Navigation(NavigationAction::ScrollRight))
        );
        assert_eq!(
            config.action_for(&Key::Left),
            Some(Action::Navigation(NavigationAction::ScrollLeft))
        );
        assert_eq!(
            config.action_for(&Key::Home),
            Some(Action::Navigation(NavigationAction::ScrollStart))
        );
        assert_eq!(
            config.action_for(&Key::End),
            Some(Action::Navigation(NavigationAction::ScrollEnd))
        );
        assert_eq!(
            config.action_for(&Key::Char('x')),
            Some(Action::Navigation(NavigationAction::ScrollRight))
        );
        assert_eq!(
            config.action_for(&Key::Char('y')),
            Some(Action::Navigation(NavigationAction::ScrollLeft))
        );
        assert!(
            config
                .help_lines()
                .contains(&"binding.x=scroll-right".into())
        );
        assert!(
            config
                .help_lines()
                .contains(&"binding.right=scroll-right".into())
        );
    }

    #[test]
    fn grouped_actions_keep_the_configured_action_names() {
        let names = [
            "move-down",
            "move-up",
            "next-chunk",
            "previous-chunk",
            "next-file",
            "previous-file",
            "page-down",
            "page-up",
            "scroll-start",
            "scroll-end",
            "scroll-right",
            "scroll-left",
            "scroll-right-fast",
            "scroll-left-fast",
            "search",
            "search-next",
            "search-previous",
            "command",
            "help",
            "log-mode",
            "open-editor",
            "toggle-wrap",
            "refresh",
            "back",
            "quit",
            "toggle-preview",
            "show-mode",
            "status-mode",
            "status-switch-group",
            "status-toggle-stage",
            "status-revert",
        ];

        assert_eq!(Action::ALL.len(), names.len());
        for (action, name) in Action::ALL.into_iter().zip(names) {
            assert_eq!(action.name(), name);
            assert_eq!(name.parse::<Action>(), Ok(action));
        }
    }

    #[test]
    fn non_file_default_path_is_reported_instead_of_treated_as_missing() {
        let directory = std::env::temp_dir();
        let error = Config::load_path(&directory, true).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with(&directory.display().to_string())
        );
    }

    #[test]
    fn invalid_directive_reports_file_and_line() {
        let error = Config::parse("set batch-size 0", Path::new("bad.conf")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "bad.conf:1: batch size must be greater than zero"
        );
    }

    #[test]
    fn invalid_preview_command_reports_file_and_line() {
        let error =
            Config::parse("set preview git log --oneline", Path::new("bad.conf")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "bad.conf:1: required form: `set preview git show <options>`"
        );
    }

    #[test]
    fn invalid_show_commands_report_file_and_line() {
        for (setting, message) in [
            (
                "show-commit",
                "required form: `set show-commit git show <options>`",
            ),
            ("show", "required form: `set show git show <options>`"),
        ] {
            let error = Config::parse(
                &format!("set {setting} git log --oneline"),
                Path::new("bad.conf"),
            )
            .unwrap_err();
            assert_eq!(error.to_string(), format!("bad.conf:1: {message}"));
        }
    }
}

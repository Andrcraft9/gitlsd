//! Strict TOML schema, source diagnostics, and conversion to runtime policy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;
use std::path::Path;

use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use toml::Spanned;

use super::{Action, Config, ConfigError, DiffPresentation, Key, validate_log};

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    #[serde(deserialize_with = "deserialize_table")]
    core: CoreFile,
    #[serde(deserialize_with = "deserialize_table")]
    log: LogFile,
    #[serde(deserialize_with = "deserialize_table")]
    status: StatusFile,
    #[serde(deserialize_with = "deserialize_table")]
    diff: DiffFile,
    bindings: BTreeMap<String, Spanned<String>>,
}

// Require map input before handing the table to Serde's struct deserializer.
fn deserialize_table<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct TableVisitor<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for TableVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a TOML table")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(TableVisitor(PhantomData))
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct CoreFile {
    editor: Option<Spanned<Vec<String>>>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct LogFile {
    command: Option<Spanned<Vec<String>>>,
    batch_size: Option<Spanned<usize>>,
    preview_command: Option<Spanned<Vec<String>>>,
    split_ratio: Option<Spanned<Vec<u16>>>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct StatusFile {
    diff_command: Option<Spanned<Vec<String>>>,
    split_ratio: Option<Spanned<Vec<u16>>>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct DiffFile {
    metadata_command: Option<Spanned<Vec<String>>>,
    command: Option<Spanned<Vec<String>>>,
    split_ratio: Option<Spanned<Vec<u16>>>,
    filter_command: Option<Spanned<Vec<String>>>,
    filter_file_added_label: Option<Spanned<String>>,
    filter_file_modified_label: Option<Spanned<String>>,
    filter_file_removed_label: Option<Spanned<String>>,
    filter_file_renamed_label: Option<Spanned<String>>,
    filter_file_copied_label: Option<Spanned<String>>,
    filter_hunk_label: Option<Spanned<String>>,
    filter_decoration_chars: Option<Spanned<String>>,
    filter_line_separators: Option<Spanned<Vec<String>>>,
}

struct Source<'a> {
    path: &'a Path,
    contents: &'a str,
}

impl Source<'_> {
    fn error(&self, span: Option<Range<usize>>, reason: impl Into<String>) -> ConfigError {
        let path = self.path.display();
        let location = if let Some(prefix) = span.and_then(|span| self.contents.get(..span.start)) {
            let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
            let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
            format!("{path}:{line}:{column}")
        } else {
            path.to_string()
        };
        ConfigError::new(location, reason)
    }

    fn validate<T>(
        &self,
        value: Option<Spanned<T>>,
        check: impl FnOnce(&T) -> Result<(), String>,
    ) -> Result<Option<T>, ConfigError> {
        self.convert(value, |value| {
            check(&value)?;
            Ok(value)
        })
    }

    fn convert<T, U>(
        &self,
        value: Option<Spanned<T>>,
        convert: impl FnOnce(T) -> Result<U, String>,
    ) -> Result<Option<U>, ConfigError> {
        value
            .map(|value| {
                let span = value.span();
                convert(value.into_inner()).map_err(|reason| self.error(Some(span), reason))
            })
            .transpose()
    }
}

pub(super) fn parse(contents: &str, path: &Path) -> Result<Config, ConfigError> {
    let source = Source { path, contents };
    let file: ConfigFile = toml::from_str(contents).map_err(|error| {
        let message = error.message();
        let reason = if message.is_empty() {
            "invalid or incomplete TOML"
        } else {
            message
        };
        source.error(error.span(), reason)
    })?;
    file.into_config(&source)
}

impl ConfigFile {
    fn into_config(self, source: &Source<'_>) -> Result<Config, ConfigError> {
        let Self {
            core,
            log,
            status,
            diff,
            bindings,
        } = self;
        let defaults = Config::default();
        let mut config = Config {
            editor_command: source
                .validate(core.editor, |args| validate_editor(args))?
                .unwrap_or(defaults.editor_command),
            log_command: git_command(source, "log.command", "log", log.command)?
                .unwrap_or(defaults.log_command),
            preview_command: git_command(
                source,
                "log.preview-command",
                "show",
                log.preview_command,
            )?
            .unwrap_or(defaults.preview_command),
            batch_size: source
                .validate(log.batch_size, |size| {
                    if *size == 0 {
                        Err("batch size must be greater than zero".into())
                    } else {
                        Ok(())
                    }
                })?
                .unwrap_or(defaults.batch_size),
            log_split_ratio: split_ratio(source, log.split_ratio)?
                .unwrap_or(defaults.log_split_ratio),
            status_diff_command: git_command(
                source,
                "status.diff-command",
                "diff",
                status.diff_command,
            )?
            .unwrap_or(defaults.status_diff_command),
            status_split_ratio: split_ratio(source, status.split_ratio)?
                .unwrap_or(defaults.status_split_ratio),
            source: Some(source.path.to_path_buf()),
            ..defaults
        };
        diff.apply(source, &mut config)?;
        apply_bindings(source, bindings, &mut config.bindings)?;
        Ok(config)
    }
}

impl DiffFile {
    fn apply(self, source: &Source<'_>, config: &mut Config) -> Result<(), ConfigError> {
        if let Some(command) = git_command(
            source,
            "diff.metadata-command",
            "show",
            self.metadata_command,
        )? {
            config.show_commit_command = command;
        }
        if let Some(command) = git_command(source, "diff.command", "show", self.command)? {
            config.show_command = command;
        }
        if let Some(ratio) = split_ratio(source, self.split_ratio)? {
            config.show_split_ratio = ratio;
        }
        config.diff_filter = source.validate(self.filter_command, |args| {
            if args.is_empty() || valid_program(args) {
                Ok(())
            } else {
                Err("diff.filter-command requires a nonempty executable and arguments without NUL bytes".into())
            }
        })?.filter(|args| !args.is_empty());

        let label = |value| source.validate(value, |text: &String| validate_header_text(text));
        config.diff_presentation = DiffPresentation {
            file_added_label: label(self.filter_file_added_label)?,
            file_modified_label: label(self.filter_file_modified_label)?,
            file_removed_label: label(self.filter_file_removed_label)?,
            file_renamed_label: label(self.filter_file_renamed_label)?,
            file_copied_label: label(self.filter_file_copied_label)?,
            hunk_label: label(self.filter_hunk_label)?,
            decoration_chars: label(self.filter_decoration_chars)?.unwrap_or_default(),
            line_separators: source.convert(self.filter_line_separators, |parts| {
                let [left, right]: [String; 2] = parts.try_into().map_err(
                    |_| "filter-line-separators requires two nonempty, distinct strings",
                )?;
                if left.is_empty() || right.is_empty() || left == right {
                    return Err(
                        "filter-line-separators requires two nonempty, distinct strings".into(),
                    );
                }
                validate_header_text(&left)?;
                validate_header_text(&right)?;
                Ok([left, right])
            })?,
        };
        Ok(())
    }
}

fn apply_bindings(
    source: &Source<'_>,
    overrides: BTreeMap<String, Spanned<String>>,
    bindings: &mut BTreeMap<Key, Action>,
) -> Result<(), ConfigError> {
    let mut configured_keys = BTreeSet::new();
    for (name, action) in overrides {
        let error = |reason| source.error(Some(action.span()), reason);
        if name.chars().any(char::is_control) {
            return Err(error(
                "binding names cannot contain control characters".into(),
            ));
        }
        let key = name.parse().map_err(error)?;
        if matches!(key, Key::Enter | Key::Backspace) {
            return Err(error(
                "enter and backspace are reserved for text entry".into(),
            ));
        }
        if !configured_keys.insert(key) {
            return Err(error(format!(
                "multiple bindings for key {}",
                key.display()
            )));
        }
        bindings.insert(key, action.get_ref().parse().map_err(error)?);
    }
    Ok(())
}

fn git_command(
    source: &Source<'_>,
    setting: &str,
    subcommand: &str,
    value: Option<Spanned<Vec<String>>>,
) -> Result<Option<Vec<String>>, ConfigError> {
    source.validate(value, |args| {
        if !matches!(args.as_slice(), [git, command, ..] if git == "git" && command == subcommand) {
            return Err(format!(
                "required form: `{setting} = [\"git\", \"{subcommand}\", ...]`"
            ));
        }
        if args.iter().any(|arg| arg.contains('\0')) {
            return Err(format!("`{setting}` arguments cannot contain NUL bytes"));
        }
        if subcommand == "log" {
            validate_log(args)?;
        }
        Ok(())
    })
}

fn split_ratio(
    source: &Source<'_>,
    value: Option<Spanned<Vec<u16>>>,
) -> Result<Option<(u16, u16)>, ConfigError> {
    source.convert(value, |ratio| match ratio.as_slice() {
        [first, second] if *first > 0 && *second > 0 => Ok((*first, *second)),
        _ => Err("split ratio requires two positive integers (for example, [1, 2])".into()),
    })
}

fn valid_program(args: &[String]) -> bool {
    args.first().is_some_and(|program| !program.is_empty())
        && args.iter().all(|arg| !arg.contains('\0'))
}

fn validate_editor(args: &[String]) -> Result<(), String> {
    if !valid_program(args) {
        return Err("editor requires a nonempty executable and arguments without NUL bytes".into());
    }
    for name in ["file", "line"] {
        if !args.iter().any(|arg| {
            arg == name
                || arg == &format!("+{name}")
                || arg == "file:line"
                || arg.contains(&format!("{{{name}}}"))
        }) {
            return Err("editor requires both file and line placeholders".into());
        }
    }
    Ok(())
}

fn validate_header_text(text: &str) -> Result<(), String> {
    if text.chars().any(char::is_control) {
        Err("diff recognition settings cannot contain control characters".into())
    } else {
        Ok(())
    }
}

pub(super) fn serialize(config: &Config) -> Result<String, toml::ser::Error> {
    // Serialization emits each value without its source span.
    fn setting<T: Clone>(value: &T) -> Spanned<T> {
        Spanned::new(0..0, value.clone())
    }

    let ratio = |(first, second)| Spanned::new(0..0, vec![first, second]);
    let diff = &config.diff_presentation;
    toml::to_string(&ConfigFile {
        core: CoreFile {
            editor: Some(setting(&config.editor_command)),
        },
        log: LogFile {
            command: Some(setting(&config.log_command)),
            batch_size: Some(setting(&config.batch_size)),
            preview_command: Some(setting(&config.preview_command)),
            split_ratio: Some(ratio(config.log_split_ratio)),
        },
        status: StatusFile {
            diff_command: Some(setting(&config.status_diff_command)),
            split_ratio: Some(ratio(config.status_split_ratio)),
        },
        diff: DiffFile {
            metadata_command: Some(setting(&config.show_commit_command)),
            command: Some(setting(&config.show_command)),
            split_ratio: Some(ratio(config.show_split_ratio)),
            filter_command: Some(Spanned::new(
                0..0,
                config.diff_filter.clone().unwrap_or_default(),
            )),
            filter_file_added_label: diff.file_added_label.as_ref().map(setting),
            filter_file_modified_label: diff.file_modified_label.as_ref().map(setting),
            filter_file_removed_label: diff.file_removed_label.as_ref().map(setting),
            filter_file_renamed_label: diff.file_renamed_label.as_ref().map(setting),
            filter_file_copied_label: diff.file_copied_label.as_ref().map(setting),
            filter_hunk_label: diff.hunk_label.as_ref().map(setting),
            filter_decoration_chars: Some(setting(&diff.decoration_chars)),
            filter_line_separators: diff
                .line_separators
                .as_ref()
                .map(|parts| Spanned::new(0..0, parts.to_vec())),
        },
        bindings: config
            .bindings
            .iter()
            .map(|(key, action)| (key.display(), setting(&action.name().to_owned())))
            .collect(),
    })
}

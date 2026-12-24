//! Repository boundary and Git CLI adapter.
//!
//! [`HistorySource`] is the application-facing contract. [`GitHistory`]
//! implements it by executing configured Git commands directly, pairing
//! Git-rendered rows with stable commit IDs, loading cohesive show and status
//! data with comparison-specific status paths, performing file and chunk status
//! mutations, filtering diff presentation
//! through an optional direct subprocess, and sanitizing terminal output afterward.
//! It indexes raw Git and explicitly configured generic file and chunk headers in
//! displayed rows. Recognition and editor line mapping share typed presentation
//! rules; status chunk mutations always use raw Git patches.

use crate::config::DiffPresentation;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitRecord {
    pub id: String,
    /// Git-produced text with only printable characters and safe SGR sequences.
    pub display: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChangedFile {
    /// Git-produced name-status text with only printable characters and safe
    /// SGR sequences.
    pub display: String,
    /// The path on the old side of a rename or copy, when Git reports one.
    pub old_path: Option<PathBuf>,
    /// The path on the new side of a rename or copy, when Git reports one.
    pub new_path: Option<PathBuf>,
}

impl ChangedFile {
    #[must_use]
    pub fn worktree_path(&self) -> Option<&Path> {
        self.new_path.as_deref()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShowData {
    pub metadata: Vec<String>,
    pub files: Vec<ChangedFile>,
    pub diff: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StatusFile {
    /// Git status text sanitized for display.
    pub display: String,
    /// The old-side path for this group's comparison, retained as raw Git bytes.
    pub old_path: Option<Vec<u8>>,
    /// The new-side path for this group's comparison, retained as raw Git bytes.
    pub new_path: Option<Vec<u8>>,
}

impl StatusFile {
    pub fn mutation_paths(&self) -> impl Iterator<Item = &[u8]> {
        self.old_path
            .iter()
            .chain(self.new_path.iter())
            .map(Vec::as_slice)
    }

    fn is_untracked(&self) -> bool {
        self.display.starts_with("?? ")
    }

    #[must_use]
    pub fn worktree_path(&self) -> Option<PathBuf> {
        self.new_path
            .as_deref()
            .map(|path| PathBuf::from(os_string_from_bytes(path)))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StatusData {
    pub staged: Vec<StatusFile>,
    pub unstaged: Vec<StatusFile>,
    pub staged_diff: Vec<String>,
    pub unstaged_diff: Vec<String>,
}

/// File and chunk header locations for one displayed, filtered diff document.
///
/// Direct file lookup retains the first matching header. Reverse lookup is sorted
/// by source position and selects the latest header at or before an offset.
/// Chunk lookup selects text rows strictly before or after an offset, without wrapping.
/// Validated hunk starting lines are retained for editor mapping with the same rules.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PatchIndex {
    file_to_line: Vec<Option<usize>>,
    patch_starts: Vec<(usize, usize)>,
    chunk_starts: Vec<usize>,
    chunk_line_numbers: Vec<(usize, usize)>,
}

impl PatchIndex {
    #[must_use]
    pub fn for_changed_files(
        lines: &[String],
        files: &[ChangedFile],
        presentation: &DiffPresentation,
    ) -> Self {
        Self::build(lines, files, presentation)
    }

    #[must_use]
    pub fn for_status_files(
        lines: &[String],
        files: &[StatusFile],
        presentation: &DiffPresentation,
    ) -> Self {
        let files = files
            .iter()
            .map(|file| ChangedFile {
                display: file.display.clone(),
                old_path: file
                    .old_path
                    .as_deref()
                    .map(|path| PathBuf::from(os_string_from_bytes(path))),
                new_path: file
                    .new_path
                    .as_deref()
                    .map(|path| PathBuf::from(os_string_from_bytes(path))),
            })
            .collect::<Vec<_>>();
        Self::build(lines, &files, presentation)
    }

    #[must_use]
    pub fn offset_for(&self, file_index: usize) -> Option<usize> {
        self.file_to_line.get(file_index).copied().flatten()
    }

    /// Restore a relative row while keeping it within the selected file's patch.
    #[must_use]
    pub fn offset_within_file(
        &self,
        file_index: usize,
        relative_offset: usize,
        line_count: usize,
    ) -> Option<usize> {
        let start = self.offset_for(file_index)?;
        let end = self
            .patch_starts
            .iter()
            .find_map(|(row, _)| (*row > start).then_some(*row))
            .unwrap_or(line_count);
        Some(
            start
                .saturating_add(relative_offset)
                .min(end.saturating_sub(1)),
        )
    }

    #[must_use]
    pub fn file_at(&self, offset: usize) -> Option<usize> {
        let end = self
            .patch_starts
            .partition_point(|(start, _)| *start <= offset);
        end.checked_sub(1)
            .and_then(|index| self.patch_starts.get(index))
            .map(|(_, file_index)| *file_index)
    }

    #[must_use]
    pub fn next_chunk(&self, offset: usize) -> Option<usize> {
        self.chunk_starts
            .get(self.chunk_starts.partition_point(|row| *row <= offset))
            .copied()
    }

    #[must_use]
    pub fn previous_chunk(&self, offset: usize) -> Option<usize> {
        self.chunk_starts
            .partition_point(|row| *row < offset)
            .checked_sub(1)
            .map(|index| self.chunk_starts[index])
    }

    /// The chunk containing the offset, or the first chunk below a file header.
    #[must_use]
    pub fn selected_chunk(&self, offset: usize) -> Option<(usize, usize)> {
        let file = self.file_at(offset)?;
        let chunks = self
            .chunk_starts
            .iter()
            .copied()
            .filter(|row| self.file_at(*row) == Some(file))
            .collect::<Vec<_>>();
        let selected = chunks
            .partition_point(|row| *row <= offset)
            .saturating_sub(1);
        (!chunks.is_empty()).then_some((selected, chunks.len()))
    }

    fn build(lines: &[String], files: &[ChangedFile], presentation: &DiffPresentation) -> Self {
        let mut file_lookup = HashMap::<String, Vec<usize>>::new();
        for (file_index, file) in files.iter().enumerate() {
            for path in file.old_path.iter().chain(file.new_path.iter()) {
                file_lookup
                    .entry(display_path(path))
                    .or_default()
                    .push(file_index);
            }
        }
        let plain = lines
            .iter()
            .map(|line| safe_text(line, false))
            .collect::<Vec<_>>();
        let mut index = Self {
            file_to_line: vec![None; files.len()],
            patch_starts: Vec::new(),
            chunk_starts: Vec::new(),
            chunk_line_numbers: Vec::new(),
        };
        for (line_index, line) in plain.iter().enumerate() {
            let git_chunk = is_git_chunk_header(line);
            let file_indices = if git_chunk {
                Vec::new()
            } else {
                git_file_header_indices(line, files, &file_lookup).unwrap_or_else(|| {
                    filtered_file_header_indices(&plain, line_index, files, presentation)
                })
            };
            if file_indices.is_empty()
                && !line.starts_with("diff --git ")
                && (git_chunk || filtered_chunk_header(&plain, line_index, files, presentation))
            {
                index.chunk_starts.push(line_index);
                let start = hunk_new_start(line).or_else(|| {
                    header_variants(line, presentation)
                        .into_iter()
                        .find_map(|text| {
                            let text = text
                                .strip_prefix(presentation.hunk_label.as_deref()?)?
                                .trim();
                            hunk_new_start(text).or_else(|| numbered_location(text, files))
                        })
                });
                if let Some(start) = start {
                    index.chunk_line_numbers.push((line_index, start));
                }
            }
            let mut file_indices = file_indices;
            file_indices.sort_unstable();
            file_indices.dedup();
            for file_index in file_indices {
                index.file_to_line[file_index].get_or_insert(line_index);
                index.patch_starts.push((line_index, file_index));
            }
        }
        index.chunk_starts.sort_unstable();
        index.chunk_starts.dedup();
        index.patch_starts.sort_by_key(|(start, _)| *start);
        index
    }
}

// Raw Git syntax is recognized independently of presentation configuration.
fn is_decoration(line: &str, presentation: &DiffPresentation) -> bool {
    let line = line.trim();
    !line.is_empty()
        && !presentation.decoration_chars.is_empty()
        && line
            .chars()
            .all(|c| presentation.decoration_chars.contains(c))
}

fn header_boundary(lines: &[String], row: usize, presentation: &DiffPresentation) -> bool {
    row == 0 || lines[row - 1].trim().is_empty() || is_decoration(&lines[row - 1], presentation)
}

/// Try the intact text first, preserving filenames that contain border characters.
/// Borders are stripped only if the resulting text satisfies a recognition rule.
fn header_variants<'a>(line: &'a str, presentation: &DiffPresentation) -> Vec<&'a str> {
    let text = line.trim();
    let border = |c: char| c.is_whitespace() || presentation.decoration_chars.contains(c);
    let mut starts = vec![0];
    for (index, c) in text.char_indices().take_while(|(_, c)| border(*c)) {
        starts.push(index + c.len_utf8());
    }
    let mut ends = vec![text.len()];
    for (index, _) in text.char_indices().rev().take_while(|(_, c)| border(*c)) {
        ends.push(index);
    }
    starts
        .into_iter()
        .flat_map(|start| {
            ends.iter()
                .copied()
                .filter(move |end| start < *end)
                .map(move |end| &text[start..end])
        })
        .collect()
}

fn numbered_location(text: &str, files: &[ChangedFile]) -> Option<usize> {
    fn number(text: &str) -> Option<usize> {
        let (number, rest) = text.split_once(':')?;
        if number.is_empty()
            || !number.bytes().all(|c| c.is_ascii_digit())
            || (!rest.is_empty() && !rest.starts_with(char::is_whitespace))
        {
            return None;
        }
        number.parse::<usize>().ok().map(|number| number.max(1))
    }
    number(text).or_else(|| {
        files
            .iter()
            .flat_map(|file| file.old_path.iter().chain(file.new_path.iter()))
            .find_map(|path| number(text.strip_prefix(&format!("{}:", display_path(path)))?))
    })
}

fn filtered_chunk_header(
    lines: &[String],
    row: usize,
    files: &[ChangedFile],
    presentation: &DiffPresentation,
) -> bool {
    let Some(label) = &presentation.hunk_label else {
        return false;
    };
    if !header_boundary(lines, row, presentation)
        || numbered_columns(&lines[row], presentation).is_some()
        || lines[row].starts_with(char::is_whitespace)
        || is_decoration(&lines[row], presentation)
    {
        return false;
    }
    header_variants(&lines[row], presentation)
        .iter()
        .any(|text| {
            text.strip_prefix(label).is_some_and(|rest| {
                !label.is_empty()
                    || is_git_chunk_header(rest.trim())
                    || numbered_location(rest.trim(), files).is_some()
            })
        })
}

fn is_git_chunk_header(line: &str) -> bool {
    let count = line.bytes().take_while(|c| *c == b'@').count();
    if count < 2 {
        return false;
    }
    let mut fields = line[count..].split_whitespace();
    for _ in 0..count - 1 {
        if !fields.next().is_some_and(|field| is_hunk_range(field, '-')) {
            return false;
        }
    }
    fields.next().is_some_and(|field| is_hunk_range(field, '+'))
        && fields
            .next()
            .is_some_and(|field| field.len() == count && field.bytes().all(|c| c == b'@'))
}

fn is_hunk_range(field: &str, sign: char) -> bool {
    let Some(range) = field.strip_prefix(sign) else {
        return false;
    };
    let mut parts = range.split(',');
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit());
    numeric(parts.next().unwrap_or_default())
        && parts.next().is_none_or(numeric)
        && parts.next().is_none()
}

/// A recognized Git file-header prefix owns the row, even if no paths match.
fn git_file_header_indices(
    line: &str,
    files: &[ChangedFile],
    file_lookup: &HashMap<String, Vec<usize>>,
) -> Option<Vec<usize>> {
    let rest = line.strip_prefix("diff --git ")?;
    Some(
        diff_header_paths(rest)
            .into_iter()
            .flat_map(|(old_path, new_path)| {
                matching_file_indices(files, file_lookup, &[&old_path, &new_path], |file| {
                    diff_header_matches_file(file, &old_path, &new_path)
                })
            })
            .collect(),
    )
}

fn filtered_file_header_indices(
    lines: &[String],
    row: usize,
    files: &[ChangedFile],
    presentation: &DiffPresentation,
) -> Vec<usize> {
    if !header_boundary(lines, row, presentation)
        || numbered_columns(&lines[row], presentation).is_some()
    {
        return Vec::new();
    }
    let variants = if is_decoration(&lines[row], presentation) {
        // An exact known path may consist entirely of decoration characters.
        vec![lines[row].trim()]
    } else {
        header_variants(&lines[row], presentation)
    };
    // Prefer exact intact paths over interpretations with stripped borders.
    for text in variants {
        let matches = files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| {
                filtered_header_matches_file(text, file, presentation).then_some(index)
            })
            .collect::<Vec<_>>();
        if !matches.is_empty() {
            return matches;
        }
    }
    Vec::new()
}

fn filtered_header_matches_file(
    text: &str,
    file: &ChangedFile,
    presentation: &DiffPresentation,
) -> bool {
    let old = file.old_path.as_deref().map(display_path);
    let new = file.new_path.as_deref().map(display_path);
    let (label, renamed) = match (&old, &new) {
        (Some(old), Some(new)) if old != new => {
            let status = safe_text(&file.display, false);
            let copied = status
                .split_whitespace()
                .next()
                .is_some_and(|status| status.contains('C'));
            (
                if copied {
                    &presentation.file_copied_label
                } else {
                    &presentation.file_renamed_label
                },
                true,
            )
        }
        (Some(_), None) => (&presentation.file_removed_label, false),
        (None, Some(_)) => (&presentation.file_added_label, false),
        (Some(_), Some(_)) => (&presentation.file_modified_label, false),
        _ => return false,
    };
    let Some(paths) = label
        .as_ref()
        .and_then(|label| text.strip_prefix(label))
        .map(str::trim)
    else {
        return false;
    };
    if renamed {
        paths
            .strip_prefix(old.as_deref().unwrap())
            .and_then(|rest| rest.strip_suffix(new.as_deref().unwrap()))
            .is_some_and(|middle| !middle.is_empty())
    } else {
        Some(paths) == new.as_deref().or(old.as_deref())
    }
}

fn matching_file_indices(
    files: &[ChangedFile],
    file_lookup: &HashMap<String, Vec<usize>>,
    header_paths: &[&str],
    matches: impl Fn(&ChangedFile) -> bool,
) -> Vec<usize> {
    let mut candidates = HashSet::new();
    for path in header_paths {
        for variant in path_variants(path) {
            if let Some(indices) = file_lookup.get(variant) {
                candidates.extend(indices);
            }
        }
    }
    let mut candidates = candidates.into_iter().collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates.extend(0..files.len());
    }
    candidates
        .into_iter()
        .filter(|index| matches(&files[*index]))
        .collect()
}

fn path_variants(path: &str) -> impl Iterator<Item = &str> {
    let stripped = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path);
    std::iter::once(path).chain(
        std::iter::once(stripped).chain(
            stripped
                .char_indices()
                .filter(|(_, character)| *character == '/')
                .map(|(index, _)| &stripped[index + 1..]),
        ),
    )
}

pub trait HistorySource {
    /// Load a page of history with stable commit identities.
    ///
    /// # Errors
    ///
    /// Returns an error if Git fails, the repository is unborn, or display rows cannot be paired with IDs.
    fn load(&mut self, offset: usize, limit: usize) -> Result<Vec<CommitRecord>, GitError>;

    /// Load the preview for a commit.
    ///
    /// # Errors
    ///
    /// Returns an error if the Git command or presentation filter fails.
    fn load_preview(&mut self, _id: &str) -> Result<Vec<String>, GitError> {
        Ok(Vec::new())
    }

    /// Load commit metadata, changed files, and the complete diff.
    ///
    /// # Errors
    ///
    /// Returns an error if Git, file-list parsing, or the presentation filter fails.
    fn load_show(&mut self, _id: &str) -> Result<ShowData, GitError> {
        Ok(ShowData::default())
    }

    /// Load staged and unstaged files and their diffs.
    ///
    /// # Errors
    ///
    /// Returns an error if repository discovery, Git, status parsing, or the presentation filter fails.
    fn load_status(&mut self) -> Result<StatusData, GitError> {
        Ok(StatusData::default())
    }

    /// Stage or unstage a whole file.
    ///
    /// # Errors
    ///
    /// Returns an error if the mutation is unsupported or Git cannot update the index.
    fn toggle_stage(&mut self, _staged: bool, _file: &StatusFile) -> Result<(), GitError> {
        Err(GitError::Status {
            stage: "mutation".into(),
            reason: "status mutations are unavailable".into(),
        })
    }

    /// Revert a whole file in the selected status group.
    ///
    /// # Errors
    ///
    /// Returns an error if the mutation is unsupported or Git cannot revert the file.
    fn revert_file(&mut self, _staged: bool, _file: &StatusFile) -> Result<(), GitError> {
        Err(GitError::Status {
            stage: "mutation".into(),
            reason: "status mutations are unavailable".into(),
        })
    }

    /// Stage, unstage, or revert a selected raw diff chunk.
    ///
    /// # Errors
    ///
    /// Returns an error if unsupported, the chunk cannot be matched safely, or Git cannot apply it.
    fn mutate_chunk(
        &mut self,
        _staged: bool,
        _revert: bool,
        _file: &StatusFile,
        _chunk: usize,
        _chunk_count: usize,
    ) -> Result<(), GitError> {
        Err(GitError::Status {
            stage: "chunk mutation".into(),
            reason: "chunk mutations are unavailable".into(),
        })
    }

    /// Resolve the repository root used for editor requests and mutations.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory cannot be determined or is not in a repository.
    fn repository_root(&mut self) -> Result<PathBuf, GitError> {
        current_directory()
    }
}

#[derive(Debug)]
pub struct GitHistory {
    directory: PathBuf,
    command: Vec<String>,
    preview_command: Vec<String>,
    show_commit_command: Vec<String>,
    show_command: Vec<String>,
    status_diff_command: Vec<String>,
    diff_filter: Option<Vec<String>>,
}

impl GitHistory {
    pub fn new(
        directory: impl Into<PathBuf>,
        command: Vec<String>,
        preview_command: Vec<String>,
        show_commit_command: Vec<String>,
        show_command: Vec<String>,
        status_diff_command: Vec<String>,
        diff_filter: Option<Vec<String>>,
    ) -> Self {
        Self {
            directory: directory.into(),
            command,
            preview_command,
            show_commit_command,
            show_command,
            status_diff_command,
            diff_filter,
        }
    }

    /// Scope the configured log command to commits reachable from `branch`.
    ///
    /// Git revisions belong before a configured `--` pathspec separator.
    #[must_use]
    pub fn with_branch(mut self, branch: Option<&str>) -> Self {
        if let Some(branch) = branch {
            insert_log_revision(&mut self.command, branch);
        }
        self
    }

    /// Write stdin while independent readers drain both output pipes.
    /// Always join the writer and reap the child, including on I/O failures.
    fn presentation(&self, input: Vec<u8>, operation: &str) -> Result<Vec<String>, GitError> {
        let output = self.filter_diff(input, operation)?;
        Ok(String::from_utf8_lossy(&output)
            .lines()
            .map(|line| safe_text(line, true))
            .collect())
    }

    fn filter_diff(&self, input: Vec<u8>, operation: &str) -> Result<Vec<u8>, GitError> {
        let output = if input.is_empty() {
            input
        } else if let Some(command) = &self.diff_filter {
            let Some((executable, arguments)) = command.split_first() else {
                return Err(GitError::Filter {
                    operation: operation.into(),
                    command: String::new(),
                    reason: "filter command is empty".into(),
                });
            };
            let failure = |reason: String| GitError::Filter {
                operation: operation.into(),
                command: safe_text(executable, false),
                reason: error_text(&reason),
            };
            let mut child = Command::new(executable)
                .args(arguments)
                .current_dir(&self.directory)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|error| failure(format!("could not launch: {error}")))?;
            let mut stdin = child.stdin.take().expect("piped stdin");
            let writer = thread::Builder::new().spawn(move || stdin.write_all(&input));
            let writer = match writer {
                Ok(writer) => writer,
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(failure(format!("could not start stdin writer: {error}")));
                }
            };
            let mut stdout = child.stdout.take().expect("piped stdout");
            let mut stderr = child.stderr.take().expect("piped stderr");
            let collected = thread::scope(|scope| {
                let (sender, receiver) = std::sync::mpsc::channel();
                let mut read_error = None;
                for (is_stdout, pipe) in [
                    (true, &mut stdout as &mut (dyn Read + Send)),
                    (false, &mut stderr as &mut (dyn Read + Send)),
                ] {
                    let sender = sender.clone();
                    let reader = thread::Builder::new().spawn_scoped(scope, move || {
                        let mut bytes = Vec::new();
                        let result = pipe.read_to_end(&mut bytes).map(|_| bytes);
                        let _ = sender.send((is_stdout, result));
                    });
                    if let Err(error) = reader {
                        let _ = child.kill();
                        read_error = Some(error);
                        break;
                    }
                }
                drop(sender);
                let mut output = Vec::new();
                let mut errors = Vec::new();
                for (is_stdout, result) in receiver {
                    match result {
                        Ok(bytes) if is_stdout => output = bytes,
                        Ok(bytes) => errors = bytes,
                        Err(error) => {
                            let _ = child.kill();
                            read_error = Some(error);
                        }
                    }
                }
                (output, errors, read_error)
            });
            let status = child.wait();
            let written = writer.join();
            let (output, stderr, read_error) = collected;
            let status =
                status.map_err(|error| failure(format!("could not reap filter: {error}")))?;
            if let Some(error) = read_error {
                return Err(failure(format!("could not collect output: {error}")));
            }
            if !status.success() {
                return Err(failure(format!(
                    "exit {}: {}",
                    status
                        .code()
                        .map_or_else(|| "signal".into(), |code| code.to_string()),
                    if stderr.is_empty() {
                        "no error output".into()
                    } else {
                        String::from_utf8_lossy(&stderr).trim().to_owned()
                    }
                )));
            }
            written
                .map_err(|_| failure("stdin writer panicked".into()))?
                .map_err(|error| failure(format!("could not write stdin: {error}")))?;
            output
        } else {
            input
        };
        Ok(output)
    }

    fn run(&self, arguments: &[String]) -> Result<Vec<u8>, GitError> {
        let output = Command::new("git")
            .arg("--no-pager")
            .args(arguments)
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .current_dir(&self.directory)
            .output()
            .map_err(|error| GitError::Launch {
                directory: self.directory.clone(),
                reason: error.to_string(),
            })?;
        if !output.status.success() {
            return Err(GitError::Process {
                status: output.status.code(),
                stderr: error_text(&String::from_utf8_lossy(&output.stderr)),
            });
        }
        Ok(output.stdout)
    }

    fn run_show(&self, stage: &str, arguments: &[String]) -> Result<Vec<u8>, GitError> {
        let output = Command::new("git")
            .arg("--no-pager")
            .args(arguments)
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .current_dir(&self.directory)
            .output()
            .map_err(|error| GitError::Show {
                stage: stage.into(),
                reason: format!("could not run Git: {error}"),
            })?;
        if !output.status.success() {
            return Err(GitError::Show {
                stage: stage.into(),
                reason: format!(
                    "exit {}: {}",
                    output
                        .status
                        .code()
                        .map_or_else(|| "signal".into(), |code| code.to_string()),
                    error_text(&String::from_utf8_lossy(&output.stderr))
                ),
            });
        }
        Ok(output.stdout)
    }

    fn outside_repository(&self) -> bool {
        Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .env("LC_ALL", "C")
            .current_dir(&self.directory)
            .output()
            .is_ok_and(|output| {
                !output.status.success()
                    && output.stderr.starts_with(b"fatal: not a git repository (")
            })
    }

    fn repository_root(&self) -> Result<PathBuf, GitError> {
        let output = Command::new("git")
            .arg("rev-parse")
            .arg("--show-toplevel")
            .env("LC_ALL", "C")
            .current_dir(&self.directory)
            .output()
            .map_err(|error| GitError::Status {
                stage: "repository root".into(),
                reason: format!("could not run Git: {error}"),
            })?;
        if !output.status.success() {
            return Err(GitError::Status {
                stage: "repository root".into(),
                reason: format!(
                    "exit {}: {}",
                    output
                        .status
                        .code()
                        .map_or_else(|| "signal".into(), |code| code.to_string()),
                    error_text(&String::from_utf8_lossy(&output.stderr))
                ),
            });
        }
        let root = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
        Ok(os_string_from_bytes(root).into())
    }

    fn run_status_command(
        directory: &Path,
        arguments: &[OsString],
        stage: &str,
        accept_differences: bool,
    ) -> Result<Vec<u8>, GitError> {
        let output = Command::new("git")
            .arg("--no-pager")
            .args(arguments)
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .env("LC_ALL", "C")
            .current_dir(directory)
            .output()
            .map_err(|error| GitError::Status {
                stage: stage.into(),
                reason: format!("could not run Git: {error}"),
            })?;
        if !(output.status.success() || accept_differences && output.status.code() == Some(1)) {
            return Err(GitError::Status {
                stage: stage.into(),
                reason: format!(
                    "exit {}: {}",
                    output
                        .status
                        .code()
                        .map_or_else(|| "signal".into(), |code| code.to_string()),
                    error_text(&String::from_utf8_lossy(&output.stderr))
                ),
            });
        }
        Ok(output.stdout)
    }

    fn status_diff_arguments(&self, staged: bool) -> Vec<OsString> {
        let mut arguments = self.status_diff_command[1..]
            .iter()
            .map(OsString::from)
            .collect::<Vec<_>>();
        if staged {
            arguments.insert(1.min(arguments.len()), OsString::from("--staged"));
        }
        arguments
    }

    fn untracked_diff_arguments(&self, path: &[u8]) -> Vec<OsString> {
        let mut arguments = self.status_diff_command[1..]
            .iter()
            .take_while(|argument| argument.as_str() != "--")
            .map(OsString::from)
            .collect::<Vec<_>>();
        arguments.extend([
            OsString::from("--no-index"),
            OsString::from("--"),
            OsString::from(null_device()),
            os_string_from_bytes(path),
        ]);
        arguments
    }

    fn load_untracked_diffs(&self, root: &Path, files: &[StatusFile]) -> Result<Vec<u8>, GitError> {
        let mut lines = Vec::new();
        for file in files.iter().filter(|file| file.is_untracked()) {
            let Some(path) = file.new_path.as_deref() else {
                continue;
            };
            let arguments = self.untracked_diff_arguments(path);
            let output = Self::run_status_command(root, &arguments, "untracked diff", true)?;
            lines.extend(output);
        }
        Ok(lines)
    }

    fn has_head(root: &Path) -> Result<bool, GitError> {
        let output = Command::new("git")
            .arg("rev-parse")
            .arg("--verify")
            .arg("HEAD")
            .env("LC_ALL", "C")
            .current_dir(root)
            .output()
            .map_err(|error| GitError::Status {
                stage: "HEAD discovery".into(),
                reason: format!("could not run Git: {error}"),
            })?;
        if output.status.success() {
            Ok(true)
        } else if is_unborn_error(&String::from_utf8_lossy(&output.stderr)) {
            Ok(false)
        } else {
            Err(GitError::Status {
                stage: "HEAD discovery".into(),
                reason: error_text(&String::from_utf8_lossy(&output.stderr)),
            })
        }
    }
}

fn insert_log_revision(command: &mut Vec<String>, revision: &str) {
    let insertion = command
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(command.len());
    command.insert(insertion, revision.into());
}

impl HistorySource for GitHistory {
    fn repository_root(&mut self) -> Result<PathBuf, GitError> {
        GitHistory::repository_root(self)
    }

    fn load(&mut self, offset: usize, limit: usize) -> Result<Vec<CommitRecord>, GitError> {
        let mut arguments = self.command[1..].to_vec();
        let insertion = arguments
            .iter()
            .position(|argument| argument == "--")
            .unwrap_or(arguments.len());
        arguments.splice(
            insertion..insertion,
            [format!("--skip={offset}"), format!("--max-count={limit}")],
        );
        let display = match self.run(&arguments) {
            Err(GitError::Process {
                status: Some(128), ..
            }) if self.outside_repository() => {
                return Err(GitError::OutsideRepository);
            }
            Err(GitError::Process { ref stderr, .. }) if is_unborn_error(stderr) => {
                return Err(GitError::Unborn);
            }
            result => result?,
        };
        let insertion = arguments
            .iter()
            .position(|argument| argument == "--")
            .unwrap_or(arguments.len());
        // These presentation overrides apply only to the companion identity query.
        arguments.splice(
            insertion..insertion,
            [
                "--format=%H".into(),
                "--no-color".into(),
                "--no-decorate".into(),
            ],
        );
        let ids = self.run(&arguments)?;
        pair_records(&display, &ids)
    }

    fn load_preview(&mut self, id: &str) -> Result<Vec<String>, GitError> {
        let arguments = command_with_commit(&self.preview_command, id);
        self.presentation(self.run(&arguments)?, "preview")
    }

    fn load_show(&mut self, id: &str) -> Result<ShowData, GitError> {
        let metadata = String::from_utf8_lossy(&self.run_show(
            "metadata",
            &command_with_commit(&self.show_commit_command, id),
        )?)
        .lines()
        .map(|line| safe_text(line, true))
        .collect();

        let mut files = parse_changed_files(&self.run_show(
            "file list",
            &[
                "show".into(),
                "--name-status".into(),
                "--format=".into(),
                "--color=always".into(),
                id.into(),
            ],
        )?)?;
        let raw_files = parse_changed_files(&self.run_show(
            "raw file list",
            &[
                "show".into(),
                "--name-status".into(),
                "--format=".into(),
                "--no-color".into(),
                "-z".into(),
                id.into(),
            ],
        )?)?;
        if files.len() != raw_files.len() {
            return Err(GitError::Show {
                stage: "file list".into(),
                reason: "display and raw file lists have different lengths".into(),
            });
        }
        for (file, raw) in files.iter_mut().zip(raw_files) {
            file.old_path = raw.old_path;
            file.new_path = raw.new_path;
        }

        let diff = self.presentation(
            self.run_show("diff", &command_with_commit(&self.show_command, id))?,
            "show diff",
        )?;

        Ok(ShowData {
            metadata,
            files,
            diff,
        })
    }

    fn load_status(&mut self) -> Result<StatusData, GitError> {
        let root = self.repository_root()?;
        let output = Self::run_status_command(
            &root,
            &[
                "status".into(),
                "--renames".into(),
                "--porcelain=v1".into(),
                "-z".into(),
                "--untracked-files=all".into(),
            ],
            "discovery",
            false,
        )?;
        let (staged, unstaged) = parse_status(&output)?;
        let staged_diff = self.presentation(
            Self::run_status_command(
                &root,
                &self.status_diff_arguments(true),
                "staged diff",
                false,
            )?,
            "staged diff",
        )?;
        let mut unstaged_bytes = Self::run_status_command(
            &root,
            &self.status_diff_arguments(false),
            "unstaged diff",
            false,
        )?;
        unstaged_bytes.extend(self.load_untracked_diffs(&root, &unstaged)?);
        let unstaged_diff = self.presentation(unstaged_bytes, "unstaged diff")?;
        Ok(StatusData {
            staged,
            unstaged,
            staged_diff,
            unstaged_diff,
        })
    }

    fn toggle_stage(&mut self, staged: bool, file: &StatusFile) -> Result<(), GitError> {
        let root = self.repository_root()?;
        let mut arguments = if staged {
            if Self::has_head(&root)? {
                vec!["reset".into(), "HEAD".into(), "--".into()]
            } else {
                vec![
                    "rm".into(),
                    "--cached".into(),
                    "--force".into(),
                    "--".into(),
                ]
            }
        } else {
            vec!["add".into(), "--all".into(), "--".into()]
        };
        arguments.extend(file.mutation_paths().map(literal_path));
        Self::run_status_command(&root, &arguments, "mutation", false)?;
        Ok(())
    }

    fn mutate_chunk(
        &mut self,
        staged: bool,
        revert: bool,
        file: &StatusFile,
        chunk: usize,
        chunk_count: usize,
    ) -> Result<(), GitError> {
        let root = self.repository_root()?;
        let failure = |reason: &str| GitError::Status {
            stage: "chunk mutation".into(),
            reason: reason.into(),
        };
        let mut arguments = if file.is_untracked() {
            self.untracked_diff_arguments(
                file.new_path
                    .as_deref()
                    .ok_or_else(|| failure("File path unavailable"))?,
            )
        } else {
            self.status_diff_arguments(staged)
        };
        let insertion = arguments
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(arguments.len());
        arguments.splice(
            insertion..insertion,
            ["--no-color", "--no-ext-diff", "--no-textconv"].map(OsString::from),
        );
        let raw = Self::run_status_command(&root, &arguments, "chunk diff", file.is_untracked())?;
        // Keep original bytes: filtered or sanitized presentation is never a patch.
        let rows = raw
            .split_inclusive(|byte| *byte == b'\n')
            .collect::<Vec<_>>();
        let plain = rows
            .iter()
            .map(|row| {
                safe_text(
                    &String::from_utf8_lossy(row.strip_suffix(b"\n").unwrap_or(row)),
                    false,
                )
            })
            .collect::<Vec<_>>();
        let index = PatchIndex::for_status_files(
            &plain,
            std::slice::from_ref(file),
            &DiffPresentation::default(),
        );
        let start = index
            .offset_for(0)
            .ok_or_else(|| failure("Raw file patch unavailable"))?;
        let end = (start + 1..rows.len())
            .find(|row| plain[*row].starts_with("diff --git "))
            .unwrap_or(rows.len());
        let chunks = (start..end)
            .filter(|row| plain[*row].starts_with("@@ ") && is_git_chunk_header(&plain[*row]))
            .collect::<Vec<_>>();
        if chunks.len() != chunk_count || chunk >= chunks.len() {
            return Err(failure("Displayed chunks do not match the raw patch"));
        }
        let header_end = chunks[0];
        // Renames and mode changes belong to the file, not an individual chunk.
        if plain[start..header_end].iter().any(|row| {
            row.starts_with("rename ") || row.starts_with("copy ") || row.starts_with("old mode ")
        }) {
            return Err(failure(
                "Use the file explorer for rename, copy, or mode changes",
            ));
        }
        let chunk_end = chunks.get(chunk + 1).copied().unwrap_or(end);
        let patch = rows[start..header_end]
            .iter()
            .chain(rows[chunks[chunk]..chunk_end].iter())
            .flat_map(|row| row.iter().copied())
            .collect::<Vec<_>>();
        let mut command = Command::new("git");
        command.args(["apply", "--whitespace=nowarn"]);
        if staged || !revert {
            command.arg(if staged && revert {
                "--index"
            } else {
                "--cached"
            });
        }
        if staged || revert {
            command.arg("--reverse");
        }
        let mut child = command
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failure(&error.to_string()))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let writer = thread::spawn(move || stdin.write_all(&patch));
        let output = child
            .wait_with_output()
            .map_err(|error| failure(&error.to_string()))?;
        let written = writer.join().map_err(|_| failure("Patch writer failed"))?;
        if !output.status.success() {
            return Err(failure(&error_text(&String::from_utf8_lossy(
                &output.stderr,
            ))));
        }
        written.map_err(|error| failure(&error.to_string()))?;
        Ok(())
    }

    fn revert_file(&mut self, staged: bool, file: &StatusFile) -> Result<(), GitError> {
        let root = self.repository_root()?;
        let mut arguments = if file.is_untracked() {
            vec!["clean".into(), "--force".into(), "-d".into(), "--".into()]
        } else if staged {
            if Self::has_head(&root)? {
                vec![
                    "restore".into(),
                    "--source=HEAD".into(),
                    "--staged".into(),
                    "--worktree".into(),
                    "--".into(),
                ]
            } else {
                vec!["rm".into(), "--force".into(), "--".into()]
            }
        } else {
            vec!["restore".into(), "--worktree".into(), "--".into()]
        };
        arguments.extend(file.mutation_paths().map(literal_path));
        Self::run_status_command(&root, &arguments, "revert", false)?;
        Ok(())
    }
}

fn command_with_commit(command: &[String], id: &str) -> Vec<String> {
    let mut arguments = command[1..].to_vec();
    let insertion = arguments
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(arguments.len());
    arguments.insert(insertion, id.into());
    arguments
}

fn parse_status(output: &[u8]) -> Result<(Vec<StatusFile>, Vec<StatusFile>), GitError> {
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut entries = output
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        if entry.len() < 4 || entry[2] != b' ' {
            return Err(GitError::Status {
                stage: "discovery".into(),
                reason: format!(
                    "invalid porcelain status entry `{}`",
                    safe_text(&String::from_utf8_lossy(entry), false)
                ),
            });
        }
        let index_status = entry[0] as char;
        let worktree_status = entry[1] as char;
        let first_path = entry[3..].to_vec();
        let rename = matches!(index_status, 'R' | 'C') || matches!(worktree_status, 'R' | 'C');
        let (old_path, new_path) = if rename {
            let Some(second_path) = entries.next() else {
                return Err(GitError::Status {
                    stage: "discovery".into(),
                    reason: "rename status entry has no second path".into(),
                });
            };
            // Porcelain v1 -z emits the destination first and the source
            // second. Keep both raw values for exact mutations.
            (Some(second_path.to_vec()), Some(first_path.clone()))
        } else if index_status == 'D' || worktree_status == 'D' {
            (Some(first_path.clone()), None)
        } else if index_status == 'A' || worktree_status == '?' {
            (None, Some(first_path.clone()))
        } else {
            (Some(first_path.clone()), Some(first_path.clone()))
        };
        let display = status_display(
            index_status,
            worktree_status,
            old_path.as_deref(),
            new_path.as_deref(),
        );
        // Each group describes a different comparison. For example, AM is an
        // addition against HEAD but a modification against the index; RM uses
        // the rename destination on both sides of the unstaged comparison.
        let file_for = |change| {
            let (old_path, new_path) = match change {
                'R' | 'C' => (old_path.clone(), new_path.clone()),
                'A' | '?' => (None, Some(first_path.clone())),
                'D' => (Some(first_path.clone()), None),
                _ => (Some(first_path.clone()), Some(first_path.clone())),
            };
            StatusFile {
                display: display.clone(),
                old_path,
                new_path,
            }
        };
        if index_status != ' ' && index_status != '?' {
            staged.push(file_for(index_status));
        }
        if worktree_status != ' ' || index_status == '?' {
            unstaged.push(file_for(worktree_status));
        }
    }
    Ok((staged, unstaged))
}

fn status_display(
    index_status: char,
    worktree_status: char,
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
) -> String {
    let status = format!("{index_status}{worktree_status}");
    match (old_path, new_path) {
        (Some(old), Some(new)) if old != new => format!(
            "{status} {} -> {}",
            display_raw_path(old),
            display_raw_path(new)
        ),
        (Some(path), _) | (_, Some(path)) => format!("{status} {}", display_raw_path(path)),
        (None, None) => status,
    }
}

fn display_raw_path(path: &[u8]) -> String {
    safe_text(&String::from_utf8_lossy(path), false)
}

fn is_unborn_error(stderr: &str) -> bool {
    let stderr = stderr.to_lowercase();
    stderr.contains("does not have any commits yet")
        || stderr.contains("ambiguous argument 'head'")
        || stderr.contains("needed a single revision")
}

#[cfg(unix)]
fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    OsString::from_vec(bytes.to_vec())
}

#[cfg(unix)]
fn null_device() -> &'static str {
    "/dev/null"
}

#[cfg(not(unix))]
fn null_device() -> &'static str {
    "NUL"
}

#[cfg(not(unix))]
fn os_string_from_bytes(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(unix)]
fn literal_path(path: &[u8]) -> OsString {
    let mut value = b":(literal)".to_vec();
    value.extend_from_slice(path);
    OsString::from_vec(value)
}

#[cfg(not(unix))]
fn literal_path(path: &[u8]) -> OsString {
    OsString::from(format!(":(literal){}", String::from_utf8_lossy(path)))
}

fn parse_changed_files(output: &[u8]) -> Result<Vec<ChangedFile>, GitError> {
    if output.contains(&0) {
        return parse_changed_files_z(output);
    }
    output_lines(output)
        .into_iter()
        .map(|line| {
            let line = String::from_utf8_lossy(line);
            let fields = line.split('\t').collect::<Vec<_>>();
            let Some(status) = fields.first().copied() else {
                return Err(GitError::Show {
                    stage: "file list".into(),
                    reason: "empty name-status row".into(),
                });
            };
            let paths = &fields[1..];
            if paths.is_empty() || paths.len() > 2 {
                return Err(GitError::Show {
                    stage: "file list".into(),
                    reason: format!("invalid name-status row `{line}`"),
                });
            }
            let status = safe_text(status, false);
            let display = safe_text(&line.replace('\t', " "), true);
            let path = |value: &str| PathBuf::from(sanitized_git_path(value));
            let (old_path, new_path) = if status.starts_with(['R', 'C']) {
                if paths.len() != 2 {
                    return Err(GitError::Show {
                        stage: "file list".into(),
                        reason: format!("invalid rename/copy row `{line}`"),
                    });
                }
                (Some(path(paths[0])), Some(path(paths[1])))
            } else if status.starts_with('D') {
                (Some(path(paths[0])), None)
            } else if status.starts_with('A') {
                (None, Some(path(paths[0])))
            } else {
                (Some(path(paths[0])), Some(path(paths[0])))
            };
            Ok(ChangedFile {
                display,
                old_path,
                new_path,
            })
        })
        .collect()
}

fn parse_changed_files_z(output: &[u8]) -> Result<Vec<ChangedFile>, GitError> {
    let mut entries = output
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty());
    let mut files = Vec::new();
    while let Some(status) = entries.next() {
        let status_text = String::from_utf8_lossy(status);
        let Some(first_path) = entries.next() else {
            return Err(GitError::Show {
                stage: "file list".into(),
                reason: format!("invalid name-status row `{status_text}`"),
            });
        };
        let rename = status
            .first()
            .is_some_and(|byte| matches!(byte, b'R' | b'C'));
        let second_path = if rename {
            Some(entries.next().ok_or_else(|| GitError::Show {
                stage: "file list".into(),
                reason: format!("invalid name-status row `{status_text}`"),
            })?)
        } else {
            None
        };
        let (old_path, new_path) = if rename {
            (Some(first_path.to_vec()), second_path.map(<[u8]>::to_vec))
        } else if status.starts_with(b"D") {
            (Some(first_path.to_vec()), None)
        } else if status.starts_with(b"A") {
            (None, Some(first_path.to_vec()))
        } else {
            (Some(first_path.to_vec()), Some(first_path.to_vec()))
        };
        let display = match (&old_path, &new_path) {
            (Some(old), Some(new)) if old != new => format!(
                "{} {} {}",
                safe_text(&status_text, false),
                display_raw_path(old),
                display_raw_path(new)
            ),
            (Some(path), _) | (_, Some(path)) => format!(
                "{} {}",
                safe_text(&status_text, false),
                display_raw_path(path)
            ),
            (None, None) => safe_text(&status_text, false),
        };
        let old_path = old_path
            .as_deref()
            .map(|path| PathBuf::from(os_string_from_bytes(path)));
        let new_path = new_path
            .as_deref()
            .map(|path| PathBuf::from(os_string_from_bytes(path)));
        files.push(ChangedFile {
            display,
            old_path,
            new_path,
        });
    }
    Ok(files)
}

/// Return the first Git or configured file header that belongs to `file`.
#[must_use]
pub fn patch_offset(
    lines: &[String],
    file: &ChangedFile,
    presentation: &DiffPresentation,
) -> Option<usize> {
    PatchIndex::for_changed_files(lines, std::slice::from_ref(file), presentation).offset_for(0)
}

fn diff_header_matches_file(file: &ChangedFile, old_path: &str, new_path: &str) -> bool {
    let matches_old = file
        .old_path
        .as_deref()
        .is_some_and(|path| diff_header_matches_path(old_path, &display_path(path)));
    let matches_new = file
        .new_path
        .as_deref()
        .is_some_and(|path| diff_header_matches_path(new_path, &display_path(path)));
    match (file.old_path.as_deref(), file.new_path.as_deref()) {
        (Some(_), Some(_)) => matches_old && matches_new,
        (Some(_), None) => matches_old,
        (None, Some(_)) => matches_new,
        (None, None) => false,
    }
}

#[must_use]
pub fn status_patch_offset(
    lines: &[String],
    file: &StatusFile,
    presentation: &DiffPresentation,
) -> Option<usize> {
    PatchIndex::for_status_files(lines, std::slice::from_ref(file), presentation).offset_for(0)
}

#[must_use]
pub fn status_file_at_patch_offset(
    lines: &[String],
    files: &[StatusFile],
    offset: usize,
    presentation: &DiffPresentation,
) -> Option<usize> {
    PatchIndex::for_status_files(lines, files, presentation).file_at(offset)
}

/// Return the changed-file row whose patch contains `offset`.
#[must_use]
pub fn file_at_patch_offset(
    lines: &[String],
    files: &[ChangedFile],
    offset: usize,
    presentation: &DiffPresentation,
) -> Option<usize> {
    PatchIndex::for_changed_files(lines, files, presentation).file_at(offset)
}

/// Return the new-file line represented by a visible unified-diff row.
///
/// Hunk headers map to their first new-file line. Context and added rows map to
/// the current new-file line; removed and non-hunk rows have no worktree line.
#[must_use]
pub fn diff_line_number(
    lines: &[String],
    offset: usize,
    patch_index: &PatchIndex,
    presentation: &DiffPresentation,
) -> Option<usize> {
    let mut new_line = None;
    for (index, raw_line) in lines.iter().enumerate().take(offset.saturating_add(1)) {
        let line = safe_text(raw_line, false);
        if let Some(line_number) = numbered_columns(&line, presentation) {
            let line_number = match line_number {
                NumberedRow::Deletion => None,
                NumberedRow::WorktreeLine(number) => Some(number),
            };
            if index == offset {
                return line_number;
            }
            if let Some(line_number) = line_number {
                new_line = Some(line_number.saturating_add(1));
            }
            continue;
        }
        if line.starts_with("diff --git ")
            || patch_index
                .patch_starts
                .iter()
                .any(|(row, _)| *row == index)
        {
            new_line = None;
            continue;
        }
        let start = patch_index
            .chunk_line_numbers
            .iter()
            .find_map(|(row, number)| (*row == index).then_some(*number));
        if let Some(start) = start {
            new_line = Some(start);
            if index == offset {
                return new_line;
            }
            continue;
        }
        if patch_index.chunk_starts.contains(&index) {
            new_line = None;
            continue;
        }
        if is_decoration(&line, presentation) {
            continue;
        }
        let represented = match line.as_bytes().first() {
            Some(b'+' | b' ') => new_line,
            _ => None,
        };
        if index == offset {
            return represented;
        }
        if represented.is_some() {
            new_line = new_line.map(|line| line.saturating_add(1));
        }
    }
    None
}

enum NumberedRow {
    Deletion,
    WorktreeLine(usize),
}

/// Recognize padded number columns, including deletions without a worktree line.
/// Arbitrary source text cannot act as a header or line number.
fn numbered_columns(line: &str, presentation: &DiffPresentation) -> Option<NumberedRow> {
    let [between, content] = presentation.line_separators.as_ref()?;
    let (old, rest) = line.split_once(between)?;
    let (new, _) = rest.split_once(content)?;
    let numeric = |text: &str| text.trim().bytes().all(|c| c.is_ascii_digit());
    if !numeric(old) || !numeric(new) || (old.trim().is_empty() && new.trim().is_empty()) {
        return None;
    }
    if new.trim().is_empty() {
        Some(NumberedRow::Deletion)
    } else {
        new.trim().parse().ok().map(NumberedRow::WorktreeLine)
    }
}

fn hunk_new_start(line: &str) -> Option<usize> {
    let range = line.strip_prefix("@@ ")?.split_whitespace().nth(1)?;
    range
        .strip_prefix('+')?
        .split(',')
        .next()?
        .parse::<usize>()
        .ok()
        .map(|line| line.max(1))
}

fn diff_header_paths(input: &str) -> Vec<(String, String)> {
    if input.starts_with('"') {
        let mut tokens = git_path_tokens(input);
        return match (tokens.next(), tokens.next()) {
            (Some(old_path), Some(new_path)) => {
                vec![(sanitized_git_path(&old_path), sanitized_git_path(&new_path))]
            }
            _ => Vec::new(),
        };
    }

    let standard = input
        .match_indices(" b/")
        .filter_map(|(index, _)| {
            let old_path = &input[..index];
            let new_path = &input[index + 1..];
            (old_path.starts_with("a/") && new_path.starts_with("b/"))
                .then(|| (sanitized_git_path(old_path), sanitized_git_path(new_path)))
        })
        .collect::<Vec<_>>();
    if !standard.is_empty() {
        return standard;
    }

    let mut tokens = git_path_tokens(input);
    match (tokens.next(), tokens.next()) {
        (Some(old_path), Some(new_path)) => {
            vec![(sanitized_git_path(&old_path), sanitized_git_path(&new_path))]
        }
        _ => Vec::new(),
    }
}

fn diff_header_matches_path(header: &str, path: &str) -> bool {
    header == path
        || header == format!("a/{path}")
        || header == format!("b/{path}")
        || header.ends_with(&format!("/{path}"))
}

fn display_path(path: &Path) -> String {
    safe_text(&path.to_string_lossy(), false)
}

fn git_path_tokens(input: &str) -> impl Iterator<Item = String> + '_ {
    struct Tokens<'a> {
        input: &'a str,
        position: usize,
    }

    impl Iterator for Tokens<'_> {
        type Item = String;

        fn next(&mut self) -> Option<Self::Item> {
            while self
                .input
                .get(self.position..)?
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
            {
                self.position += self.input[self.position..].chars().next()?.len_utf8();
            }
            let remainder = self.input.get(self.position..)?;
            if remainder.is_empty() {
                return None;
            }
            if let Some(remainder) = remainder.strip_prefix('"') {
                let quoted = format!("\"{remainder}");
                if let Some((value, consumed)) = parse_quoted_git_path(&quoted) {
                    self.position += consumed;
                    return Some(value);
                }
                let malformed = self.input[self.position..].to_owned();
                self.position = self.input.len();
                Some(malformed)
            } else {
                let end = remainder
                    .find(char::is_whitespace)
                    .unwrap_or(remainder.len());
                self.position += end;
                Some(remainder[..end].to_owned())
            }
        }
    }

    Tokens { input, position: 0 }
}

fn sanitized_git_path(value: &str) -> String {
    safe_text(&decode_git_path(value), false)
}

fn decode_git_path(value: &str) -> String {
    parse_quoted_git_path(value).map_or_else(|| value.to_owned(), |(decoded, _)| decoded)
}

fn parse_quoted_git_path(input: &str) -> Option<(String, usize)> {
    if !input.starts_with('"') {
        return None;
    }

    let mut bytes = Vec::new();
    let mut position = 1;
    while position < input.len() {
        let character = input[position..].chars().next()?;
        position += character.len_utf8();
        match character {
            '"' => return Some((String::from_utf8_lossy(&bytes).into_owned(), position)),
            '\\' => {
                let escaped = input[position..].chars().next()?;
                position += escaped.len_utf8();
                match escaped {
                    '0'..='7' => {
                        let mut value = u16::from(escaped as u8 - b'0');
                        for _ in 0..2 {
                            let Some(digit) = input[position..].chars().next() else {
                                break;
                            };
                            if !matches!(digit, '0'..='7') {
                                break;
                            }
                            position += digit.len_utf8();
                            value = value * 8 + u16::from(digit as u8 - b'0');
                        }
                        bytes.push(u8::try_from(value).ok()?);
                    }
                    'a' => bytes.push(b'\x07'),
                    'b' => bytes.push(b'\x08'),
                    't' => bytes.push(b'\t'),
                    'n' => bytes.push(b'\n'),
                    'v' => bytes.push(b'\x0b'),
                    'f' => bytes.push(b'\x0c'),
                    'r' => bytes.push(b'\r'),
                    other => {
                        let mut encoded = [0; 4];
                        bytes.extend_from_slice(other.encode_utf8(&mut encoded).as_bytes());
                    }
                }
            }
            other => {
                let mut encoded = [0; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut encoded).as_bytes());
            }
        }
    }
    None
}

fn output_lines(output: &[u8]) -> Vec<&[u8]> {
    if output.is_empty() {
        return Vec::new();
    }
    output
        .strip_suffix(b"\n")
        .unwrap_or(output)
        .split(|byte| *byte == b'\n')
        .collect()
}

fn pair_records(display: &[u8], ids: &[u8]) -> Result<Vec<CommitRecord>, GitError> {
    let rows = output_lines(display);
    let ids = output_lines(ids);
    if rows.len() != ids.len()
        || ids
            .iter()
            .any(|id| !matches!(id.len(), 40 | 64) || !id.iter().all(u8::is_ascii_hexdigit))
    {
        return Err(GitError::Output("configured output does not contain exactly one line per commit; use `command = [\"git\", \"log\", \"--oneline\"]` in `[log]` or a one-line `--format`".into()));
    }
    Ok(rows
        .into_iter()
        .zip(ids)
        .map(|(row, id)| CommitRecord {
            id: String::from_utf8_lossy(id).into_owned(),
            display: safe_text(&String::from_utf8_lossy(row), true),
        })
        .collect())
}

fn error_text(input: &str) -> String {
    let message = input
        .trim()
        .lines()
        .map(|line| safe_text(&line.replace(['\t', '\r'], " "), false))
        .collect::<Vec<_>>()
        .join("\n");
    if message.is_empty() {
        "no error output".into()
    } else {
        message
    }
}

/// Retain SGR colors and remove other terminal control sequences.
#[must_use]
pub fn safe_text(input: &str, retain_sgr: bool) -> String {
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            let mut sequence = String::new();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    if next == 'm'
                        && sequence
                            .chars()
                            .all(|value| value.is_ascii_digit() || matches!(value, ';' | ':'))
                        && retain_sgr
                    {
                        output.push_str("\x1b[");
                        output.push_str(&sequence);
                        output.push('m');
                    }
                    break;
                }
                sequence.push(next);
            }
        } else if character == '\x1b' && chars.peek() == Some(&']') {
            chars.next();
            while let Some(next) = chars.next() {
                if next == '\x07' {
                    break;
                }
                if next == '\x1b' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
        } else if character == '\x1b' {
            chars.next();
        } else if character.is_control() {
            output.push('�');
        } else {
            output.push(character);
        }
    }
    output
}

#[derive(Clone, Debug)]
pub enum GitError {
    Launch {
        directory: PathBuf,
        reason: String,
    },
    Process {
        status: Option<i32>,
        stderr: String,
    },
    Output(String),
    Show {
        stage: String,
        reason: String,
    },
    Status {
        stage: String,
        reason: String,
    },
    Filter {
        operation: String,
        command: String,
        reason: String,
    },
    OutsideRepository,
    Unborn,
}

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Launch { directory, reason } => write!(
                formatter,
                "could not run Git in {}: {reason}",
                directory.display()
            ),
            Self::Process { status, stderr } => write!(
                formatter,
                "Git log failed (exit {}): {}",
                status.map_or_else(|| "signal".into(), |code| code.to_string()),
                stderr
            ),
            Self::Output(reason) => write!(formatter, "could not parse Git log output: {reason}"),
            Self::Show { stage, reason } => write!(formatter, "Git show {stage} failed: {reason}"),
            Self::Status { stage, reason } => {
                write!(formatter, "Git status {stage} failed: {reason}")
            }
            Self::Filter {
                operation,
                command,
                reason,
            } => write!(
                formatter,
                "diff filter `{command}` for {operation} failed: {reason}"
            ),
            Self::OutsideRepository => write!(formatter, "not a Git repository"),
            Self::Unborn => write!(formatter, "repository has no commits yet"),
        }
    }
}
impl std::error::Error for GitError {}

/// Read the current working directory.
///
/// # Errors
///
/// Returns an error if the operating system cannot resolve the current directory.
pub fn current_directory() -> Result<PathBuf, GitError> {
    std::env::current_dir().map_err(|error| GitError::Launch {
        directory: Path::new(".").to_path_buf(),
        reason: format!("could not determine current directory: {error}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_presentation() -> DiffPresentation {
        DiffPresentation {
            file_added_label: Some("added:".into()),
            file_modified_label: Some(String::new()),
            file_removed_label: Some("removed:".into()),
            file_renamed_label: Some("renamed:".into()),
            file_copied_label: Some("copied:".into()),
            hunk_label: Some(String::new()),
            decoration_chars: "─━═│┃║┌┐└┘├┤┏┓┗┛┣┫╭╮╰╯╔╗╚╝".into(),
            line_separators: Some(["⋮".into(), "│".into()]),
        }
    }
    fn patch_offset(lines: &[String], file: &ChangedFile) -> Option<usize> {
        super::patch_offset(lines, file, &test_presentation())
    }
    fn file_at_patch_offset(
        lines: &[String],
        files: &[ChangedFile],
        offset: usize,
    ) -> Option<usize> {
        super::file_at_patch_offset(lines, files, offset, &test_presentation())
    }
    fn diff_line_number(lines: &[String], offset: usize) -> Option<usize> {
        let presentation = test_presentation();
        let index = PatchIndex::for_changed_files(lines, &[], &presentation);
        super::diff_line_number(lines, offset, &index, &presentation)
    }

    #[cfg(unix)]
    fn filter_history(script: &str) -> GitHistory {
        GitHistory::new(
            ".",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some(vec!["sh".into(), "-c".into(), script.into()]),
        )
    }

    #[cfg(unix)]
    #[test]
    fn generic_file_rules_are_optional_and_preserve_literal_paths() {
        let files = parse_changed_files("M\t│space: ⟶ name│\nA\tadded\nD\tremoved\nR100\told ⟶ name\tnew → name\nC100\tcopy:old\tcopy:new\n".as_bytes()).unwrap();
        let presentation = DiffPresentation {
            file_modified_label: Some(String::new()),
            file_added_label: Some("新增:".into()),
            file_removed_label: Some("削除:".into()),
            file_renamed_label: Some("移動:".into()),
            file_copied_label: Some("複製:".into()),
            decoration_chars: "◆│".into(),
            hunk_label: Some(String::new()),
            ..DiffPresentation::default()
        };
        for (above, below, boxed) in [
            (false, false, false),
            (false, true, false),
            (true, false, false),
            (true, true, false),
            (true, true, true),
        ] {
            let headers = [
                "│space: ⟶ name│",
                "新增: added",
                "削除: removed",
                "移動: old ⟶ name ==> new → name",
                "複製: copy:old ↝ copy:new",
            ];
            let mut rows = Vec::new();
            let mut expected = Vec::new();
            for header in headers {
                rows.push(String::new());
                if above {
                    rows.push("◆◆◆".into());
                }
                expected.push(rows.len());
                rows.push(if boxed {
                    format!("│ {header} │")
                } else {
                    header.into()
                });
                if below {
                    rows.push("◆◆◆".into());
                }
                rows.push("Binary or mode-only content".into());
            }
            let index = PatchIndex::for_changed_files(&rows, &files, &presentation);
            assert_eq!(
                index.file_to_line,
                expected.iter().copied().map(Some).collect::<Vec<_>>()
            );
            assert_eq!(index.chunk_starts, Vec::<usize>::new());
            assert_eq!(
                PatchIndex::for_changed_files(&rows, &files, &DiffPresentation::default())
                    .patch_starts,
                Vec::<(usize, usize)>::new()
            );
        }
        let mut disabled = presentation.clone();
        disabled.file_added_label = None;
        disabled.file_renamed_label = None;
        let rows = ["新增: added", "", "移動: old ⟶ name ==> new → name"].map(str::to_owned);
        assert_eq!(
            PatchIndex::for_changed_files(&rows, &files, &disabled).patch_starts,
            Vec::<(usize, usize)>::new()
        );
    }

    #[test]
    fn generic_hunks_and_numeric_columns_share_editor_mapping() {
        let files = parse_changed_files(b"M\tsrc:7:name.rs\nM\tother\n").unwrap();
        let presentation = DiffPresentation {
            file_modified_label: Some("文件:".into()),
            hunk_label: Some(String::new()),
            decoration_chars: "◆┃".into(),
            line_separators: Some([" <> ".into(), " => ".into()]),
            ..DiffPresentation::default()
        };
        let rows = [
            "文件: src:7:name.rs",
            "",
            "◆◆◆",
            "┃ src:7:name.rs:42: code ┃",
            "◆◆◆",
            " 41 <> 42 => 文件: other",
            " 42 <>    => deleted",
            "    <> 43 => 999: fake",
            "not a boundary",
            "99: fake",
            "",
            "unknown:55: fake",
            "",
            "文件: other",
            " context without hunk",
            "",
            "5: section",
            " context",
            "",
            "diff --git a/other b/other",
            " context",
        ]
        .map(str::to_owned);
        let index = PatchIndex::for_changed_files(&rows, &files, &presentation);
        assert_eq!(index.chunk_starts, [3, 16]);
        assert_eq!(index.file_to_line, [Some(0), Some(13)]);
        for (row, expected) in [
            (3, Some(42)),
            (5, Some(42)),
            (6, None),
            (7, Some(43)),
            (13, None),
            (14, None),
            (16, Some(5)),
            (17, Some(5)),
            (20, None),
        ] {
            assert_eq!(
                super::diff_line_number(&rows, row, &index, &presentation),
                expected,
                "row {row}"
            );
        }
        let labeled = DiffPresentation {
            hunk_label: Some("区块:".into()),
            ..presentation.clone()
        };
        let rows = [
            "区块: arbitrary text",
            "content",
            "区块: false content",
            "",
            "区块: 12: code",
            "",
            "@@ -1 +8 @@ raw",
        ]
        .map(str::to_owned);
        let index = PatchIndex::for_changed_files(&rows, &files, &labeled);
        assert_eq!(index.chunk_starts, [0, 4, 6]);
        assert_eq!(super::diff_line_number(&rows, 0, &index, &labeled), None);
        assert_eq!(
            super::diff_line_number(&rows, 4, &index, &labeled),
            Some(12)
        );
        let disabled = PatchIndex::for_changed_files(&rows, &files, &DiffPresentation::default());
        assert_eq!(disabled.chunk_starts, [6]);
    }

    #[test]
    fn raw_git_headers_take_precedence_over_filtered_labels() {
        let files = parse_changed_files(b"M\tfoo\n").unwrap();
        let presentation = DiffPresentation {
            hunk_label: Some("diff".into()),
            file_modified_label: Some(String::new()),
            ..DiffPresentation::default()
        };
        let rows = [
            "diff --git a/unknown b/unknown",
            "",
            "foo",
            "",
            "@@ -1 +2 @@",
        ]
        .map(str::to_owned);
        let index = PatchIndex::for_changed_files(&rows, &files, &presentation);
        assert_eq!(index.file_to_line, [Some(2)]);
        assert_eq!(index.chunk_starts, [4]);
        let files =
            parse_changed_files(b"M\t@@ -1 +2 @@\nM\tfoo:1: code\nM\tfoo\nM\t===\n").unwrap();
        let presentation = DiffPresentation {
            decoration_chars: "=".into(),
            hunk_label: Some(String::new()),
            ..presentation
        };
        let rows = ["@@ -1 +2 @@", "", "foo:1: code", "", "==="].map(str::to_owned);
        let index = PatchIndex::for_changed_files(&rows, &files, &presentation);
        assert_eq!(index.chunk_starts, [0]);
        assert_eq!(index.file_to_line, [None, Some(2), None, Some(4)]);
    }

    #[test]
    fn chunk_index_recognizes_visible_git_and_delta_headers() {
        let lines = [
            "diff --git a/foo b/foo",
            "--- a/foo",
            "+++ b/foo",
            "@@ -1,2 +1,2 @@ function",
            " context",
            "+@@ -2 +2 @@ fake",
            "\x1b[34m@@@ -10,2 -10,2 +10,2 @@@ combined\x1b[m",
            "",
            "────────────┐",
            "20: function │",
            "────────────┘",
            " 20 ⋮ 20 │content",
            "",
            "foo:30: function",
            "content",
            "",
            "40: function",
            "content",
            "",
            "──────╮",
            "50: │",
            "──────╯",
            "",
            "══════╗",
            "60: ║",
            "══════╝",
            "",
            "foo",
            "────────────────",
            "",
            " 70: numbered content",
            "80 ⋮ 80 │numbered content",
            "90│content",
            "@@ nonsense @@",
            "",
            "──────┐",
            "│@@ -100 +100 @@ raw│",
            "──────┘",
        ]
        .map(str::to_owned);
        let index = PatchIndex::for_changed_files(
            &lines,
            &[ChangedFile {
                old_path: Some("foo".into()),
                new_path: Some("foo".into()),
                ..ChangedFile::default()
            }],
            &test_presentation(),
        );
        assert_eq!(index.chunk_starts, [3, 6, 9, 13, 16, 20, 24, 36]);
        assert_eq!(index.next_chunk(0), Some(3));
        assert_eq!(index.next_chunk(3), Some(6));
        assert_eq!(index.previous_chunk(4), Some(3));
        assert_eq!(index.previous_chunk(3), None);
        assert_eq!(index.previous_chunk(6), Some(3));
        assert_eq!(index.next_chunk(36), None);
        assert_eq!(index.previous_chunk(100), Some(36));
    }

    #[test]
    fn delta_decoration_layouts_exclude_file_headers_and_content() {
        let file = ChangedFile {
            old_path: Some(PathBuf::from("foo:123:")),
            new_path: Some(PathBuf::from("foo:123:")),
            ..ChangedFile::default()
        };
        for (above, header, below) in [
            ("────┐", "10: syntax │", "────┘"),
            ("━━━━┓", "10: syntax ┃", "━━━━┛"),
            ("────", "foo:10: syntax", "────"),
            ("", "10: syntax", "────"),
            ("────", "10: syntax", ""),
            ("", "10: syntax", ""),
            ("", "@@ -10 +10 @@ raw", ""),
        ] {
            let lines = [
                "",
                "foo:123:",
                "────",
                "",
                above,
                header,
                below,
                "│ 10 │old:123: │ 10 │new:123:",
                "",
                "│ 11 │content:123:",
            ]
            .map(str::to_owned);
            let index = PatchIndex::for_changed_files(
                &lines,
                &[
                    file.clone(),
                    ChangedFile {
                        old_path: Some("foo".into()),
                        new_path: Some("foo".into()),
                        ..ChangedFile::default()
                    },
                ],
                &test_presentation(),
            );
            assert_eq!(index.chunk_starts, [5], "{above} {header} {below}");
        }
    }

    #[test]
    fn diffs_without_visible_chunks_have_no_targets() {
        for lines in [
            vec![],
            vec![
                "diff --git a/foo b/foo",
                "Binary files a/foo and b/foo differ",
            ],
            vec!["foo", "──────", "old", "new"],
        ] {
            let lines = lines.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let index = PatchIndex::for_changed_files(&lines, &[], &test_presentation());
            assert_eq!(index.next_chunk(0), None);
            assert_eq!(index.previous_chunk(100), None);
        }
    }

    #[test]
    fn filter_handles_large_bidirectional_output_without_deadlock() {
        let history = filter_history("head -c 262144 /dev/zero; head -c 262144 /dev/zero >&2; cat");
        let lines = history
            .presentation(vec![b'x'; 524_288], "preview")
            .unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].ends_with(&"x".repeat(524_288)));
        assert_eq!(lines[0].chars().count(), 262_144 + 524_288);
    }

    #[cfg(unix)]
    #[test]
    fn filter_preserves_sgr_and_sanitizes_controls_after_processing() {
        let history = filter_history(r"cat; printf '\033[31mred\033[m\033[2J\007'");
        let lines = history
            .presentation(b"original\n".to_vec(), "show diff")
            .unwrap();
        assert_eq!(lines, ["original", "\x1b[31mred\x1b[m�"]);
        assert_eq!(safe_text(&lines[1], false), "red�");
    }

    #[cfg(unix)]
    #[test]
    fn filter_skips_empty_input_and_prioritizes_exit_diagnostics() {
        let history = filter_history(r"printf '\033[31mfailed\033[m\007' >&2; exit 7");
        assert_eq!(
            history.presentation(Vec::new(), "staged diff").unwrap(),
            Vec::<String>::new()
        );
        let error = history
            .presentation(vec![b'x'; 524_288], "unstaged diff")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("diff filter `sh` for unstaged diff failed: exit 7: failed�"),
            "{error}"
        );
        assert!(!error.contains('\x1b'));
        let history = filter_history("exec 0<&-; sleep 0.05");
        assert!(
            history
                .presentation(vec![b'x'; 524_288], "preview")
                .unwrap_err()
                .to_string()
                .contains("could not write stdin")
        );
    }

    #[test]
    fn missing_filter_reports_executable_and_operation() {
        let mut history = GitHistory::new(
            ".",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some(vec!["gitlsd-missing-filter-executable".into()]),
        );
        let error = history
            .presentation(b"patch".to_vec(), "preview")
            .unwrap_err()
            .to_string();
        assert!(error.contains("gitlsd-missing-filter-executable"));
        assert!(error.contains("preview"));
        assert!(error.contains("could not launch"));
        history.diff_filter = None;
        assert_eq!(
            history
                .presentation(b"patch\n".to_vec(), "preview")
                .unwrap(),
            ["patch"]
        );
    }

    #[test]
    fn empty_filter_command_is_reported_without_panicking() {
        let history = GitHistory::new(
            ".",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Some(Vec::new()),
        );
        assert!(
            history
                .presentation(b"patch".to_vec(), "preview")
                .unwrap_err()
                .to_string()
                .contains("filter command is empty")
        );
    }

    #[cfg(unix)]
    #[test]
    fn filter_receives_raw_bytes_before_sanitization() {
        let history = filter_history("od -An -tx1 | tr -d ' \\n'");
        assert_eq!(
            history
                .presentation(vec![0xff, 0x1b, 0x07], "preview")
                .unwrap(),
            ["ff1b07"]
        );
    }

    #[test]
    fn pairs_git_text_without_rebuilding_it() {
        let id = "a".repeat(40);
        let rows = pair_records(b"custom row\n", format!("{id}\n").as_bytes()).unwrap();
        assert_eq!(rows[0].display, "custom row");
        assert_eq!(rows[0].id, id);
        assert!(pair_records(b"two\nlines\n", format!("{id}\n").as_bytes()).is_err());
    }
    #[test]
    fn error_text_preserves_lines_and_removes_terminal_sequences() {
        assert_eq!(
            error_text("\x1b[31mfailed\x1b[m\r\ntry\tthis\n"),
            "failed\ntry this"
        );
        assert_eq!(error_text("\n"), "no error output");
    }

    #[test]
    fn only_sgr_survives_and_plain_text_is_stable() {
        let input = "\x1b[31mred\x1b[m\x1b[2J\x1b]52;clipboard\x07\t";
        let safe = safe_text(input, true);
        assert_eq!(safe, "\x1b[31mred\x1b[m�");
        assert_eq!(safe_text(&safe, false), "red�");
    }

    #[test]
    fn parses_name_status_before_sanitizing_and_keeps_rename_paths() {
        let files = parse_changed_files(
            b"M\tmodified.rs\nA\tadded.rs\nD\tdeleted.rs\nR100\told.rs\tnew.rs\nC100\tsource.rs\tcopy.rs\n",
        )
        .unwrap();

        assert_eq!(files[0].display, "M modified.rs");
        assert_eq!(files[0].old_path.as_deref(), Some(Path::new("modified.rs")));
        assert_eq!(files[0].new_path.as_deref(), Some(Path::new("modified.rs")));
        assert_eq!(files[1].old_path, None);
        assert_eq!(files[1].new_path.as_deref(), Some(Path::new("added.rs")));
        assert_eq!(files[2].old_path.as_deref(), Some(Path::new("deleted.rs")));
        assert_eq!(files[2].new_path, None);
        assert_eq!(files[3].old_path.as_deref(), Some(Path::new("old.rs")));
        assert_eq!(files[3].new_path.as_deref(), Some(Path::new("new.rs")));
        assert_eq!(files[4].old_path.as_deref(), Some(Path::new("source.rs")));
        assert_eq!(files[4].new_path.as_deref(), Some(Path::new("copy.rs")));
    }

    #[test]
    fn nul_name_status_preserves_raw_paths_for_editor_targets() {
        #[cfg(unix)]
        use std::os::unix::ffi::OsStrExt;

        let files = parse_changed_files(b"M\0non-utf8-\xff.rs\0").unwrap();
        #[cfg(unix)]
        assert_eq!(
            files[0].new_path.as_deref().unwrap().as_os_str().as_bytes(),
            b"non-utf8-\xff.rs"
        );
        assert!(files[0].display.contains('�'));
    }

    #[test]
    fn patch_offsets_match_ordinary_and_rename_headers() {
        let files = parse_changed_files(b"M\tone.rs\nR100\told.rs\tnew.rs\n").unwrap();
        let diff = vec![
            "diff --git a/one.rs b/one.rs".into(),
            "@@ -1 +1 @@".into(),
            "diff --git a/old.rs b/new.rs".into(),
            "similarity index 100%".into(),
        ];
        assert_eq!(patch_offset(&diff, &files[0]), Some(0));
        assert_eq!(patch_offset(&diff, &files[1]), Some(2));
    }

    #[test]
    fn diff_rows_map_to_new_file_lines_when_available() {
        let diff = [
            "diff --git a/file b/file".into(),
            "@@ -10,2 +20,3 @@ fn example()".into(),
            " context".into(),
            "+added".into(),
            "-removed".into(),
            "\\ No newline at end of file".into(),
        ];
        assert_eq!(diff_line_number(&diff, 0), None);
        assert_eq!(diff_line_number(&diff, 1), Some(20));
        assert_eq!(diff_line_number(&diff, 2), Some(20));
        assert_eq!(diff_line_number(&diff, 3), Some(21));
        assert_eq!(diff_line_number(&diff, 4), None);
        assert_eq!(diff_line_number(&diff, 5), None);
    }

    #[test]
    fn delta_line_number_rows_map_to_new_file_lines() {
        let diff = [
            "src/file.rs".into(),
            "──────────".into(),
            "12: │".into(),
            " 11 ⋮ 12 │context".into(),
            " 12 ⋮    │removed".into(),
            "    ⋮ 13 │added".into(),
        ];
        assert_eq!(diff_line_number(&diff, 0), None);
        assert_eq!(diff_line_number(&diff, 2), Some(12));
        assert_eq!(diff_line_number(&diff, 3), Some(12));
        assert_eq!(diff_line_number(&diff, 4), None);
        assert_eq!(diff_line_number(&diff, 5), Some(13));
    }

    #[test]
    fn patch_offsets_support_git_quoted_paths_and_degrade_for_custom_output() {
        let file = ChangedFile {
            display: "R100 old name.rs new name.rs".into(),
            old_path: Some("old name.rs".into()),
            new_path: Some("new name.rs".into()),
        };
        let diff = vec!["diff --git \"a/old name.rs\" \"b/new name.rs\"".into()];
        assert_eq!(patch_offset(&diff, &file), Some(0));
        assert_eq!(patch_offset(&["custom output".into()], &file), None);
    }

    #[test]
    fn patch_offsets_support_unquoted_spaces_and_c_style_path_escapes() {
        let files = parse_changed_files(
            b"M\tdir with space/file name.rs\nM\t\"a-\\303\\251.txt\"\nM\t\"a\\tname.txt\"\n",
        )
        .unwrap();
        let diff = vec![
            "diff --git a/dir with space/file name.rs b/dir with space/file name.rs".into(),
            "diff --git \"a/a-\\303\\251.txt\" \"b/a-\\303\\251.txt\"".into(),
            "diff --git \"a/a\\tname.txt\" \"b/a\\tname.txt\"".into(),
        ];

        assert_eq!(
            files[0].old_path.as_deref(),
            Some(Path::new("dir with space/file name.rs"))
        );
        assert_eq!(files[1].old_path.as_deref(), Some(Path::new("a-é.txt")));
        assert_eq!(files[2].old_path.as_deref(), Some(Path::new("a�name.txt")));
        assert_eq!(patch_offset(&diff, &files[0]), Some(0));
        assert_eq!(patch_offset(&diff, &files[1]), Some(1));
        assert_eq!(patch_offset(&diff, &files[2]), Some(2));
    }

    #[test]
    fn patch_offsets_accept_custom_diff_prefixes() {
        let files = parse_changed_files(b"M\tpath.txt\n").unwrap();
        let diff = vec!["diff --git old/path.txt new/path.txt".into()];
        assert_eq!(patch_offset(&diff, &files[0]), Some(0));
    }

    #[test]
    fn patch_offsets_match_standard_delta_file_headers() {
        let files = parse_changed_files(
            b"M\tmodified.txt\nA\tadded.txt\nD\tdeleted.txt\nR100\told name.txt\tnew name.txt\n",
        )
        .unwrap();
        let diff = vec![
            "modified.txt".into(),
            "────".into(),
            "added: added.txt".into(),
            "────".into(),
            "removed: deleted.txt".into(),
            "────".into(),
            "renamed: old name.txt ⟶   new name.txt".into(),
            "────".into(),
        ];
        assert_eq!(patch_offset(&diff, &files[0]), Some(0));
        assert_eq!(patch_offset(&diff, &files[1]), Some(2));
        assert_eq!(patch_offset(&diff, &files[2]), Some(4));
        assert_eq!(patch_offset(&diff, &files[3]), Some(6));
        let index = PatchIndex::for_changed_files(&diff, &files, &test_presentation());
        assert_eq!(index.file_at(1), Some(0));
        assert_eq!(index.file_at(3), Some(1));
        assert_eq!(index.file_at(5), Some(2));
        assert_eq!(index.file_at(7), Some(3));
    }

    #[test]
    fn patch_offsets_match_labeled_and_boxed_delta_file_headers() {
        let files =
            parse_changed_files(b"M\tmodified.txt\nA\tadded.txt\nD\tdeleted.txt\n").unwrap();
        let diff = vec![
            "modified.txt".into(),
            "────".into(),
            "added: added.txt │".into(),
            "────┘".into(),
            "removed: deleted.txt".into(),
            "━━━━".into(),
        ];

        assert_eq!(patch_offset(&diff, &files[0]), Some(0));
        assert_eq!(patch_offset(&diff, &files[1]), Some(2));
        assert_eq!(patch_offset(&diff, &files[2]), Some(4));
    }

    #[test]
    fn patch_index_keeps_suffix_compatible_file_rows_in_source_order() {
        let files = parse_changed_files(b"M\tfoo\nM\tz/foo\n").unwrap();
        let diff = vec!["diff --git a/z/foo b/z/foo".into()];
        let index = PatchIndex::for_changed_files(&diff, &files, &test_presentation());
        assert_eq!(index.offset_for(0), Some(0));
        assert_eq!(index.offset_for(1), Some(0));
        assert_eq!(index.file_at(0), Some(1));
    }

    #[test]
    fn maps_diff_offsets_back_to_changed_file_rows() {
        let files = parse_changed_files(b"M\tone.rs\nM\ttwo.rs\n").unwrap();
        let diff = vec![
            "diff --git a/one.rs b/one.rs".into(),
            "one change".into(),
            "diff --git a/two.rs b/two.rs".into(),
            "two change".into(),
        ];
        assert_eq!(file_at_patch_offset(&diff, &files, 0), Some(0));
        assert_eq!(file_at_patch_offset(&diff, &files, 1), Some(0));
        assert_eq!(file_at_patch_offset(&diff, &files, 2), Some(1));
        assert_eq!(file_at_patch_offset(&diff, &files, 3), Some(1));
        assert_eq!(file_at_patch_offset(&diff, &files, 4), Some(1));
        assert_eq!(file_at_patch_offset(&["metadata".into()], &files, 0), None);
    }

    #[test]
    fn patch_index_keeps_first_direct_match_and_binary_reverse_lookup() {
        let files = parse_changed_files(b"M\tone.rs\nM\ttwo.rs\n").unwrap();
        let mut diff = vec!["diff --git a/one.rs b/one.rs".into()];
        diff.extend((0..70_000).map(|index| format!("one line {index}")));
        diff.push("diff --git a/two.rs b/two.rs".into());
        diff.push("diff --git a/one.rs b/one.rs".into());

        let index = PatchIndex::for_changed_files(&diff, &files, &test_presentation());
        assert_eq!(index.offset_for(0), Some(0));
        assert_eq!(index.offset_for(1), Some(70_001));
        assert_eq!(index.file_at(70_000), Some(0));
        assert_eq!(index.file_at(70_001), Some(1));
        assert_eq!(index.file_at(70_002), Some(0));
    }

    #[test]
    fn malformed_name_status_rows_report_file_list_errors() {
        let error = parse_changed_files(b"M\n").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Git show file list failed: invalid name-status row `M`"
        );
    }

    #[test]
    fn commit_ids_are_inserted_before_configured_pathspecs() {
        let command = vec![
            "git".into(),
            "show".into(),
            "--format=%H".into(),
            "--".into(),
            "src".into(),
        ];
        assert_eq!(
            command_with_commit(&command, "commit"),
            ["show", "--format=%H", "commit", "--", "src"]
        );
    }

    #[test]
    fn branch_is_inserted_before_configured_pathspecs() {
        let mut command = vec!["git".into(), "log".into(), "--oneline".into()];
        insert_log_revision(&mut command, "feature/topic");
        assert_eq!(command, ["git", "log", "--oneline", "feature/topic"]);

        let mut command = vec![
            "git".into(),
            "log".into(),
            "--oneline".into(),
            "--".into(),
            "src".into(),
        ];
        insert_log_revision(&mut command, "feature/topic");
        assert_eq!(
            command,
            ["git", "log", "--oneline", "feature/topic", "--", "src"]
        );
    }

    #[test]
    fn parses_porcelain_status_into_independent_groups_and_raw_paths() {
        let (staged, unstaged) = parse_status(
            b"MM partial.txt\0R  renamed target.txt\0rename source.txt\0?? literal[*].txt\0",
        )
        .unwrap();
        assert_eq!(staged.len(), 2);
        assert_eq!(unstaged.len(), 2);
        assert_eq!(staged[0].display, "MM partial.txt");
        assert_eq!(unstaged[0].display, "MM partial.txt");
        assert_eq!(
            staged[1].display,
            "R  rename source.txt -> renamed target.txt"
        );
        assert_eq!(
            staged[1].old_path.as_deref(),
            Some(b"rename source.txt".as_slice())
        );
        assert_eq!(
            staged[1].new_path.as_deref(),
            Some(b"renamed target.txt".as_slice())
        );
        assert_eq!(
            unstaged[1].new_path.as_deref(),
            Some(b"literal[*].txt".as_slice())
        );
    }

    #[test]
    fn mixed_status_changes_index_each_groups_filtered_headers() {
        let presentation = DiffPresentation {
            file_modified_label: Some("modified:".into()),
            ..test_presentation()
        };
        for (porcelain, staged_header, unstaged_header, staged_paths, unstaged_paths) in [
            (
                b"AM new.txt\0".as_slice(),
                "added: new.txt",
                "modified: new.txt",
                (None, Some("new.txt")),
                (Some("new.txt"), Some("new.txt")),
            ),
            (
                b"RM new.txt\0old.txt\0",
                "renamed: old.txt -> new.txt",
                "modified: new.txt",
                (Some("old.txt"), Some("new.txt")),
                (Some("new.txt"), Some("new.txt")),
            ),
            (
                b"MD file.txt\0",
                "modified: file.txt",
                "removed: file.txt",
                (Some("file.txt"), Some("file.txt")),
                (Some("file.txt"), None),
            ),
            (
                b"AD new.txt\0",
                "added: new.txt",
                "removed: new.txt",
                (None, Some("new.txt")),
                (Some("new.txt"), None),
            ),
            (
                b"RD new.txt\0old.txt\0",
                "renamed: old.txt -> new.txt",
                "removed: new.txt",
                (Some("old.txt"), Some("new.txt")),
                (Some("new.txt"), None),
            ),
            (
                b"CM new.txt\0old.txt\0",
                "copied: old.txt -> new.txt",
                "modified: new.txt",
                (Some("old.txt"), Some("new.txt")),
                (Some("new.txt"), Some("new.txt")),
            ),
        ] {
            let (staged, unstaged) = parse_status(porcelain).unwrap();
            for (files, header, (old, new)) in [
                (staged, staged_header, staged_paths),
                (unstaged, unstaged_header, unstaged_paths),
            ] {
                assert_eq!(files[0].old_path.as_deref(), old.map(str::as_bytes));
                assert_eq!(files[0].new_path.as_deref(), new.map(str::as_bytes));
                let lines = [header, "", "@@ -1 +1 @@", "+content"].map(str::to_owned);
                let index = PatchIndex::for_status_files(&lines, &files, &presentation);
                assert_eq!(index.offset_for(0), Some(0), "{header}");
                assert_eq!(index.file_at(3), Some(0), "{header}");
                assert_eq!(index.selected_chunk(2), Some((0, 1)), "{header}");
            }
        }
    }

    #[test]
    fn staged_status_diff_flag_precedes_configured_path_arguments() {
        let history = GitHistory::new(
            ".",
            vec!["git".into(), "log".into()],
            vec!["git".into(), "show".into()],
            vec!["git".into(), "show".into()],
            vec!["git".into(), "show".into()],
            vec![
                "git".into(),
                "diff".into(),
                "--word-diff".into(),
                "--".into(),
                "*.rs".into(),
            ],
            None,
        );
        assert_eq!(
            history.status_diff_arguments(true),
            ["diff", "--staged", "--word-diff", "--", "*.rs"]
        );
        assert_eq!(
            history.status_diff_arguments(false),
            ["diff", "--word-diff", "--", "*.rs"]
        );
    }

    #[test]
    fn untracked_diff_uses_configured_presentation_options_and_exact_path() {
        let history = GitHistory::new(
            ".",
            vec!["git".into(), "log".into()],
            vec!["git".into(), "show".into()],
            vec!["git".into(), "show".into()],
            vec!["git".into(), "show".into()],
            vec![
                "git".into(),
                "diff".into(),
                "--word-diff".into(),
                "--".into(),
                "*.rs".into(),
            ],
            None,
        );
        assert_eq!(
            history.untracked_diff_arguments(b"literal[*].txt"),
            [
                OsString::from("diff"),
                OsString::from("--word-diff"),
                OsString::from("--no-index"),
                OsString::from("--"),
                OsString::from(null_device()),
                OsString::from("literal[*].txt"),
            ]
        );
    }
}

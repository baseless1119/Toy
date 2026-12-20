use std::cmp::Reverse;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Instant;

use glob::Pattern;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextFilePayload {
    #[serde(rename = "filePath")]
    pub file_path: String,
    pub content: String,
    #[serde(rename = "numLines")]
    pub num_lines: usize,
    #[serde(rename = "startLine")]
    pub start_line: usize,
    #[serde(rename = "totalLines")]
    pub total_lines: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadFileOutput {
    #[serde(rename = "type")]
    pub kind: String,
    pub file: TextFilePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StructuredPatchHunk {
    #[serde(rename = "oldStart")]
    pub old_start: usize,
    #[serde(rename = "oldLines")]
    pub old_lines: usize,
    #[serde(rename = "newStart")]
    pub new_start: usize,
    #[serde(rename = "newLines")]
    pub new_lines: usize,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WriteFileOutput {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "filePath")]
    pub file_path: String,
    pub content: String,
    #[serde(rename = "structuredPatch")]
    pub structured_patch: Vec<StructuredPatchHunk>,
    #[serde(rename = "originalFile")]
    pub original_file: Option<String>,
    #[serde(rename = "gitDiff")]
    pub git_diff: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditFileOutput {
    #[serde(rename = "filePath")]
    pub file_path: String,
    #[serde(rename = "oldString")]
    pub old_string: String,
    #[serde(rename = "newString")]
    pub new_string: String,
    #[serde(rename = "originalFile")]
    pub original_file: String,
    #[serde(rename = "structuredPatch")]
    pub structured_patch: Vec<StructuredPatchHunk>,
    #[serde(rename = "userModified")]
    pub user_modified: bool,
    #[serde(rename = "replaceAll")]
    pub replace_all: bool,
    #[serde(rename = "gitDiff")]
    pub git_diff: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GlobSearchOutput {
    #[serde(rename = "durationMs")]
    pub duration_ms: u128,
    #[serde(rename = "numFiles")]
    pub num_files: usize,
    pub filenames: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrepSearchInput {
    pub pattern: String,
    pub path: Option<String>,
    pub glob: Option<String>,
    #[serde(rename = "output_mode")]
    pub output_mode: Option<String>,
    #[serde(rename = "-B")]
    pub before: Option<usize>,
    #[serde(rename = "-A")]
    pub after: Option<usize>,
    #[serde(rename = "-C")]
    pub context_short: Option<usize>,
    pub context: Option<usize>,
    #[serde(rename = "-n")]
    pub line_numbers: Option<bool>,
    #[serde(rename = "-i")]
    pub case_insensitive: Option<bool>,
    #[serde(rename = "type")]
    pub file_type: Option<String>,
    pub head_limit: Option<usize>,
    pub offset: Option<usize>,
    pub multiline: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrepSearchOutput {
    pub mode: Option<String>,
    #[serde(rename = "numFiles")]
    pub num_files: usize,
    pub filenames: Vec<String>,
    pub content: Option<String>,
    #[serde(rename = "numLines")]
    pub num_lines: Option<usize>,
    #[serde(rename = "numMatches")]
    pub num_matches: Option<usize>,
    #[serde(rename = "appliedLimit")]
    pub applied_limit: Option<usize>,
    #[serde(rename = "appliedOffset")]
    pub applied_offset: Option<usize>,
}

const IGNORED_SEARCH_DIRS: &[&str] = &[".git", "target", "node_modules", ".toy"];
const MAX_GREP_FILE_BYTES: u64 = 16 * 1024 * 1024;
const BINARY_SNIFF_BYTES: usize = 8192;
const DEFAULT_MAX_READ_OUTPUT_BYTES: usize = 512 * 1024;
const DEFAULT_MAX_READ_LINE_BYTES: usize = 16 * 1024;

pub fn read_file(
    path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
) -> io::Result<ReadFileOutput> {
    let cwd = std::env::current_dir()?;
    read_file_in(&cwd, path, offset, limit)
}

pub fn read_file_in(
    cwd: &Path,
    path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
) -> io::Result<ReadFileOutput> {
    read_file_in_bounded(
        cwd,
        path,
        offset,
        limit,
        DEFAULT_MAX_READ_OUTPUT_BYTES,
        DEFAULT_MAX_READ_LINE_BYTES,
    )
}

/// Reads a slice of a UTF-8 file while capping both total returned bytes and
/// single-line byte length (protecting context windows from minified files).
/// Remaining lines are still scanned for exact `total_lines` and UTF-8 validity.
pub fn read_file_in_bounded(
    cwd: &Path,
    path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
    max_output_bytes: usize,
    max_line_bytes: usize,
) -> io::Result<ReadFileOutput> {
    let absolute_path = normalize_path_in(cwd, path)?;
    let mut reader = BufReader::new(fs::File::open(&absolute_path)?);
    let start = offset.unwrap_or(0);
    let limit = limit.unwrap_or(usize::MAX);
    let mut selected = String::new();
    let mut line = String::new();
    let mut total_lines = 0;
    let mut num_lines = 0;
    let mut truncated = false;
    let mut output_capped = false;
    // Keep only the requested slice and one reusable line buffer. Scan the
    // remaining lines for totalLines and UTF-8 validation, as before.
    while reader.read_line(&mut line)? != 0 {
        if !output_capped && total_lines >= start && num_lines < limit {
            if line.ends_with('\n') {
                line.pop();
                if line.ends_with('\r') {
                    line.pop();
                }
            }
            let rendered_line = if line.len() > max_line_bytes {
                truncated = true;
                truncate_line_utf8(&line, max_line_bytes)
            } else {
                line.clone()
            };
            let separator = usize::from(num_lines > 0);
            if num_lines > 0
                && selected
                    .len()
                    .saturating_add(separator + rendered_line.len())
                    > max_output_bytes
            {
                truncated = true;
                output_capped = true;
            } else if num_lines == 0 && rendered_line.len() > max_output_bytes {
                truncated = true;
                output_capped = true;
                selected.push_str(&truncate_line_utf8(&rendered_line, max_output_bytes));
                num_lines += 1;
            } else {
                if num_lines > 0 {
                    selected.push('\n');
                }
                selected.push_str(&rendered_line);
                num_lines += 1;
            }
        }
        total_lines += 1;
        line.clear();
    }
    let start_index = start.min(total_lines);

    Ok(ReadFileOutput {
        kind: String::from("text"),
        file: TextFilePayload {
            file_path: absolute_path.to_string_lossy().into_owned(),
            content: selected,
            num_lines,
            start_line: start_index.saturating_add(1),
            total_lines,
            truncated,
        },
    })
}

fn truncate_line_utf8(line: &str, max_bytes: usize) -> String {
    if line.len() <= max_bytes {
        return line.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… [line truncated; {} bytes]", &line[..end], line.len())
}

pub fn write_file(path: &str, content: &str) -> io::Result<WriteFileOutput> {
    let cwd = std::env::current_dir()?;
    write_file_in(&cwd, path, content)
}

pub fn write_file_in(cwd: &Path, path: &str, content: &str) -> io::Result<WriteFileOutput> {
    let absolute_path = normalize_path_allow_missing_in(cwd, path);
    let original_file = fs::read_to_string(&absolute_path).ok();
    if let Some(parent) = absolute_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&absolute_path, content)?;

    Ok(WriteFileOutput {
        kind: if original_file.is_some() {
            String::from("update")
        } else {
            String::from("create")
        },
        file_path: absolute_path.to_string_lossy().into_owned(),
        content: content.to_owned(),
        structured_patch: make_patch(original_file.as_deref().unwrap_or(""), content),
        original_file,
        git_diff: None,
    })
}

pub fn edit_file(
    path: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> io::Result<EditFileOutput> {
    let cwd = std::env::current_dir()?;
    edit_file_in(&cwd, path, old_string, new_string, replace_all)
}

pub fn edit_file_in(
    cwd: &Path,
    path: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> io::Result<EditFileOutput> {
    let absolute_path = normalize_path_in(cwd, path)?;
    let original_file = fs::read_to_string(&absolute_path)?;
    if old_string.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "old_string must not be empty",
        ));
    }
    if old_string == new_string {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "old_string and new_string must differ",
        ));
    }

    let updated = if replace_all {
        if !original_file.contains(old_string) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "old_string not found in file",
            ));
        }
        original_file.replace(old_string, new_string)
    } else {
        let mut matches = original_file.match_indices(old_string);
        let Some((pos, _)) = matches.next() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "old_string not found in file",
            ));
        };
        if matches.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "old_string matches multiple locations; provide more context or use replace_all",
            ));
        }
        let mut result = String::with_capacity(
            original_file
                .len()
                .saturating_sub(old_string.len())
                .saturating_add(new_string.len()),
        );
        result.push_str(&original_file[..pos]);
        result.push_str(new_string);
        result.push_str(&original_file[pos + old_string.len()..]);
        result
    };
    fs::write(&absolute_path, &updated)?;

    Ok(EditFileOutput {
        file_path: absolute_path.to_string_lossy().into_owned(),
        old_string: old_string.to_owned(),
        new_string: new_string.to_owned(),
        structured_patch: make_patch(&original_file, &updated),
        original_file,
        user_modified: false,
        replace_all,
        git_diff: None,
    })
}

fn path_mentions_ignored_dir(text: &str) -> bool {
    IGNORED_SEARCH_DIRS.iter().any(|dir| text.contains(dir))
}

fn is_ignored_dir_component(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|s| IGNORED_SEARCH_DIRS.contains(&s))
}

fn path_has_ignored_ancestor(path: &Path, base: &Path) -> bool {
    let relative = path.strip_prefix(base).unwrap_or(path);
    relative
        .components()
        .any(|component| is_ignored_dir_component(component.as_os_str()))
}

pub fn glob_search(pattern: &str, path: Option<&str>) -> io::Result<GlobSearchOutput> {
    let cwd = std::env::current_dir()?;
    glob_search_in(&cwd, pattern, path)
}

pub fn glob_search_in(
    cwd: &Path,
    pattern: &str,
    path: Option<&str>,
) -> io::Result<GlobSearchOutput> {
    let started = Instant::now();
    let base_dir = match path {
        Some(path) => normalize_path_in(cwd, path)?,
        None => cwd.to_path_buf(),
    };
    let search_pattern = if Path::new(pattern).is_absolute() {
        pattern.to_owned()
    } else {
        base_dir.join(pattern).to_string_lossy().into_owned()
    };
    let allow_ignored =
        path_mentions_ignored_dir(pattern) || path.is_some_and(path_mentions_ignored_dir);

    let mut matches = Vec::new();
    let entries = glob::glob(&search_pattern)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
    for entry in entries.flatten() {
        if !allow_ignored && path_has_ignored_ancestor(&entry, &base_dir) {
            continue;
        }
        if entry.is_file() {
            matches.push(entry);
        }
    }

    matches.sort_by_cached_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .map(Reverse)
    });

    let truncated = matches.len() > 100;
    let filenames = matches
        .into_iter()
        .take(100)
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    Ok(GlobSearchOutput {
        duration_ms: started.elapsed().as_millis(),
        num_files: filenames.len(),
        filenames,
        truncated,
    })
}

pub fn grep_search(input: &GrepSearchInput) -> io::Result<GrepSearchOutput> {
    let cwd = std::env::current_dir()?;
    grep_search_in(&cwd, input)
}

fn read_text_file_for_grep(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let metadata = fs::metadata(path).ok()?;
    if metadata.len() > MAX_GREP_FILE_BYTES {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let mut head = [0_u8; BINARY_SNIFF_BYTES];
    let head_len = file.read(&mut head).ok()?;
    if head[..head_len].contains(&0) {
        return None;
    }
    let cap = usize::try_from(metadata.len()).unwrap_or(head_len);
    let mut bytes = Vec::with_capacity(cap.max(head_len));
    bytes.extend_from_slice(&head[..head_len]);
    if (head_len as u64) < metadata.len() {
        file.read_to_end(&mut bytes).ok()?;
    }
    String::from_utf8(bytes).ok()
}

#[allow(clippy::too_many_lines)]
pub fn grep_search_in(cwd: &Path, input: &GrepSearchInput) -> io::Result<GrepSearchOutput> {
    let base_path = match input.path.as_deref() {
        Some(path) => normalize_path_in(cwd, path)?,
        None => cwd.to_path_buf(),
    };

    let regex = RegexBuilder::new(&input.pattern)
        .case_insensitive(input.case_insensitive.unwrap_or(false))
        .dot_matches_new_line(input.multiline.unwrap_or(false))
        .build()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;

    let glob_filter = input
        .glob
        .as_deref()
        .map(Pattern::new)
        .transpose()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
    let file_type = input.file_type.as_deref();
    let output_mode = input
        .output_mode
        .clone()
        .unwrap_or_else(|| String::from("files_with_matches"));
    let context = input.context.or(input.context_short).unwrap_or(0);

    let mut filenames = Vec::new();
    let mut content_lines = Vec::new();
    let mut total_matches = 0usize;
    let offset_value = input.offset.unwrap_or(0);
    let explicit_limit = input.head_limit.unwrap_or(250);
    let stop_after_files = (output_mode == "files_with_matches" && explicit_limit > 0).then(|| {
        offset_value
            .saturating_add(explicit_limit)
            .saturating_add(1)
    });
    let stop_after_lines = (output_mode == "content" && explicit_limit > 0).then(|| {
        offset_value
            .saturating_add(explicit_limit)
            .saturating_add(1)
    });

    let before_ctx = input.before.unwrap_or(context);
    let after_ctx = input.after.unwrap_or(context);
    let show_line_numbers = input.line_numbers.unwrap_or(true);
    let allow_ignored = input.path.as_deref().is_some_and(path_mentions_ignored_dir)
        || input.glob.as_deref().is_some_and(path_mentions_ignored_dir);

    let single_file = base_path.is_file();
    let mut walker = (!single_file).then(|| {
        WalkDir::new(&base_path)
            .into_iter()
            .filter_entry(move |entry| {
                if allow_ignored || entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_dir() && is_ignored_dir_component(entry.file_name()) {
                    return false;
                }
                true
            })
    });
    let mut single_done = false;

    loop {
        let file_path = if single_file {
            if single_done {
                break;
            }
            single_done = true;
            base_path.clone()
        } else {
            let Some(next_entry) = walker.as_mut().and_then(Iterator::next) else {
                break;
            };
            let Ok(entry) = next_entry else {
                continue;
            };
            if !entry.file_type().is_file() {
                continue;
            }
            entry.into_path()
        };

        if !matches_optional_filters(&file_path, glob_filter.as_ref(), file_type) {
            continue;
        }

        let Some(file_contents) = read_text_file_for_grep(&file_path) else {
            continue;
        };

        if output_mode == "count" {
            let count = regex.find_iter(&file_contents).count();
            if count > 0 {
                filenames.push(file_path.to_string_lossy().into_owned());
                total_matches += count;
            }
            continue;
        }

        if output_mode == "files_with_matches" {
            if file_contents.lines().any(|line| regex.is_match(line)) {
                filenames.push(file_path.to_string_lossy().into_owned());
                if stop_after_files.is_some_and(|limit| filenames.len() >= limit) {
                    break;
                }
            }
            continue;
        }

        if output_mode == "content" && before_ctx == 0 && after_ctx == 0 {
            let mut file_matched = false;
            let mut path_display: Option<String> = None;
            let mut hit_line_cap = false;
            for (index, line) in file_contents.lines().enumerate() {
                if regex.is_match(line) {
                    total_matches += 1;
                    file_matched = true;
                    let display = path_display
                        .get_or_insert_with(|| file_path.to_string_lossy().into_owned());
                    if show_line_numbers {
                        content_lines.push(format!("{display}:{}:{line}", index + 1));
                    } else {
                        content_lines.push(format!("{display}:{line}"));
                    }
                    if stop_after_lines.is_some_and(|limit| content_lines.len() >= limit) {
                        hit_line_cap = true;
                        break;
                    }
                }
            }
            if file_matched {
                filenames
                    .push(path_display.unwrap_or_else(|| file_path.to_string_lossy().into_owned()));
            }
            if hit_line_cap {
                break;
            }
            continue;
        }

        if !regex.is_match(&file_contents) {
            continue;
        }

        let lines: Vec<&str> = file_contents.lines().collect();
        let mut matched_lines = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if regex.is_match(line) {
                total_matches += 1;
                matched_lines.push(index);
            }
        }

        if matched_lines.is_empty() {
            continue;
        }

        let display = file_path.to_string_lossy().into_owned();
        let mut hit_line_cap = false;
        if output_mode == "content" {
            let mut last_emitted: Option<usize> = None;
            for index in matched_lines {
                let start = index
                    .saturating_sub(before_ctx)
                    .max(last_emitted.map_or(0, |last| last + 1));
                let end = (index + after_ctx + 1).min(lines.len());
                for (current, line) in lines.iter().enumerate().take(end).skip(start) {
                    if show_line_numbers {
                        content_lines.push(format!("{display}:{}:{line}", current + 1));
                    } else {
                        content_lines.push(format!("{display}:{line}"));
                    }
                    last_emitted = Some(current);
                    if stop_after_lines.is_some_and(|limit| content_lines.len() >= limit) {
                        hit_line_cap = true;
                        break;
                    }
                }
                if hit_line_cap {
                    break;
                }
            }
        }
        filenames.push(display);
        if hit_line_cap {
            break;
        }
    }

    let (filenames, applied_limit, applied_offset) =
        apply_limit(filenames, input.head_limit, input.offset);
    let content_output = if output_mode == "content" {
        let (lines, limit, offset) = apply_limit(content_lines, input.head_limit, input.offset);
        return Ok(GrepSearchOutput {
            mode: Some(output_mode),
            num_files: filenames.len(),
            filenames,
            num_lines: Some(lines.len()),
            content: Some(lines.join("\n")),
            num_matches: None,
            applied_limit: limit,
            applied_offset: offset,
        });
    } else {
        None
    };

    Ok(GrepSearchOutput {
        mode: Some(output_mode.clone()),
        num_files: filenames.len(),
        filenames,
        content: content_output,
        num_lines: None,
        num_matches: (output_mode == "count").then_some(total_matches),
        applied_limit,
        applied_offset,
    })
}

fn matches_optional_filters(
    path: &Path,
    glob_filter: Option<&Pattern>,
    file_type: Option<&str>,
) -> bool {
    if let Some(glob_filter) = glob_filter {
        let path_string = path.to_string_lossy();
        if !glob_filter.matches(&path_string) && !glob_filter.matches_path(path) {
            return false;
        }
    }

    if let Some(file_type) = file_type {
        let extension = path.extension().and_then(|extension| extension.to_str());
        if extension != Some(file_type) {
            return false;
        }
    }

    true
}

fn apply_limit<T>(
    items: Vec<T>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> (Vec<T>, Option<usize>, Option<usize>) {
    let offset_value = offset.unwrap_or(0);
    let mut items = items.into_iter().skip(offset_value).collect::<Vec<_>>();
    let explicit_limit = limit.unwrap_or(250);
    if explicit_limit == 0 {
        return (items, None, (offset_value > 0).then_some(offset_value));
    }

    let truncated = items.len() > explicit_limit;
    items.truncate(explicit_limit);
    (
        items,
        truncated.then_some(explicit_limit),
        (offset_value > 0).then_some(offset_value),
    )
}

fn make_patch(original: &str, updated: &str) -> Vec<StructuredPatchHunk> {
    const CONTEXT_LINES: usize = 3;
    let old_all: Vec<&str> = original.lines().collect();
    let new_all: Vec<&str> = updated.lines().collect();

    let mut prefix = 0usize;
    let min_len = old_all.len().min(new_all.len());
    while prefix < min_len && old_all[prefix] == new_all[prefix] {
        prefix += 1;
    }

    if prefix == old_all.len() && prefix == new_all.len() {
        return Vec::new();
    }

    let mut suffix = 0usize;
    let max_suffix = min_len.saturating_sub(prefix);
    while suffix < max_suffix
        && old_all[old_all.len() - 1 - suffix] == new_all[new_all.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx_before = prefix.min(CONTEXT_LINES);
    let ctx_after = suffix.min(CONTEXT_LINES);
    let hunk_old_start = prefix - ctx_before;
    let hunk_old_end = old_all.len() - suffix + ctx_after;
    let hunk_new_start = prefix - ctx_before;
    let hunk_new_end = new_all.len() - suffix + ctx_after;

    let mut lines = Vec::with_capacity(
        ctx_before
            + ctx_after
            + (old_all.len() - suffix - prefix)
            + (new_all.len() - suffix - prefix),
    );
    for line in &old_all[hunk_old_start..prefix] {
        lines.push(format!(" {line}"));
    }
    for line in &old_all[prefix..old_all.len() - suffix] {
        lines.push(format!("-{line}"));
    }
    for line in &new_all[prefix..new_all.len() - suffix] {
        lines.push(format!("+{line}"));
    }
    for line in &old_all[old_all.len() - suffix..hunk_old_end] {
        lines.push(format!(" {line}"));
    }

    vec![StructuredPatchHunk {
        old_start: hunk_old_start + 1,
        old_lines: hunk_old_end - hunk_old_start,
        new_start: hunk_new_start + 1,
        new_lines: hunk_new_end - hunk_new_start,
        lines,
    }]
}

fn normalize_path_in(cwd: &Path, path: &str) -> io::Result<PathBuf> {
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        cwd.join(path)
    };
    candidate.canonicalize()
}

fn normalize_path_allow_missing_in(cwd: &Path, path: &str) -> PathBuf {
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        cwd.join(path)
    };

    if let Ok(canonical) = candidate.canonicalize() {
        return canonical;
    }

    if let Some(parent) = candidate.parent() {
        let canonical_parent = parent
            .canonicalize()
            .unwrap_or_else(|_| parent.to_path_buf());
        if let Some(name) = candidate.file_name() {
            return canonical_parent.join(name);
        }
    }

    candidate
}

/// Resolves `raw_path` relative to `root` and rejects path traversal (`..`),
/// external absolute paths, and symlinks pointing outside `root`.
/// For files that do not exist yet, the deepest existing ancestor is
/// canonicalized so a symlinked parent cannot bypass the boundary check.
pub fn resolve_within_root(root: &Path, raw_path: &str) -> io::Result<PathBuf> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path must not be empty",
        ));
    }
    let canonical_root = root.canonicalize()?;
    let candidate = if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        canonical_root.join(trimmed)
    };
    let lexical = normalize_lexical_components(&candidate);
    if !path_within_root(&lexical, &canonical_root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("path escapes project root: {trimmed}"),
        ));
    }

    if let Ok(canonical_target) = candidate.canonicalize() {
        if !path_within_root(&canonical_target, &canonical_root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("path symlink escapes project root: {trimmed}"),
            ));
        }
        return Ok(canonical_target);
    }

    // Target does not exist yet: canonicalize the deepest existing ancestor
    // and re-append the remaining non-existent tail components.
    let mut existing = lexical.as_path();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }
    let mut resolved = existing
        .canonicalize()
        .unwrap_or_else(|_| existing.to_path_buf());
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    if !path_within_root(&resolved, &canonical_root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("path ancestor symlink escapes project root: {trimmed}"),
        ));
    }
    Ok(resolved)
}

fn normalize_lexical_components(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn path_within_root(candidate: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let cand_s = candidate.to_string_lossy().to_ascii_lowercase();
        let root_s = root.to_string_lossy().to_ascii_lowercase();
        cand_s == root_s
            || cand_s
                .strip_prefix(&root_s)
                .is_some_and(|rest| rest.starts_with('\\') || rest.starts_with('/'))
    }
    #[cfg(not(windows))]
    {
        candidate.starts_with(root)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{edit_file, glob_search, grep_search, read_file, write_file, GrepSearchInput};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should move forward")
            .as_nanos();
        std::env::temp_dir().join(format!("toy-native-{name}-{unique}"))
    }

    #[test]
    fn reads_and_writes_files() {
        let path = temp_path("read-write.txt");
        let write_output = write_file(path.to_string_lossy().as_ref(), "one\ntwo\nthree")
            .expect("write should succeed");
        assert_eq!(write_output.kind, "create");

        let read_output = read_file(path.to_string_lossy().as_ref(), Some(1), Some(1))
            .expect("read should succeed");
        assert_eq!(read_output.file.content, "two");
    }

    #[test]
    fn read_slices_preserve_line_endings_offsets_and_empty_lines() {
        let path = temp_path("line-slices.txt");
        for (source, offset, limit, expected, count, start, total) in [
            ("", None, None, "", 0, 1, 0),
            ("\n", None, None, "", 1, 1, 1),
            ("一\r\n\r\n三\r\n", None, None, "一\n\n三", 3, 1, 3),
            ("一\r\n\r\n三\r\n", Some(1), Some(1), "", 1, 2, 3),
            ("one\ntwo\nthree", Some(1), Some(1), "two", 1, 2, 3),
            ("one\ntwo\n", Some(1), None, "two", 1, 2, 2),
            ("one\ntwo\n", Some(1), Some(0), "", 0, 2, 2),
            ("one\ntwo\n", Some(99), Some(1), "", 0, 3, 2),
            ("one\ntwo", Some(1), Some(usize::MAX), "two", 1, 2, 2),
            ("a\rb\r", None, None, "a\rb\r", 1, 1, 1),
        ] {
            fs::write(&path, source).unwrap();
            let output = read_file(path.to_str().unwrap(), offset, limit).unwrap();
            assert_eq!(
                (
                    output.file.content.as_str(),
                    output.file.num_lines,
                    output.file.start_line,
                    output.file.total_lines
                ),
                (expected, count, start, total),
                "source={source:?}, offset={offset:?}, limit={limit:?}",
            );
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn read_slices_still_reject_invalid_utf8_outside_the_requested_lines() {
        let path = temp_path("invalid-utf8.txt");
        fs::write(&path, b"valid\n\xff\n").unwrap();
        for (offset, limit) in [(0, 1), (0, 0), (99, 1)] {
            let error = read_file(path.to_str().unwrap(), Some(offset), Some(limit)).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn reads_a_small_slice_of_a_large_file_with_an_exact_total() {
        use std::io::Write;

        let path = temp_path("large-slice.txt");
        let mut writer = std::io::BufWriter::new(fs::File::create(&path).unwrap());
        for number in 0..100_000 {
            writeln!(writer, "line {number}").unwrap();
        }
        drop(writer);
        let output = read_file(path.to_str().unwrap(), Some(99_990), Some(2)).unwrap();
        assert_eq!(output.file.content, "line 99990\nline 99991");
        assert_eq!(output.file.num_lines, 2);
        assert_eq!(output.file.start_line, 99_991);
        assert_eq!(output.file.total_lines, 100_000);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn edits_file_contents() {
        let path = temp_path("edit.txt");
        write_file(path.to_string_lossy().as_ref(), "alpha beta alpha")
            .expect("initial write should succeed");
        let output = edit_file(path.to_string_lossy().as_ref(), "alpha", "omega", true)
            .expect("edit should succeed");
        assert!(output.replace_all);
    }

    #[test]
    fn ambiguous_edit_requires_replace_all_and_preserves_the_original_on_failure() {
        let path = temp_path("ambiguous-edit.txt");
        let original = "重复文本\n重复文本\n";
        fs::write(&path, original).unwrap();
        let result = edit_file(path.to_str().unwrap(), "重复文本", "新文本", false);
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        edit_file(path.to_str().unwrap(), "重复文本", "新文本", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "新文本\n新文本\n");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn empty_edit_target_is_rejected_without_modifying_the_file() {
        let path = temp_path("empty-edit.txt");
        fs::write(&path, "original").unwrap();
        for replace_all in [false, true] {
            let result = edit_file(path.to_str().unwrap(), "", "inserted", replace_all);
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
            assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn globs_and_greps_directory() {
        let dir = temp_path("search-dir");
        std::fs::create_dir_all(&dir).expect("directory should be created");
        let file = dir.join("demo.rs");
        write_file(
            file.to_string_lossy().as_ref(),
            "fn main() {\n println!(\"hello\");\n}\n",
        )
        .expect("file write should succeed");

        let globbed = glob_search("**/*.rs", Some(dir.to_string_lossy().as_ref()))
            .expect("glob should succeed");
        assert_eq!(globbed.num_files, 1);

        let grep_output = grep_search(&GrepSearchInput {
            pattern: String::from("hello"),
            path: Some(dir.to_string_lossy().into_owned()),
            glob: Some(String::from("**/*.rs")),
            output_mode: Some(String::from("content")),
            before: None,
            after: None,
            context_short: None,
            context: None,
            line_numbers: Some(true),
            case_insensitive: Some(false),
            file_type: None,
            head_limit: Some(10),
            offset: Some(0),
            multiline: Some(false),
        })
        .expect("grep should succeed");
        assert!(grep_output.content.unwrap_or_default().contains("hello"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn search_skips_ignored_dirs_and_binary_files_and_patch_is_minimal() {
        let dir = temp_path("search-prune");
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join(".git").join("hidden.rs"), "needle\n").unwrap();
        fs::write(dir.join("target").join("build.rs"), "needle\n").unwrap();
        fs::write(dir.join("src").join("bin.dat"), b"needle\0binary\n").unwrap();
        fs::write(dir.join("src").join("keep.rs"), "line1\nneedle\nline3\n").unwrap();

        let globbed = super::glob_search_in(&dir, "**/*.rs", None).unwrap();
        assert_eq!(globbed.num_files, 1);
        assert!(globbed.filenames[0].ends_with("keep.rs"));

        let grepped = super::grep_search_in(
            &dir,
            &GrepSearchInput {
                pattern: String::from("needle"),
                path: None,
                glob: None,
                output_mode: Some(String::from("files_with_matches")),
                before: None,
                after: None,
                context_short: None,
                context: None,
                line_numbers: None,
                case_insensitive: None,
                file_type: None,
                head_limit: None,
                offset: None,
                multiline: None,
            },
        )
        .unwrap();
        assert_eq!(grepped.num_files, 1);
        assert!(grepped.filenames[0].ends_with("keep.rs"));

        let long_before = (1..=50)
            .map(|n| format!("row-{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let long_after = long_before.replace("row-25", "row-25-edited");
        let hunks = super::make_patch(&long_before, &long_after);
        assert_eq!(hunks.len(), 1);
        assert!(
            hunks[0].lines.len() <= 10,
            "minimal patch should only include changed lines plus context, got {}",
            hunks[0].lines.len()
        );
        assert!(hunks[0].lines.iter().any(|l| l == "-row-25"));
        assert!(hunks[0].lines.iter().any(|l| l == "+row-25-edited"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn read_file_in_bounded_caps_output_and_long_utf8_lines() {
        let dir = temp_path("bounded-read");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("minified.txt");
        let content = format!("{}\nsecond-line\nthird-line\n", "汉".repeat(30));
        fs::write(&file, &content).unwrap();

        let output = super::read_file_in_bounded(&dir, "minified.txt", None, None, 55, 20).unwrap();
        assert!(output.file.truncated);
        assert_eq!(output.file.total_lines, 3);
        assert!(output.file.content.contains("[line truncated; 90 bytes]"));
        assert!(output.file.num_lines >= 1 && output.file.num_lines < 3);

        let full =
            super::read_file_in_bounded(&dir, "minified.txt", Some(1), Some(2), 100, 100).unwrap();
        assert!(!full.file.truncated);
        assert_eq!(full.file.content, "second-line\nthird-line");
        assert_eq!(full.file.total_lines, 3);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn resolve_within_root_blocks_traversal_and_symlink_escapes() {
        let base = temp_path("root-guard");
        let root = base.join("project");
        let outside = base.join("outside");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let inside_file = root.join("src").join("lib.rs");
        let outside_file = outside.join("secret.txt");
        fs::write(&inside_file, "ok").unwrap();
        fs::write(&outside_file, "secret").unwrap();

        let canonical_root = root.canonicalize().unwrap();
        assert_eq!(
            super::resolve_within_root(&root, "src/lib.rs").unwrap(),
            canonical_root.join("src").join("lib.rs")
        );
        assert_eq!(
            super::resolve_within_root(&root, "src/new/nested.rs").unwrap(),
            canonical_root.join("src").join("new").join("nested.rs")
        );
        assert_eq!(
            super::resolve_within_root(&root, "../outside/secret.txt")
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            super::resolve_within_root(&root, outside_file.to_str().unwrap())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            super::resolve_within_root(&root, "   ").unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );

        #[cfg(unix)]
        {
            let link = root.join("escape_link");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert_eq!(
                super::resolve_within_root(&root, "escape_link/secret.txt")
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::PermissionDenied
            );
            assert_eq!(
                super::resolve_within_root(&root, "escape_link/future.txt")
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }

        let _ = fs::remove_dir_all(base);
    }
}

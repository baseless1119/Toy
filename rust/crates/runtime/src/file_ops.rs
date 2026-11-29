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

pub fn read_file(
    path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
) -> io::Result<ReadFileOutput> {
    let absolute_path = normalize_path(path)?;
    let mut reader = BufReader::new(fs::File::open(&absolute_path)?);
    let start = offset.unwrap_or(0);
    let limit = limit.unwrap_or(usize::MAX);
    let mut selected = String::new();
    let mut line = String::new();
    let mut total_lines = 0;
    let mut num_lines = 0;
    // Keep only the requested slice and one reusable line buffer. Scan the
    // remaining lines for totalLines and UTF-8 validation, as before.
    while reader.read_line(&mut line)? != 0 {
        if total_lines >= start && num_lines < limit {
            if line.ends_with('\n') {
                line.pop();
                if line.ends_with('\r') {
                    line.pop();
                }
            }
            if num_lines > 0 {
                selected.push('\n');
            }
            selected.push_str(&line);
            num_lines += 1;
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
        },
    })
}

pub fn write_file(path: &str, content: &str) -> io::Result<WriteFileOutput> {
    let absolute_path = normalize_path_allow_missing(path)?;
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
    let absolute_path = normalize_path(path)?;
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
    if !original_file.contains(old_string) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "old_string not found in file",
        ));
    }

    if !replace_all && original_file.matches(old_string).take(2).count() > 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "old_string matches multiple locations; provide more context or use replace_all",
        ));
    }

    let updated = if replace_all {
        original_file.replace(old_string, new_string)
    } else {
        original_file.replacen(old_string, new_string, 1)
    };
    fs::write(&absolute_path, &updated)?;

    Ok(EditFileOutput {
        file_path: absolute_path.to_string_lossy().into_owned(),
        old_string: old_string.to_owned(),
        new_string: new_string.to_owned(),
        original_file: original_file.clone(),
        structured_patch: make_patch(&original_file, &updated),
        user_modified: false,
        replace_all,
        git_diff: None,
    })
}

pub fn glob_search(pattern: &str, path: Option<&str>) -> io::Result<GlobSearchOutput> {
    let started = Instant::now();
    let base_dir = path
        .map(normalize_path)
        .transpose()?
        .unwrap_or(std::env::current_dir()?);
    let search_pattern = if Path::new(pattern).is_absolute() {
        pattern.to_owned()
    } else {
        base_dir.join(pattern).to_string_lossy().into_owned()
    };

    let mut matches = Vec::new();
    let entries = glob::glob(&search_pattern)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
    for entry in entries.flatten() {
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

#[allow(clippy::too_many_lines)]
pub fn grep_search(input: &GrepSearchInput) -> io::Result<GrepSearchOutput> {
    let base_path = input
        .path
        .as_deref()
        .map(normalize_path)
        .transpose()?
        .unwrap_or(std::env::current_dir()?);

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

    let before_ctx = input.before.unwrap_or(context);
    let after_ctx = input.after.unwrap_or(context);
    let show_line_numbers = input.line_numbers.unwrap_or(true);

    let single_file = base_path.is_file();
    let mut walker = (!single_file).then(|| WalkDir::new(&base_path).into_iter());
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
            let entry = next_entry.map_err(|error| io::Error::other(error.to_string()))?;
            if !entry.file_type().is_file() {
                continue;
            }
            entry.into_path()
        };

        if !matches_optional_filters(&file_path, glob_filter.as_ref(), file_type) {
            continue;
        }

        let Ok(file_contents) = fs::read_to_string(&file_path) else {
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
                }
            }
            if file_matched {
                filenames
                    .push(path_display.unwrap_or_else(|| file_path.to_string_lossy().into_owned()));
            }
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
        if output_mode == "content" {
            for index in matched_lines {
                let start = index.saturating_sub(before_ctx);
                let end = (index + after_ctx + 1).min(lines.len());
                for (current, line) in lines.iter().enumerate().take(end).skip(start) {
                    if show_line_numbers {
                        content_lines.push(format!("{display}:{}:{line}", current + 1));
                    } else {
                        content_lines.push(format!("{display}:{line}"));
                    }
                }
            }
        }
        filenames.push(display);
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
    let mut lines = Vec::new();
    let mut old_lines = 0usize;
    for line in original.lines() {
        lines.push(format!("-{line}"));
        old_lines += 1;
    }
    let mut new_lines = 0usize;
    for line in updated.lines() {
        lines.push(format!("+{line}"));
        new_lines += 1;
    }

    vec![StructuredPatchHunk {
        old_start: 1,
        old_lines,
        new_start: 1,
        new_lines,
        lines,
    }]
}

fn normalize_path(path: &str) -> io::Result<PathBuf> {
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        std::env::current_dir()?.join(path)
    };
    candidate.canonicalize()
}

fn normalize_path_allow_missing(path: &str) -> io::Result<PathBuf> {
    let candidate = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        std::env::current_dir()?.join(path)
    };

    if let Ok(canonical) = candidate.canonicalize() {
        return Ok(canonical);
    }

    if let Some(parent) = candidate.parent() {
        let canonical_parent = parent
            .canonicalize()
            .unwrap_or_else(|_| parent.to_path_buf());
        if let Some(name) = candidate.file_name() {
            return Ok(canonical_parent.join(name));
        }
    }

    Ok(candidate)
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
    }
}

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::session::{Session, SessionError};
use crate::SessionTree;

mod trace;

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);
const MAX_SUMMARY_CACHE_ENTRIES: usize = 2048;
const MAX_SEARCH_CACHE_ENTRIES: usize = 512;
const MAX_SEARCH_TEXT_BYTES: usize = 128 * 1024;
const SNIPPET_BEFORE_CHARS: usize = 18;
const SNIPPET_AFTER_CHARS: usize = 34;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionStamps {
    tree: Option<FileStamp>,
    linear: Option<FileStamp>,
    title: Option<FileStamp>,
}

#[derive(Debug, Clone)]
struct CachedSessionSummary {
    stamps: SessionStamps,
    summary: SessionSummary,
}

#[derive(Debug, Clone)]
struct CachedSessionSearchText {
    stamps: SessionStamps,
    text: String,
}

static SESSION_SUMMARY_CACHE: LazyLock<RwLock<HashMap<PathBuf, CachedSessionSummary>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));
static SESSION_SEARCH_CACHE: LazyLock<RwLock<HashMap<PathBuf, CachedSessionSearchText>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileStamp {
        modified: metadata.modified().ok(),
        len: metadata.len(),
    })
}

fn session_file_stamps(linear_path: &Path) -> SessionStamps {
    let tree_stamp = session_tree_path_for(linear_path)
        .ok()
        .and_then(|tree_path| file_stamp(&tree_path));
    SessionStamps {
        tree: tree_stamp,
        linear: file_stamp(linear_path),
        title: file_stamp(&linear_path.with_extension("title")),
    }
}

fn summary_from_session(id: String, session: &Session) -> SessionSummary {
    let updated_at = session
        .meta
        .updated_at
        .or(session.meta.created_at)
        .unwrap_or_default();
    SessionSummary {
        id,
        title: session.title(),
        message_count: session.messages.len(),
        updated_at,
        parent_id: session.meta.parent_id.clone(),
        fork_index: session.meta.fork_index,
        pinned: session.meta.pinned,
        tags: session.meta.tags.clone(),
    }
}

fn cache_session_summary(linear_path: PathBuf, stamps: SessionStamps, summary: SessionSummary) {
    if let Ok(mut cache) = SESSION_SUMMARY_CACHE.write() {
        if cache.len() >= MAX_SUMMARY_CACHE_ENTRIES && !cache.contains_key(&linear_path) {
            cache.clear();
        }
        cache.insert(linear_path, CachedSessionSummary { stamps, summary });
    }
}

fn cache_session_search_text(linear_path: PathBuf, stamps: SessionStamps, text: String) {
    if let Ok(mut cache) = SESSION_SEARCH_CACHE.write() {
        if cache.len() >= MAX_SEARCH_CACHE_ENTRIES && !cache.contains_key(&linear_path) {
            cache.clear();
        }
        cache.insert(linear_path, CachedSessionSearchText { stamps, text });
    }
}

fn invalidate_summary_cache(linear_path: &Path) {
    if let Ok(mut cache) = SESSION_SUMMARY_CACHE.write() {
        cache.remove(linear_path);
    }
    if let Ok(mut cache) = SESSION_SEARCH_CACHE.write() {
        cache.remove(linear_path);
    }
}

#[must_use]
pub fn sessions_dir(project_root: &Path) -> PathBuf {
    project_root.join(".toy").join("sessions")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub message_count: usize,
    pub updated_at: i64,
    pub parent_id: Option<String>,
    pub fork_index: Option<usize>,
    pub pinned: bool,
    pub tags: Vec<String>,
}

fn collect_session_ids(dir: &Path) -> Result<BTreeSet<String>, SessionError> {
    let mut ids = BTreeSet::new();
    if !dir.is_dir() {
        return Ok(ids);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let id = name
            .strip_suffix(".tree.json")
            .or_else(|| name.strip_suffix(".json"))
            .unwrap_or_default();
        if validate_session_id(id).is_ok() {
            ids.insert(id.to_owned());
        }
    }
    Ok(ids)
}

fn searchable_session_text(session: &Session) -> String {
    let mut out = String::new();
    for message in session.archived.iter().chain(session.messages.iter()) {
        if message.role == crate::session::MessageRole::Tool {
            continue;
        }
        for block in &message.blocks {
            let crate::session::ContentBlock::Text { text } = block else {
                continue;
            };
            for word in text.split_whitespace() {
                let extra = usize::from(!out.is_empty()) + word.len();
                if out.len().saturating_add(extra) > MAX_SEARCH_TEXT_BYTES {
                    return out;
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(word);
            }
        }
    }
    out
}

fn snippet_from_text(haystack: &str, query_lower: &str) -> Option<String> {
    if haystack.is_empty() || query_lower.is_empty() {
        return None;
    }
    let lower = haystack.to_lowercase();
    let (match_byte, _) = lower.match_indices(query_lower).next()?;
    let match_char = lower[..match_byte].chars().count();
    let query_chars = query_lower.chars().count();
    let chars: Vec<char> = haystack.chars().collect();
    let total = chars.len();
    let start = match_char.saturating_sub(SNIPPET_BEFORE_CHARS).min(total);
    let end = match_char
        .saturating_add(query_chars)
        .saturating_add(SNIPPET_AFTER_CHARS)
        .min(total);
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    for ch in &chars[start..end] {
        snippet.push(*ch);
    }
    if end < total {
        snippet.push('…');
    }
    Some(snippet)
}

/// Extracts a concise single-line snippet from a session's conversation text
/// (including archived messages) when it matches `query` case-insensitively.
#[must_use]
pub fn extract_session_search_snippet(session: &Session, query: &str) -> Option<String> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return None;
    }
    let text = searchable_session_text(session);
    snippet_from_text(&text, &query_lower)
}

/// Searches persisted session message bodies inside `project_root` using a
/// stamp-validated bounded cache, returning `session_id -> snippet` hits.
pub fn search_session_contents(
    project_root: &Path,
    query: &str,
) -> Result<HashMap<String, String>, SessionError> {
    let query_lower = query.trim().to_lowercase();
    let mut hits = HashMap::new();
    if query_lower.is_empty() {
        return Ok(hits);
    }
    let dir = sessions_dir(project_root);
    let ids = collect_session_ids(&dir)?;
    for id in ids {
        let linear_path = dir.join(format!("{id}.json"));
        let stamps = session_file_stamps(&linear_path);
        let cached_text = SESSION_SEARCH_CACHE.read().ok().and_then(|cache| {
            cache
                .get(&linear_path)
                .filter(|entry| entry.stamps == stamps)
                .map(|entry| entry.text.clone())
        });
        let text = if let Some(text) = cached_text {
            text
        } else {
            let Ok((session, _)) = load_session_state(project_root, &id) else {
                invalidate_summary_cache(&linear_path);
                continue;
            };
            let text = searchable_session_text(&session);
            cache_session_search_text(linear_path, stamps, text.clone());
            text
        };
        if let Some(snippet) = snippet_from_text(&text, &query_lower) {
            hits.insert(id, snippet);
        }
    }
    Ok(hits)
}

pub fn list_sessions(project_root: &Path) -> Result<Vec<SessionSummary>, SessionError> {
    let dir = sessions_dir(project_root);
    let mut summaries = Vec::new();
    let ids = collect_session_ids(&dir)?;
    for id in ids {
        let linear_path = dir.join(format!("{id}.json"));
        let stamps = session_file_stamps(&linear_path);
        if let Ok(cache) = SESSION_SUMMARY_CACHE.read() {
            if let Some(cached) = cache.get(&linear_path) {
                if cached.stamps == stamps {
                    summaries.push(cached.summary.clone());
                    continue;
                }
            }
        }
        let Ok((session, _)) = load_session_state(project_root, &id) else {
            invalidate_summary_cache(&linear_path);
            continue;
        };
        let summary = summary_from_session(id, &session);
        cache_session_summary(linear_path, stamps, summary.clone());
        summaries.push(summary);
    }
    summaries.sort_by(|a, b| {
        (!a.pinned, std::cmp::Reverse(a.updated_at), &a.id).cmp(&(
            !b.pinned,
            std::cmp::Reverse(b.updated_at),
            &b.id,
        ))
    });
    Ok(summaries)
}

/// Pins or unpins a persisted session without modifying its conversation history.
pub fn set_session_pinned(project_root: &Path, id: &str, pinned: bool) -> Result<(), SessionError> {
    let (mut session, mut tree) = load_session_state(project_root, id)?;
    if session.meta.pinned == pinned {
        return Ok(());
    }
    session.meta.pinned = pinned;
    tree.update_metadata(session.meta)?;
    save_session_state(project_root, id, &mut tree)?;
    Ok(())
}

pub fn load_session(project_root: &Path, id: &str) -> Result<Session, SessionError> {
    Session::load_from_path(session_path(project_root, id)?)
}

pub fn session_tree_path(project_root: &Path, id: &str) -> Result<PathBuf, SessionError> {
    validate_session_id(id)?;
    Ok(sessions_dir(project_root).join(format!("{id}.tree.json")))
}

pub fn load_session_tree(project_root: &Path, id: &str) -> Result<SessionTree, SessionError> {
    let path = session_tree_path(project_root, id)?;
    let value = fs::read_to_string(path)?;
    SessionTree::from_json(&value).map_err(|error| SessionError::Format(error.to_string()))
}

/// Loads a persisted tree, or migrates the legacy linear session on first use.
/// The migration is written atomically so subsequent reads use the tree file.
pub fn load_or_migrate_session_tree(
    project_root: &Path,
    id: &str,
) -> Result<SessionTree, SessionError> {
    let tree = match load_session_tree(project_root, id) {
        Ok(tree) if tree.has_baseline() => return Ok(tree),
        Ok(mut tree) => {
            tree.hydrate_legacy(&load_session(project_root, id)?)?;
            tree
        }
        Err(SessionError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            SessionTree::from_linear_session(&load_session(project_root, id)?)
        }
        Err(error) => return Err(error),
    };
    save_session_tree(project_root, id, &tree)?;
    Ok(tree)
}

/// Loads authoritative tree state, falling back only when the tree is absent.
/// Old display trees require their matching linear companion for hydration.
/// This read-only operation does not persist a migration or repair an export.
pub fn load_session_state(
    project_root: &Path,
    id: &str,
) -> Result<(Session, SessionTree), SessionError> {
    let path = session_path(project_root, id)?;
    let (mut session, mut tree) = load_session_state_from_path(&path)?;
    if let Some(title) = saved_title(&path)? {
        session.meta.title = Some(title);
        tree.update_metadata(session.meta.clone())?;
    }
    Ok((session, tree))
}

/// Saves the tree first and then its legacy linear export. A stale/missing
/// export is recoverable via `load_session_state`; this is NOT a two-file
/// transaction, power-loss guarantee, or multi-writer synchronization primitive.
/// The caller must serialize writers for the same session id.
pub fn save_session_state(
    project_root: &Path,
    id: &str,
    tree: &mut SessionTree,
) -> Result<Session, SessionError> {
    let path = session_path(project_root, id)?;
    let title_override = saved_title(&path)?;
    let session = save_session_state_to_path_with_title(&path, tree, title_override)?;
    let stamps = session_file_stamps(&path);
    let summary = summary_from_session(id.to_owned(), &session);
    if let Ok(mut cache) = SESSION_SEARCH_CACHE.write() {
        cache.remove(&path);
    }
    cache_session_summary(path, stamps, summary);
    Ok(session)
}

/// JSON exports use a neighboring `<stem>.tree.json`. Other legacy filenames
/// use a private neighboring directory to avoid sidecar extension collisions.
/// A tree filename is reserved and cannot itself be a linear export target.
pub fn session_tree_path_for(path: &Path) -> Result<PathBuf, SessionError> {
    let name = path
        .file_name()
        .ok_or_else(|| SessionError::Format("session path has no filename".into()))?;
    if name
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".tree.json")
    {
        return Err(SessionError::Format(
            "use the linear session path, not its .tree.json sidecar".into(),
        ));
    }
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Ok(path.with_extension("tree.json"));
    }
    let mut sidecar = name.to_os_string();
    sidecar.push(".tree.json");
    Ok(file_parent(path).join(".toy-session-trees").join(sidecar))
}

pub fn load_session_state_from_path(path: &Path) -> Result<(Session, SessionTree), SessionError> {
    let tree_path = session_tree_path_for(path)?;
    let tree = match fs::read_to_string(tree_path) {
        Ok(value) => {
            let mut tree = SessionTree::from_json(&value)
                .map_err(|error| SessionError::Format(error.to_string()))?;
            if !tree.has_baseline() {
                tree.hydrate_legacy(&Session::load_from_path(path)?)?;
            }
            tree
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            SessionTree::from_linear_session(&Session::load_from_path(path)?)
        }
        Err(error) => return Err(error.into()),
    };
    let session = tree.restore_session()?;
    crate::conversation::validate_branch_context(&session)?;
    Ok((session, tree))
}

pub fn save_session_state_to_path(
    path: &Path,
    tree: &mut SessionTree,
) -> Result<Session, SessionError> {
    save_session_state_to_path_with_title(path, tree, None)
}

fn save_session_state_to_path_with_title(
    path: &Path,
    tree: &mut SessionTree,
    title_override: Option<String>,
) -> Result<Session, SessionError> {
    let tree_path = session_tree_path_for(path)?;
    // `restore_session` validates the full tree once; avoid re-validating a
    // second/third time on metadata update and JSON serialization.
    let mut session = tree.restore_session()?;
    crate::conversation::validate_branch_context(&session)?;
    if let Some(title) = title_override {
        session.meta.title = Some(title);
    }
    update_session_meta(&mut session);
    tree.set_meta(&session)?;
    write_state_file(
        &tree_path,
        &tree
            .to_json_validated()
            .map_err(|error| SessionError::Format(error.to_string()))?,
    )?;
    write_state_file(path, &session.to_json().render())?;
    Ok(session)
}

fn saved_title(path: &Path) -> Result<Option<String>, SessionError> {
    match fs::read_to_string(path.with_extension("title")) {
        Ok(title) => Ok(Some(title)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn save_session_title(root: &Path, id: &str, title: &str) -> Result<(), SessionError> {
    let linear_path = session_path(root, id)?;
    write_state_file(&linear_path.with_extension("title"), title)?;
    invalidate_summary_cache(&linear_path);
    Ok(())
}

fn file_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn write_state_file(path: &Path, value: &str) -> Result<(), SessionError> {
    let parent = file_parent(path);
    trace::io("create_parent", path, None, fs::create_dir_all(parent))?;
    let sequence = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".session.{}.{sequence}.tmp", process::id()));
    if let Err(error) = trace::io(
        "write_temp",
        path,
        Some(&temp_path),
        fs::write(&temp_path, value),
    ) {
        let _ = fs::remove_file(&temp_path);
        return Err(error.into());
    }
    replace_session_file(&temp_path, path)
}

pub fn save_session_tree(
    project_root: &Path,
    id: &str,
    tree: &SessionTree,
) -> Result<(), SessionError> {
    let path = session_tree_path(project_root, id)?;
    let dir = sessions_dir(project_root);
    trace::io("create_parent", &path, None, fs::create_dir_all(&dir))?;
    let sequence = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = dir.join(format!(".{id}.{}.{sequence}.tree.json.tmp", process::id()));
    let value = tree
        .to_json()
        .map_err(|error| SessionError::Format(error.to_string()))?;
    if let Err(error) = trace::io(
        "write_temp",
        &path,
        Some(&temp_path),
        fs::write(&temp_path, value),
    ) {
        let _ = fs::remove_file(&temp_path);
        return Err(error.into());
    }
    replace_session_file(&temp_path, &path)?;
    if let Ok(linear_path) = session_path(project_root, id) {
        invalidate_summary_cache(&linear_path);
    }
    Ok(())
}

pub fn save_session(
    project_root: &Path,
    id: &str,
    session: &mut Session,
) -> Result<(), SessionError> {
    validate_session_id(id)?;
    update_session_meta(session);
    write_session_export(project_root, id, session)
}

fn write_session_export(
    project_root: &Path,
    id: &str,
    session: &Session,
) -> Result<(), SessionError> {
    let path = session_path(project_root, id)?;
    let dir = sessions_dir(project_root);
    trace::io("create_parent", &path, None, fs::create_dir_all(&dir))?;
    // Process id + sequence avoid temporary-file collisions, not lost updates.
    // Writers still need external serialization for a shared session id.
    // Both platforms use the standard library's native replacement operation.
    let sequence = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = dir.join(format!(".{id}.{}.{sequence}.json.tmp", process::id()));
    if let Err(error) = trace::io(
        "write_temp",
        &path,
        Some(&temp_path),
        fs::write(&temp_path, session.to_json().render()),
    ) {
        let _ = fs::remove_file(&temp_path);
        return Err(error.into());
    }
    replace_session_file(&temp_path, &path)?;
    invalidate_summary_cache(&path);
    Ok(())
}

fn update_session_meta(session: &mut Session) {
    let now = unix_timestamp();
    if session.meta.created_at.is_none() {
        session.meta.created_at = Some(now);
    }
    if session.meta.title.is_none() && !session.messages.is_empty() {
        session.meta.title = Some(session.title());
    }
    session.meta.updated_at = Some(now);
}

/// Replace using the standard library's file-replacement operation on both
/// platforms. Windows `std::fs::rename` supports replacing an existing file;
/// moving the destination aside first creates an unnecessary failure window
/// and can delete an unrelated `.json.previous` sibling. Sharing violations
/// remain errors: do not retry, remove the old checkpoint, or hide the OS code.
fn replace_session_file(temp_path: &Path, path: &Path) -> Result<(), SessionError> {
    let result = if path.is_dir() {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "session destination is a directory",
        ))
    } else {
        fs::rename(temp_path, path)
    };
    let result = trace::io("replace", path, Some(temp_path), result);
    if result.is_err() {
        let _ = trace::io(
            "cleanup_temp",
            path,
            Some(temp_path),
            fs::remove_file(temp_path),
        );
    }
    result.map_err(SessionError::Io)
}

pub fn create_session(
    project_root: &Path,
    parent: Option<(&str, usize)>,
) -> Result<(String, Session), SessionError> {
    let id = new_session_id();
    let now = unix_timestamp();
    let mut session = Session::new();
    session.meta.created_at = Some(now);
    session.meta.updated_at = Some(now);
    if let Some((parent_id, fork_index)) = parent {
        session.meta.parent_id = Some(parent_id.to_string());
        session.meta.fork_index = Some(fork_index);
    }
    save_session(project_root, &id, &mut session)?;
    Ok((id, session))
}

pub fn fork_session(
    project_root: &Path,
    parent_id: &str,
    message_count: Option<usize>,
) -> Result<(String, Session), SessionError> {
    let (parent, _) = load_session_state(project_root, parent_id)?;
    let fork_index = parent.clean_prefix_len(message_count.unwrap_or(parent.messages.len()));
    let child_id = new_session_id();
    let mut child = Session::new();
    child.meta.parent_id = Some(parent_id.to_string());
    child.meta.fork_index = Some(fork_index);
    child.messages = parent.messages.into_iter().take(fork_index).collect();
    child.archived = parent.archived;
    child.meta.title = parent.meta.title;
    let mut tree = SessionTree::from_linear_session(&child);
    let child = save_session_state(project_root, &child_id, &mut tree)?;
    Ok((child_id, child))
}

pub fn delete_session(project_root: &Path, id: &str) -> Result<(), SessionError> {
    let path = session_path(project_root, id)?;
    let title = path.with_extension("title");
    if title.exists() {
        fs::remove_file(title)?;
    }
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let tree_path = session_tree_path(project_root, id)?;
    if tree_path.exists() {
        fs::remove_file(tree_path)?;
    }
    invalidate_summary_cache(&path);
    Ok(())
}

#[must_use]
pub fn new_session_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let counter = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{:09}-{counter:04}", now.as_secs(), now.subsec_nanos())
}

fn session_path(project_root: &Path, id: &str) -> Result<PathBuf, SessionError> {
    validate_session_id(id)?;
    Ok(sessions_dir(project_root).join(format!("{id}.json")))
}

fn validate_session_id(id: &str) -> Result<(), SessionError> {
    let valid = !id.is_empty()
        && !id.contains("..")
        && !id.contains('/')
        && !id.contains('\\')
        && !id.contains(':')
        && !id.contains('\0')
        && !id.starts_with('.')
        && !id
            .rsplit_once('.')
            .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("tree"));
    if !valid {
        return Err(SessionError::Format(format!("invalid session id: {id}")));
    }
    Ok(())
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)]
mod tests {
    use super::{
        create_session, delete_session, fork_session, list_sessions, load_or_migrate_session_tree,
        load_session, new_session_id, save_session, session_tree_path, sessions_dir,
    };
    use crate::session::{ContentBlock, ConversationMessage};

    fn temp_root() -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let sequence = super::SESSION_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "toy-session-store-{}-{nanos}-{sequence}",
            std::process::id(),
        ))
    }

    #[test]
    fn creates_lists_and_deletes_sessions() {
        let root = temp_root();
        let (id, mut session) = create_session(&root, None).expect("create session");
        assert!(sessions_dir(&root).is_dir());
        assert!(!id.is_empty());

        session
            .messages
            .push(ConversationMessage::user_text("hello world"));
        save_session(&root, &id, &mut session).expect("save session");

        let listed = list_sessions(&root).expect("list sessions");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(listed[0].title, "hello world");
        assert_eq!(listed[0].message_count, 1);

        load_session(&root, &id).expect("load session");
        delete_session(&root, &id).expect("delete session");
        assert!(list_sessions(&root).expect("list sessions").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn replacement_preserves_unrelated_previous_file() {
        let root = temp_root();
        std::fs::create_dir(&root).expect("exclusive workspace");
        let path = root.join("session.json");
        let previous = path.with_extension("json.previous");
        std::fs::write(&path, "old checkpoint").unwrap();
        std::fs::write(&previous, "unrelated sibling").unwrap();
        super::write_state_file(&path, "new checkpoint").expect("replace checkpoint");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new checkpoint");
        assert_eq!(
            std::fs::read_to_string(previous).unwrap(),
            "unrelated sibling"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn replacement_ignores_unrelated_exclusive_previous_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root();
        std::fs::create_dir(&root).expect("exclusive workspace");
        let path = root.join("会话.json");
        let previous = path.with_extension("json.previous");
        std::fs::write(&path, "old checkpoint").unwrap();
        std::fs::write(&previous, "unrelated sibling").unwrap();
        let handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&previous)
            .unwrap();
        super::write_state_file(&path, "new checkpoint")
            .expect("an unrelated open sibling must not prevent saving");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new checkpoint");
        drop(handle);
        assert_eq!(
            std::fs::read_to_string(previous).unwrap(),
            "unrelated sibling"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn replacement_reports_locked_destination_without_losing_old_checkpoint() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root();
        std::fs::create_dir(&root).expect("exclusive workspace");
        let path = root.join("session.json");
        std::fs::write(&path, "old checkpoint").unwrap();
        let handle = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ, deliberately no FILE_SHARE_DELETE
            .open(&path)
            .unwrap();
        // Compare with this platform's replacement error, not a hard-coded
        // Win32 code: moving the old file aside and replacing it can report
        // different OS errors for the same deliberately held handle.
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, "probe checkpoint").unwrap();
        let expected = std::fs::rename(&temporary, &path).expect_err("locked native replacement");
        std::fs::remove_file(&temporary).unwrap();
        let error = super::write_state_file(&path, "new checkpoint").expect_err("locked target");
        let crate::session::SessionError::Io(error) = error else {
            panic!("expected original OS error");
        };
        assert!(
            expected.raw_os_error().is_some(),
            "native OS error retained"
        );
        assert_eq!(error.raw_os_error(), expected.raw_os_error());
        assert_eq!(error.kind(), expected.kind());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old checkpoint");
        assert_eq!(
            std::fs::read_dir(&root).unwrap().count(),
            1,
            "temporary file cleaned"
        );
        drop(handle);
        super::write_state_file(&path, "new checkpoint").expect("save after explicit unlock");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new checkpoint");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeated_save_replaces_session_without_leaving_temp_files() {
        let root = temp_root();
        let (id, mut session) = create_session(&root, None).expect("create session");
        session
            .messages
            .push(ConversationMessage::user_text("first"));
        save_session(&root, &id, &mut session).expect("first save");
        session
            .messages
            .push(ConversationMessage::user_text("second"));
        save_session(&root, &id, &mut session).expect("second save");

        let loaded = load_session(&root, &id).expect("load replaced session");
        assert_eq!(loaded.messages.len(), 2);
        let entries = std::fs::read_dir(sessions_dir(&root))
            .expect("read sessions")
            .collect::<Result<Vec<_>, _>>()
            .expect("read entries");
        assert!(entries.iter().all(|entry| {
            entry
                .path()
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| !name.ends_with(".json.tmp"))
        }));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn migrates_legacy_session_tree_on_first_load() {
        let root = temp_root();
        let (id, mut session) = create_session(&root, None).expect("create session");
        session
            .messages
            .push(ConversationMessage::user_text("legacy"));
        save_session(&root, &id, &mut session).expect("save session");
        let tree = load_or_migrate_session_tree(&root, &id).expect("migrate tree");
        assert_eq!(tree.active_entry_id(), Some("entry-1"));
        assert!(session_tree_path(&root, &id).expect("tree path").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn forks_copy_a_prefix_and_record_parent() {
        let root = temp_root();
        let (parent_id, mut parent) = create_session(&root, None).expect("create parent");
        parent.messages.push(ConversationMessage::user_text("one"));
        parent.messages.push(ConversationMessage::user_text("two"));
        save_session(&root, &parent_id, &mut parent).expect("save parent");
        let (child_id, child) = fork_session(&root, &parent_id, Some(1)).expect("fork session");
        assert_eq!(child.messages.len(), 1);
        assert_eq!(child.meta.parent_id.as_deref(), Some(parent_id.as_str()));
        assert_eq!(child.meta.fork_index, Some(1));
        assert!(load_session(&root, &child_id).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn forks_record_parent_metadata() {
        let root = temp_root();
        let (parent_id, _) = create_session(&root, None).expect("create parent");
        let (child_id, child) =
            create_session(&root, Some((parent_id.as_str(), 3))).expect("create child");
        assert_eq!(child.meta.parent_id.as_deref(), Some(parent_id.as_str()));
        assert_eq!(child.meta.fork_index, Some(3));

        let summary = list_sessions(&root)
            .expect("list sessions")
            .into_iter()
            .find(|item| item.id == child_id)
            .expect("child summary");
        assert_eq!(summary.parent_id.as_deref(), Some(parent_id.as_str()));
        assert_eq!(summary.fork_index, Some(3));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_path_like_session_ids() {
        let root = temp_root();
        assert!(load_session(&root, "../escape").is_err());
        assert!(delete_session(&root, "a/b").is_err());
    }

    #[test]
    fn session_ids_are_unique() {
        let first = new_session_id();
        let second = new_session_id();
        assert_ne!(first, second);
    }

    #[test]
    fn removing_tool_messages_cleans_pairing() {
        let mut session = crate::session::Session::new();
        session
            .messages
            .push(ConversationMessage::user_text("read file"));
        session.messages.push(ConversationMessage::assistant(vec![
            ContentBlock::Text {
                text: "reading".to_string(),
            },
            ContentBlock::ToolUse {
                id: "tool-1".to_string(),
                name: "read_file".to_string(),
                input: "{}".to_string(),
            },
        ]));
        session.messages.push(ConversationMessage::tool_result(
            "tool-1",
            "read_file",
            "ok",
            false,
        ));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "done".to_string(),
            }]));

        session.remove_message(1).expect("remove assistant");
        assert_eq!(session.messages.len(), 2);
        assert!(session
            .messages
            .iter()
            .all(|message| message.role != crate::session::MessageRole::Tool));
    }

    #[test]
    fn clean_prefix_backs_off_tool_turns() {
        let mut session = crate::session::Session::new();
        session.messages.push(ConversationMessage::user_text("one"));
        session.messages.push(ConversationMessage::assistant(vec![
            ContentBlock::ToolUse {
                id: "tool-1".to_string(),
                name: "bash".to_string(),
                input: "{}".to_string(),
            },
        ]));
        session.messages.push(ConversationMessage::tool_result(
            "tool-1", "bash", "ok", false,
        ));

        assert_eq!(session.clean_prefix_len(3), 1);
        session.truncate_to_clean_prefix(2);
        assert_eq!(session.messages.len(), 1);
    }

    #[test]
    fn list_sessions_cache_stays_coherent_across_updates_renames_and_deletes() {
        let root = temp_root();
        let (id, mut session) = create_session(&root, None).expect("create session");
        session
            .messages
            .push(ConversationMessage::user_text("first prompt"));
        let mut tree = crate::SessionTree::from_linear_session(&session);
        super::save_session_state(&root, &id, &mut tree).expect("save initial state");

        let listed = list_sessions(&root).expect("first list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title, "first prompt");
        assert_eq!(listed[0].message_count, 1);

        // Second call hits the metadata-validated cache.
        let cached = list_sessions(&root).expect("cached list");
        assert_eq!(cached, listed);

        // Renaming invalidates cache immediately.
        super::save_session_title(&root, &id, "renamed title").expect("save title");
        let renamed = list_sessions(&root).expect("renamed list");
        assert_eq!(renamed[0].title, "renamed title");

        // Adding another message updates cache immediately.
        tree.append_message(&ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "reply".to_string(),
        }]));
        super::save_session_state(&root, &id, &mut tree).expect("save updated state");
        let updated = list_sessions(&root).expect("updated list");
        assert_eq!(updated[0].message_count, 2);
        assert_eq!(updated[0].title, "renamed title");

        // Deleting removes from cache and listing.
        delete_session(&root, &id).expect("delete session");
        assert!(list_sessions(&root).expect("empty list").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn search_session_contents_matches_body_and_archived_and_skips_tool_outputs() {
        let root = temp_root();
        let (id, mut session) = create_session(&root, None).expect("create session");
        session
            .archived
            .push(ConversationMessage::user_text("早期归档讨论 Tokio 调度器"));
        session
            .messages
            .push(ConversationMessage::user_text("普通标题"));
        session.messages.push(ConversationMessage::assistant(vec![
            ContentBlock::ToolUse {
                id: "tool-1".to_string(),
                name: "read_file".to_string(),
                input: "{}".to_string(),
            },
        ]));
        session.messages.push(ConversationMessage::tool_result(
            "tool-1",
            "read_file",
            "SECRET_TOOL_OUTPUT_ONLY",
            false,
        ));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "这里提到了\n  CustomNeedle   关键词，用于正文搜索验证。".to_string(),
            }]));
        let mut tree = crate::SessionTree::from_linear_session(&session);
        super::save_session_state(&root, &id, &mut tree).expect("save session");

        assert!(super::search_session_contents(&root, "")
            .expect("empty query")
            .is_empty());

        let ascii = super::search_session_contents(&root, "customneedle").expect("ascii search");
        let snippet = ascii.get(&id).expect("ascii hit");
        assert!(snippet.contains("CustomNeedle"));
        assert!(!snippet.contains('\n'));
        assert!(!snippet.contains("  "));

        let archived = super::search_session_contents(&root, "tokio").expect("archived search");
        assert!(archived.get(&id).is_some_and(|s| s.contains("Tokio")));

        let cjk = super::search_session_contents(&root, "正文搜索验证").expect("cjk search");
        assert!(cjk.get(&id).is_some_and(|s| s.contains("正文搜索验证")));

        assert!(
            super::search_session_contents(&root, "SECRET_TOOL_OUTPUT_ONLY")
                .expect("tool output excluded")
                .is_empty()
        );

        // Saving updated text immediately invalidates the search cache.
        tree.append_message(&ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "新增内容 BrandNewPhrase".to_string(),
        }]));
        super::save_session_state(&root, &id, &mut tree).expect("save updated");
        let updated = super::search_session_contents(&root, "brandnewphrase").expect("updated hit");
        assert!(updated.contains_key(&id));

        delete_session(&root, &id).expect("delete");
        assert!(super::search_session_contents(&root, "brandnewphrase")
            .expect("after delete")
            .is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pinned_sessions_sort_first_and_persist_across_reloads() {
        let root = temp_root();
        let (old_id, mut old_session) = create_session(&root, None).expect("old session");
        old_session.meta.updated_at = Some(100);
        let mut old_tree = crate::SessionTree::from_linear_session(&old_session);
        super::save_session_state(&root, &old_id, &mut old_tree).expect("save old");

        let (new_id, mut new_session) = create_session(&root, None).expect("new session");
        new_session.meta.updated_at = Some(200);
        let mut new_tree = crate::SessionTree::from_linear_session(&new_session);
        super::save_session_state(&root, &new_id, &mut new_tree).expect("save new");

        let before = list_sessions(&root).expect("before");
        assert_eq!(before.len(), 2);
        let first_id = before[0].id.clone();
        let second_id = before[1].id.clone();

        super::set_session_pinned(&root, &second_id, true).expect("pin second");
        let after_pin = list_sessions(&root).expect("after pin");
        assert_eq!(after_pin[0].id, second_id);
        assert!(after_pin[0].pinned);
        assert_eq!(after_pin[1].id, first_id);
        assert!(!after_pin[1].pinned);

        super::set_session_pinned(&root, &second_id, false).expect("unpin second");
        let after_unpin = list_sessions(&root).expect("after unpin");
        assert_eq!(after_unpin[0].id, first_id);
        assert_eq!(after_unpin[1].id, second_id);

        let _ = std::fs::remove_dir_all(&root);
    }
}

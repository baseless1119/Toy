//! GUI persistence adapter: keep failed canonical states across project switches.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use runtime::{Session, SessionError, SessionTree};

#[derive(Default)]
pub(crate) struct SessionCache {
    pending: HashMap<(PathBuf, String), SessionTree>,
}

impl SessionCache {
    pub(crate) fn load(
        &self,
        root: &Path,
        id: &str,
    ) -> Result<(Session, SessionTree), SessionError> {
        if let Some(tree) = self.pending.get(&(root.to_owned(), id.to_owned())) {
            return Ok((tree.restore_session()?, tree.clone()));
        }
        runtime::load_session_state(root, id)
    }

    pub(crate) fn list(&self, root: &Path) -> Result<Vec<runtime::SessionSummary>, SessionError> {
        let mut summaries: BTreeMap<_, _> = runtime::list_sessions(root)?
            .into_iter()
            .map(|summary| (summary.id.clone(), summary))
            .collect();
        for ((pending_root, id), tree) in &self.pending {
            if pending_root != root {
                continue;
            }
            let session = tree.restore_session()?;
            summaries.insert(
                id.clone(),
                runtime::SessionSummary {
                    id: id.clone(),
                    title: session.title(),
                    message_count: session.messages.len(),
                    updated_at: session
                        .meta
                        .updated_at
                        .or(session.meta.created_at)
                        .unwrap_or_default(),
                    parent_id: session.meta.parent_id,
                    fork_index: session.meta.fork_index,
                    pinned: session.meta.pinned,
                    tags: session.meta.tags,
                },
            );
        }
        let mut summaries: Vec<_> = summaries.into_values().collect();
        summaries.sort_by(|a, b| {
            (!a.pinned, std::cmp::Reverse(a.updated_at), &a.id).cmp(&(
                !b.pinned,
                std::cmp::Reverse(b.updated_at),
                &b.id,
            ))
        });
        Ok(summaries)
    }

    pub(crate) fn remember_failure(&mut self, root: &Path, id: &str, tree: SessionTree) {
        self.pending.insert((root.to_owned(), id.to_owned()), tree);
    }

    pub(crate) fn save(
        &mut self,
        root: &Path,
        id: &str,
        tree: &SessionTree,
    ) -> Result<(Session, SessionTree), SessionError> {
        let mut candidate = tree.clone();
        match runtime::save_session_state(root, id, &mut candidate) {
            Ok(session) => {
                self.pending.remove(&(root.to_owned(), id.to_owned()));
                Ok((session, candidate))
            }
            Err(error) => {
                self.remember_failure(root, id, tree.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn forget(&mut self, root: &Path, id: &str) {
        self.pending.remove(&(root.to_owned(), id.to_owned()));
    }

    pub(crate) fn pending_count_for(&self, root: &Path) -> usize {
        self.pending
            .keys()
            .filter(|(pending_root, _)| pending_root == root)
            .count()
    }

    /// Exports unsaved in-memory sessions from `from_root` into `to_root` under new IDs.
    /// Entries are cleared from `from_root` only after saving to `to_root` succeeds.
    pub(crate) fn fork_pending_to_project(
        &mut self,
        from_root: &Path,
        to_root: &Path,
    ) -> Result<usize, SessionError> {
        if from_root == to_root {
            return Ok(0);
        }
        let mut keys: Vec<_> = self
            .pending
            .keys()
            .filter(|(pending_root, _)| pending_root == from_root)
            .cloned()
            .collect();
        keys.sort_by(|left, right| left.1.cmp(&right.1));
        let mut migrated = 0;
        for key in keys {
            let Some(mut candidate) = self.pending.get(&key).cloned() else {
                continue;
            };
            let new_id = runtime::new_session_id();
            runtime::save_session_state(to_root, &new_id, &mut candidate)?;
            self.pending.remove(&key);
            migrated += 1;
        }
        Ok(migrated)
    }

    pub(crate) fn search_contents(&self, root: &Path, query: &str) -> HashMap<String, String> {
        let query_lower = query.trim().to_lowercase();
        if query_lower.is_empty() {
            return HashMap::new();
        }
        let mut hits = runtime::search_session_contents(root, &query_lower).unwrap_or_default();
        for ((pending_root, id), tree) in &self.pending {
            if pending_root != root {
                continue;
            }
            hits.remove(id);
            if let Ok(session) = tree.restore_session() {
                if let Some(snippet) =
                    runtime::extract_session_search_snippet(&session, &query_lower)
                {
                    hits.insert(id.clone(), snippet);
                }
            }
        }
        hits
    }

    pub(crate) fn retry_pending(&mut self) -> Result<(), String> {
        let pending = self.pending.clone();
        let mut errors = Vec::new();
        for ((root, id), tree) in pending {
            if let Err(error) = self.save(&root, &id, &tree) {
                errors.push(format!("{} / {id}: {error}", root.display()));
            }
        }
        errors.sort();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }
}

/// Cached sidebar body-search hits so typing or idle frames do not re-scan session files.
#[derive(Default)]
pub(crate) struct SessionSearchCache {
    query: String,
    signature: u64,
    hits: HashMap<(PathBuf, String), String>,
}

impl SessionSearchCache {
    pub(crate) fn refresh(
        &mut self,
        query: &str,
        signature: u64,
        projects: &[crate::projects::ProjectWorkspace],
        session_cache: &SessionCache,
    ) {
        let normalized = query.trim().to_lowercase();
        if normalized.is_empty() {
            self.query.clear();
            self.signature = signature;
            self.hits.clear();
            return;
        }
        if self.query == normalized && self.signature == signature {
            return;
        }
        self.query.clone_from(&normalized);
        self.signature = signature;
        self.hits.clear();
        for project in projects {
            if !project.root.is_dir() && session_cache.pending_count_for(&project.root) == 0 {
                continue;
            }
            for (id, snippet) in session_cache.search_contents(&project.root, &normalized) {
                self.hits.insert((project.root.clone(), id), snippet);
            }
        }
    }

    pub(crate) fn snippet(&self, root: &Path, session_id: &str) -> Option<&str> {
        self.hits
            .get(&(root.to_owned(), session_id.to_owned()))
            .map(String::as_str)
    }

    pub(crate) fn invalidate(&mut self) {
        self.query.clear();
    }
}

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
                },
            );
        }
        let mut summaries: Vec<_> = summaries.into_values().collect();
        summaries.sort_by_key(|summary| std::cmp::Reverse(summary.updated_at));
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

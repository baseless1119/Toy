//! Worker-only canonical state. No network callback can switch its chat route.

use std::collections::BTreeMap;
use std::path::PathBuf;

use runtime::{create_session, load_session_state, save_session_state, Session, SessionTree};

use crate::session_map::SessionStore;

pub struct SessionOwner {
    project_root: PathBuf,
    routes: SessionStore,
    // Only failed checkpoints stay here; successful turns can reload from disk.
    unsaved: BTreeMap<String, SessionTree>,
}

impl SessionOwner {
    pub fn new(project_root: PathBuf, routes: SessionStore) -> Self {
        Self {
            project_root,
            routes,
            unsaved: BTreeMap::new(),
        }
    }

    pub fn for_chat(&mut self, chat_id: &str) -> Result<(String, SessionTree), String> {
        if let Some(id) = self.routes.get(chat_id).map(str::to_owned) {
            if let Some(tree) = self.unsaved.get(&id) {
                return Ok((id, tree.clone()));
            }
            let (_, tree) = load_session_state(&self.project_root, &id)
                .map_err(|error| format!("会话 {id} 读取失败（未自动新建）：{error}"))?;
            return Ok((id, tree));
        }
        self.new_session(chat_id)
    }

    pub fn new_session(&mut self, chat_id: &str) -> Result<(String, SessionTree), String> {
        // Never abandon an in-memory checkpoint by switching the route.
        if let Some(id) = self.routes.get(chat_id).map(str::to_owned) {
            self.retry_checkpoint(&id)?;
        }
        let (id, session) =
            create_session(&self.project_root, None).map_err(|error| error.to_string())?;
        let mut tree = SessionTree::from_linear_session(&session);
        save_session_state(&self.project_root, &id, &mut tree)
            .map_err(|error| format!("新会话保存失败：{error}"))?;
        self.routes
            .bind(chat_id, &id)
            .map_err(|error| format!("会话映射保存失败（未切换）：{error}"))?;
        Ok((id, tree))
    }

    /// Runtime errors still return a tree. Keep it before attempting either
    /// file write; even a tree-success/export-failure must not reload old state.
    pub fn checkpoint(&mut self, id: &str, tree: SessionTree) -> Result<Session, String> {
        self.unsaved.insert(id.to_owned(), tree);
        self.retry_checkpoint(id)?
            .ok_or_else(|| "缺少待保存会话".into())
    }

    fn retry_checkpoint(&mut self, id: &str) -> Result<Option<Session>, String> {
        let Some(tree) = self.unsaved.get_mut(id) else {
            return Ok(None);
        };
        let session = save_session_state(&self.project_root, id, tree)
            .map_err(|error| format!("保存会话 {id} 失败（本进程保留 canonical 状态）：{error}"))?;
        self.unsaved.remove(id);
        Ok(Some(session))
    }
}

#[cfg(test)]
mod tests;

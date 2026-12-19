use super::ToyApp;
use crate::projects::{display_path, ProjectWorkspace};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};

impl ToyApp {
    pub(crate) fn load_project_list(&mut self) {
        let paths = self.settings.recent_projects.clone();
        self.settings.collapsed_projects = self
            .settings
            .collapsed_projects
            .iter()
            .map(|path| {
                let root = PathBuf::from(path);
                root.canonicalize()
                    .unwrap_or(root)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        self.projects.clear();
        self.settings.recent_projects.clear();
        let mut unique_roots = Vec::new();
        for path in paths {
            let original = PathBuf::from(&path);
            let root = original.canonicalize().unwrap_or(original);
            if unique_roots.iter().any(|existing| existing == &root) {
                continue;
            }
            let canonical = root.to_string_lossy().into_owned();
            self.settings.recent_projects.push(canonical);
            unique_roots.push(root);
        }
        // 多个历史项目启动时并发预热会话摘要缓存，缩短冷启动阻塞时间。
        if unique_roots.len() >= 2 {
            std::thread::scope(|scope| {
                for root in &unique_roots {
                    if root.is_dir() {
                        scope.spawn(move || {
                            let _ = runtime::list_sessions(root);
                        });
                    }
                }
            });
        }
        for root in &unique_roots {
            self.remember_workspace(root);
        }
        self.sync_project_settings();
    }

    pub(crate) fn remember_workspace(&mut self, root: &Path) {
        if !self.projects.iter().any(|project| project.root == root) {
            self.projects
                .push(ProjectWorkspace::new(root.to_path_buf()));
        }
        self.refresh_workspace(root);
    }

    pub(crate) fn refresh_workspace(&mut self, root: &Path) {
        let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.root == root)
        else {
            return;
        };
        if !root.is_dir() {
            project.error = Some("目录不可用，可以重新打开或从列表移除".into());
            return;
        }
        match self.session_cache.list(root) {
            Ok(sessions) => {
                project.sessions = sessions;
                project.error = None;
            }
            Err(error) => project.error = Some(format!("读取会话失败: {error}")),
        }
    }

    // Settings can stay open while the project dialog is used. Keep its draft
    // in sync so saving API/theme preferences cannot resurrect removed projects.
    pub(super) fn sync_project_settings(&mut self) {
        self.draft
            .recent_projects
            .clone_from(&self.settings.recent_projects);
        self.draft
            .collapsed_projects
            .clone_from(&self.settings.collapsed_projects);
        self.draft
            .last_project
            .clone_from(&self.settings.last_project);
    }

    pub(crate) fn save_project_settings(&mut self) {
        self.sync_project_settings();
        if let Err(error) = self.settings.save() {
            self.set_error(format!("项目列表保存失败: {error}"));
        }
    }

    pub(crate) fn set_project_collapsed(&mut self, root: &Path, collapsed: bool) {
        let path = root.to_string_lossy().into_owned();
        self.settings
            .collapsed_projects
            .retain(|item| item != &path);
        if collapsed {
            self.settings.collapsed_projects.push(path);
        }
        if !collapsed {
            self.refresh_workspace(root);
        }
        self.save_project_settings();
    }

    pub(crate) fn remove_project(&mut self, root: &Path) {
        self.detach_project(root);
        if self.project_root.is_none() {
            if let Some(next) = self.projects.first().map(|project| project.root.clone()) {
                self.open_project(&next);
            }
        }
        self.save_project_settings();
        self.status = "已从列表移除项目，项目文件和会话已保留".into();
    }

    pub(super) fn detach_project(&mut self, root: &Path) {
        self.projects.retain(|project| project.root != root);
        self.settings
            .recent_projects
            .retain(|path| Path::new(path) != root);
        self.settings
            .collapsed_projects
            .retain(|path| Path::new(path) != root);
        self.settings.session_selections.retain(|key, _| {
            serde_json::from_str::<crate::app::SessionKey>(key)
                .map_or(true, |(project_root, _)| project_root != root)
        });
        self.plans
            .retain(|key, _| key.0 != root || self.turns.contains_key(key));
        self.input_drafts
            .retain(|key, _| key.0 != root || self.turns.contains_key(key));
        // Removing a list entry never deletes a directory or cancels its workers.
        if self.project_root.as_deref() == Some(root) {
            self.save_input_draft();
            self.clear_project_view();
        }
        if Path::new(&self.settings.last_project) == root {
            self.settings.last_project.clear();
        }
        self.sync_project_settings();
    }

    fn clear_project_view(&mut self) {
        self.project_root = None;
        self.current_id = None;
        self.session = None;
        self.session_tree = None;
        self.sessions.clear();
        self.display_messages.clear();
        self.archived_messages.clear();
        self.archived_open = false;
        self.input.clear();
        self.project_files.clear();
        self.project_files_scanned = false;
        self.file_scan_rx = None;
        self.checkpoint_count = 0;
        self.file_picker_open = false;
        self.pending_delete_session = None;
        self.pending_delete_message = None;
        self.cancel_rename_session();
        self.cancel_edit();
        self.last_usage = runtime::TokenUsage::default();
        self.sync_running();
    }

    pub(crate) fn activate_project(&mut self, root: &Path) -> bool {
        self.project_root.as_deref() == Some(root) || self.open_project(root)
    }

    pub(super) fn save_input_draft(&mut self) {
        if let Some(key) = self.current_key() {
            if self.input.is_empty() {
                self.input_drafts.remove(&key);
            } else {
                self.input_drafts.insert(key, self.input.clone());
            }
        }
    }

    pub(super) fn restore_input_draft(&mut self) {
        self.input = self
            .current_key()
            .and_then(|key| self.input_drafts.get(&key).cloned())
            .unwrap_or_default();
        self.error = None;
        self.auto_scroll = true;
        self.jump_to_latest = true;
    }

    pub(crate) fn begin_relocate_project(&mut self, old_root: &Path) {
        self.pending_relocate_project = Some(old_root.to_path_buf());
        self.open_project_open = true;
        self.open_project_error = None;
        self.project_input = display_path(old_root);
    }

    pub(crate) fn cancel_relocate_project(&mut self) {
        self.pending_relocate_project = None;
        self.open_project_error = None;
        self.open_project_open = false;
    }

    pub(crate) fn relocate_project(&mut self, old_root: &Path, new_root: &Path) -> bool {
        let absolute = match new_root.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                let message = format!("无效路径: {error}");
                self.open_project_error = Some(message.clone());
                self.set_error(message);
                return false;
            }
        };
        if !absolute.is_dir() {
            let message = format!("不是项目目录: {}", display_path(&absolute));
            self.open_project_error = Some(message.clone());
            self.set_error(message);
            return false;
        }
        if absolute == old_root {
            self.pending_relocate_project = None;
            return self.open_project(&absolute);
        }
        let migrated = match self
            .session_cache
            .fork_pending_to_project(old_root, &absolute)
        {
            Ok(count) => count,
            Err(error) => {
                let message = format!("迁移暂存会话失败: {error}");
                self.open_project_error = Some(message.clone());
                self.set_error(message);
                return false;
            }
        };
        let old_key = old_root.to_string_lossy().into_owned();
        let was_collapsed = self
            .settings
            .collapsed_projects
            .iter()
            .any(|item| item == &old_key);
        let old_pos = self
            .settings
            .recent_projects
            .iter()
            .position(|path| Path::new(path) == old_root);
        self.detach_project(old_root);
        self.pending_relocate_project = None;
        let new_key = absolute.to_string_lossy().into_owned();
        if was_collapsed
            && !self
                .settings
                .collapsed_projects
                .iter()
                .any(|item| item == &new_key)
        {
            self.settings.collapsed_projects.push(new_key.clone());
        }
        if let Some(index) = old_pos {
            if !self
                .settings
                .recent_projects
                .iter()
                .any(|item| Path::new(item) == absolute)
            {
                let insert_at = index.min(self.settings.recent_projects.len());
                self.settings.recent_projects.insert(insert_at, new_key);
            }
            if !self.projects.iter().any(|project| project.root == absolute) {
                let insert_at = index.min(self.projects.len());
                self.projects
                    .insert(insert_at, ProjectWorkspace::new(absolute.clone()));
            }
        }
        if !self.open_project(&absolute) {
            return false;
        }
        self.session_search_cache.invalidate();
        self.status = if migrated > 0 {
            format!("已重新定位项目，并迁移 {migrated} 个暂存会话")
        } else {
            "已重新定位项目目录".into()
        };
        true
    }

    pub(crate) fn fork_pending_sessions_to_current(&mut self, missing_root: &Path) {
        let Some(current) = self.project_root.clone() else {
            return;
        };
        if current == missing_root || !current.is_dir() {
            return;
        }
        match self
            .session_cache
            .fork_pending_to_project(missing_root, &current)
        {
            Ok(0) => {}
            Ok(count) => {
                self.reload_sessions();
                self.session_search_cache.invalidate();
                self.status = format!("已将 {count} 个暂存会话移入当前项目");
            }
            Err(error) => self.set_error(format!("移入暂存会话失败: {error}")),
        }
    }

    pub(crate) fn start_project_picker(&mut self, ctx: &egui::Context) {
        if self.project_picker.is_some() {
            return;
        }
        let directory = if self.project_input.trim().is_empty() {
            self.project_root.clone()
        } else {
            Some(PathBuf::from(self.project_input.trim()))
        };
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.project_picker = Some(rx);
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("选择项目文件夹");
            if let Some(directory) = directory.filter(|path| path.is_dir()) {
                dialog = dialog.set_directory(directory);
            }
            let _ = tx.send(dialog.pick_folder());
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_project_picker(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.project_picker else {
            return;
        };
        match receiver.try_recv() {
            Ok(path) => {
                self.project_picker = None;
                if let Some(path) = path.filter(|_| self.open_project_open) {
                    self.project_input = display_path(&path);
                    let ok = if let Some(old_root) = self.pending_relocate_project.clone() {
                        self.relocate_project(&old_root, &path)
                    } else {
                        self.open_project(&path)
                    };
                    if ok {
                        self.open_project_open = false;
                    }
                }
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => {
                self.project_picker = None;
                self.open_project_error = Some("无法打开文件夹选择器，请手动填写路径".into());
            }
        }
    }
}

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use eframe::egui;
use runtime::{
    ContentBlock, ConversationMessage, MessageRole, PermissionMode, Session, SessionSummary,
    SessionTree, TokenUsage,
};

use crate::settings::Settings;
use crate::theme;
use crate::ui::truncate_chars;
use crate::worker::{self, TurnControl, TurnRequest, UiEvent};

#[path = "batch_ui.rs"]
mod batch_ui;
use batch_ui::InputReceipt;
#[path = "app_projects.rs"]
mod project_management;

#[allow(clippy::struct_excessive_bools)]
pub struct ToyApp {
    pub(crate) settings: Settings,
    pub(crate) draft: Settings,
    pub(crate) preset_index: usize,
    pub(crate) settings_open: bool,
    pub(crate) settings_error: Option<String>,
    pub(crate) confirm_leave_settings: bool,
    pub(crate) settings_section: usize,
    /// 设置页是否以明文显示 Token。
    pub(crate) token_visible: bool,
    pub(crate) context_discovery: crate::context_capacity::Discovery,

    pub(crate) project_root: Option<PathBuf>,
    pub(crate) project_input: String,
    pub(crate) open_project_open: bool,
    pub(crate) open_project_error: Option<String>,
    pub(crate) project_picker: Option<Receiver<Option<PathBuf>>>,
    pub(crate) projects: Vec<crate::projects::ProjectWorkspace>,
    pub(crate) pending_remove_project: Option<PathBuf>,
    pub(crate) pending_relocate_project: Option<PathBuf>,
    blank_sessions: std::collections::HashSet<SessionKey>,
    input_drafts: HashMap<SessionKey, String>,

    pub(crate) sessions: Vec<SessionSummary>,
    pub(crate) current_id: Option<String>,
    pub(crate) session: Option<Session>,
    session_tree: Option<SessionTree>,
    pub(crate) session_cache: crate::session_state::SessionCache,
    pub(super) session_search_cache: crate::session_state::SessionSearchCache,
    exit_pending: bool,
    exit_started: Option<std::time::Instant>,
    pub(crate) display_messages: Vec<DisplayMessage>,
    /// 已压缩的早期消息，只用于回看和开分支。
    pub(crate) archived_messages: Vec<DisplayMessage>,
    pub(crate) archived_open: bool,
    pub(crate) pending_delete_session: Option<String>,
    /// 待确认删除的回答：(会话 ID, 消息下标)。
    pub(crate) pending_delete_message: Option<(String, usize)>,
    pub(crate) session_filter: String,

    pub(crate) editing_message: Option<usize>,
    pub(crate) edit_buffer: String,
    pub(crate) edit_error: Option<String>,

    pub(crate) input: String,
    pub(crate) input_focused: bool,
    pub(crate) input_kind: worker::InputKind,
    pub(crate) prompt_history: crate::prompt_history::PromptHistory,
    last_receipts: Option<(SessionKey, Vec<InputReceipt>)>,
    /// 当前对话的工具权限模式。默认需要确认，用户可在输入框底部切换为自动批准。
    pub(crate) permission_mode: PermissionMode,

    /// 是否跟随最新消息自动滚动到底部；用户向上滚动时自动关闭。
    pub(crate) auto_scroll: bool,
    pub(crate) jump_to_latest: bool,

    pub(crate) palette_open: bool,
    pub(crate) palette_query: String,
    pub(crate) palette_index: usize,
    pub(crate) palette_focus: bool,
    pub(crate) focus_session_search: bool,
    /// None follows window width; a manual toggle overrides it for this window.
    pub(crate) sidebar_open: Option<bool>,

    pub(crate) file_picker_open: bool,
    pub(crate) file_query: String,
    pub(crate) file_index: usize,
    pub(crate) file_focus: bool,
    pub(crate) project_files: Vec<String>,
    project_files_scanned: bool,
    file_match_cache: std::cell::RefCell<FileSearchCache>,
    file_scan_rx: Option<(PathBuf, Receiver<Vec<String>>)>,
    /// 当前会话磁盘上可撤销的文件改动检查点数量（随会话切换/回合结束刷新，不逐帧读盘）。
    pub(crate) checkpoint_count: usize,

    pub(crate) pending_rename_session: Option<String>,
    pub(crate) rename_buffer: String,
    pub(crate) rename_error: Option<String>,

    pub(crate) running: bool,
    /// 每个会话最多一个后台生成任务；切换会话不会中断其他任务。
    pub(crate) turns: HashMap<SessionKey, RunningTurn>,
    pub(crate) unread_sessions: std::collections::HashSet<SessionKey>,
    pub(crate) failed_sessions: std::collections::HashSet<SessionKey>,
    pub(crate) pending_permission: Option<PendingPermission>,
    permission_queue: VecDeque<PendingPermission>,
    /// 每个会话当前已批准的执行计划。
    pub(crate) plans: HashMap<SessionKey, SessionPlan>,
    pub(crate) scheduled_plan_turns: HashMap<SessionKey, std::time::Instant>,
    /// 等待用户批准的计划请求队列。
    pub(crate) pending_plans: VecDeque<PendingPlan>,
    pub(crate) tray: Option<crate::tray::TrayState>,
    pub(crate) quit_from_tray: bool,

    pub(crate) last_usage: TokenUsage,
    pub(crate) status: String,
    pub(crate) skill_diagnostics: Option<(SessionKey, Vec<runtime::ResourceDiagnostic>)>,
    pub(crate) error: Option<String>,
    pub(crate) font_warning: Option<String>,
    pub(crate) font_path: Option<String>,
    egui_ctx: Option<eframe::egui::Context>,

    shot_path: Option<PathBuf>,
    shot_frames: u32,
    shot_requested: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct DisplayMessage {
    pub(crate) role: MessageRole,
    pub(crate) source_index: usize,
    pub(crate) thinking: Option<String>,
    pub(crate) reply_time: Option<i64>,
    pub(crate) text: String,
    pub(crate) tools: Vec<DisplayTool>,
}

#[derive(Debug, Clone)]
pub(crate) struct DisplayTool {
    pub(crate) name: String,
    pub(crate) input: String,
    pub(crate) output: Option<(String, bool)>,
}

pub(crate) struct LiveTool {
    pub(crate) name: String,
    pub(crate) input: String,
    pub(crate) output: Option<(String, bool)>,
}

const MAX_LIVE_TEXT_CHARS: usize = 160_000;
const MAX_LIVE_THINKING_CHARS: usize = 80_000;
/// 单个计划的自动推进轮次上限，避免模型不更新状态时无限循环。
const MAX_PLAN_CONTINUATIONS: u32 = 20;

fn plan_title(app: &ToyApp, key: &SessionKey) -> String {
    app.sessions
        .iter()
        .find(|summary| summary.id == key.1)
        .map(|summary| summary.title.clone())
        .or_else(|| app.turns.get(key).map(|turn| turn.session_title.clone()))
        .unwrap_or_else(|| "对话".to_string())
}

fn plan_summary(steps: &[worker::PlanStep]) -> String {
    let mut lines = String::new();
    for (index, step) in steps.iter().enumerate() {
        if step.id.is_empty() {
            let _ = writeln!(
                lines,
                "{}. [{}] {}",
                index + 1,
                step.status.label(),
                step.title
            );
        } else {
            let _ = writeln!(
                lines,
                "{}. [{}] {} (id: {})",
                index + 1,
                step.status.label(),
                step.title,
                step.id
            );
        }
    }
    lines
}

/// 给模型提交的步骤补上稳定 id，后续按 id 合并状态，避免用户改标题后错位。
fn ensure_step_ids(steps: &mut [worker::PlanStep]) {
    for (index, step) in steps.iter_mut().enumerate() {
        if step.id.trim().is_empty() {
            step.id = format!("step-{}", index + 1);
        }
    }
}

fn plan_path(root: &std::path::Path, id: &str) -> PathBuf {
    runtime::sessions_dir(root).join(format!("{id}.plan.json"))
}

/// 计划落盘用独立锁文件协调多实例，避免两个窗口互相覆盖。
fn plan_lock(path: &std::path::Path) -> Option<fd_lock::RwLock<std::fs::File>> {
    let lock_path = path.with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .ok()?;
    Some(fd_lock::RwLock::new(file))
}

fn load_plan(root: &std::path::Path, id: &str) -> Option<SessionPlan> {
    let path = plan_path(root, id);
    let lock = plan_lock(&path)?;
    let _guard = lock.read().ok()?;
    let contents = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&contents).ok()
}

fn save_plan(root: &std::path::Path, id: &str, plan: &SessionPlan) -> Result<(), String> {
    use std::io::Write;
    let path = plan_path(root, id);
    let parent = path
        .parent()
        .ok_or_else(|| "无法定位计划文件目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut lock = plan_lock(&path).ok_or_else(|| "无法创建计划锁文件".to_string())?;
    let _guard = lock.write().map_err(|error| error.to_string())?;
    let contents = serde_json::to_string_pretty(plan).map_err(|error| error.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temp.write_all(contents.as_bytes())
        .map_err(|error| error.to_string())?;
    temp.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temp.persist(&path).map_err(|error| error.to_string())?;
    Ok(())
}

fn remove_plan(root: &std::path::Path, id: &str) {
    let path = plan_path(root, id);
    if let Some(mut lock) = plan_lock(&path) {
        let _guard = lock.write().ok();
        let _ = std::fs::remove_file(&path);
    }
    let _ = std::fs::remove_file(path.with_extension("lock"));
}

fn plan_continuation_prompt(plan: &SessionPlan) -> String {
    format!(
        "【自动计划推进】请核对当前计划进度：\n{}\n先检查上一步（尤其是「进行中」的步骤）是否已经按要求完成，并调用 SubmitPlan 更新对应状态；如果还有未完成步骤，请继续执行下一步。不要新增或重写计划列表，只能更新既有步骤的状态。如果某个环节需要用户手动确认或手动测试，不要停下来等待，先自问「该任务是否阻塞流程，如果不阻塞请继续」，不阻塞就继续推进后续步骤。全部完成后把所有步骤标记为 completed，并给出简短总结。",
        plan_summary(&plan.steps)
    )
}

pub(crate) fn append_bounded(target: &mut String, text: &str, limit: usize) {
    target.push_str(text);
    // Every UTF-8 char is at least 1 byte, so when byte length <= limit we
    // never need to scan the whole buffer.
    if target.len() <= limit {
        return;
    }
    if target.chars().count() > limit {
        let keep_from = if limit == 0 {
            target.len()
        } else {
            target
                .char_indices()
                .rev()
                .nth(limit - 1)
                .map_or(0, |(index, _)| index)
        };
        target.drain(..keep_from);
    }
}

#[derive(Default)]
struct FileSearchCache {
    files_len: usize,
    first_file: String,
    last_file: String,
    lower_paths: Vec<String>,
    last_query: Option<(String, usize, Vec<usize>)>,
}

pub(crate) type SessionKey = (PathBuf, String);

pub(crate) struct PendingPermission {
    pub(crate) key: SessionKey,
    pub(crate) request: runtime::PermissionRequest,
    pub(crate) reply: std::sync::mpsc::Sender<runtime::PermissionPromptDecision>,
}

pub(crate) struct RunningTurn {
    model_key: String,
    pub(crate) project_root: PathBuf,
    pub(crate) session_id: String,
    pub(crate) session_title: String,
    pub(crate) pending_user: Option<String>,
    pub(crate) stream_text: String,
    pub(crate) live_phases: Vec<(String, i64)>,
    pub(crate) stream_thinking: String,
    pub(crate) live_tools: Vec<LiveTool>,
    pub(crate) started: std::time::Instant,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) control: TurnControl,
    receipts: Vec<InputReceipt>,
    rx: Receiver<UiEvent>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct SessionPlan {
    pub(crate) steps: Vec<worker::PlanStep>,
    pub(crate) approved: bool,
    /// 用户批准后，Toy 会在每轮结束时自动要求模型核对并继续。
    pub(crate) auto_continue: bool,
    pub(crate) continuations: u32,
}

pub(crate) struct PendingPlan {
    pub(crate) key: SessionKey,
    pub(crate) steps: Vec<worker::PlanStep>,
    pub(crate) reply: std::sync::mpsc::Sender<worker::PlanDecision>,
}

impl ToyApp {
    fn empty(settings: Settings) -> Self {
        let preset_index = detect_preset_index(&settings);
        let permission_mode = settings.permission_mode;
        Self {
            draft: settings.clone(),
            preset_index,
            settings,
            settings_error: None,
            confirm_leave_settings: false,
            settings_open: false,
            settings_section: 0,
            token_visible: false,
            context_discovery: crate::context_capacity::Discovery::default(),
            project_root: None,
            project_input: String::new(),
            open_project_open: false,
            open_project_error: None,
            project_picker: None,
            projects: Vec::new(),
            pending_remove_project: None,
            pending_relocate_project: None,
            blank_sessions: std::collections::HashSet::default(),
            input_drafts: HashMap::new(),
            sessions: Vec::new(),
            current_id: None,
            session: None,
            session_tree: None,
            session_cache: crate::session_state::SessionCache::default(),
            session_search_cache: crate::session_state::SessionSearchCache::default(),
            exit_pending: false,
            exit_started: None,
            display_messages: Vec::new(),
            archived_messages: Vec::new(),
            archived_open: false,
            pending_delete_session: None,
            pending_delete_message: None,
            session_filter: String::new(),
            editing_message: None,
            edit_buffer: String::new(),
            edit_error: None,
            input: String::new(),
            input_focused: false,
            input_kind: worker::InputKind::default(),
            prompt_history: crate::prompt_history::PromptHistory::default(),
            last_receipts: None,
            permission_mode,
            auto_scroll: true,
            jump_to_latest: false,
            palette_open: false,
            palette_query: String::new(),
            palette_index: 0,
            palette_focus: false,
            focus_session_search: false,
            sidebar_open: None,
            file_picker_open: false,
            file_query: String::new(),
            file_index: 0,
            file_focus: false,
            project_files: Vec::new(),
            project_files_scanned: false,
            file_match_cache: std::cell::RefCell::default(),
            file_scan_rx: None,
            checkpoint_count: 0,
            pending_rename_session: None,
            rename_buffer: String::new(),
            rename_error: None,
            running: false,
            turns: HashMap::new(),
            unread_sessions: std::collections::HashSet::new(),
            failed_sessions: std::collections::HashSet::new(),
            pending_permission: None,
            permission_queue: VecDeque::new(),
            plans: HashMap::new(),
            scheduled_plan_turns: HashMap::new(),
            pending_plans: VecDeque::new(),
            tray: None,
            quit_from_tray: false,
            last_usage: TokenUsage::default(),
            status: String::new(),
            skill_diagnostics: None,
            error: None,
            font_warning: None,
            font_path: None,
            egui_ctx: None,
            shot_path: None,
            shot_frames: 0,
            shot_requested: false,
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (loaded_settings, load_warning) = Settings::load_with_report();
        let mut app = Self::empty(loaded_settings);
        app.egui_ctx = Some(cc.egui_ctx.clone());
        if let Some(warning) = load_warning {
            app.error = Some(warning);
        }
        app.context_discovery.start();
        app.load_project_list();
        theme::apply(&cc.egui_ctx, app.settings.theme);
        app.font_path = crate::fonts::install(&cc.egui_ctx);
        if app.font_path.is_none() {
            app.font_warning = Some("未找到系统中文字体，请安装 fonts-noto-cjk 或微软雅黑".into());
        }
        app.tray = crate::tray::TrayState::new(&cc.egui_ctx);
        app.shot_path = std::env::var("TOY_GUI_SHOT").ok().map(PathBuf::from);
        if app.shot_path.is_some() {
            // 截图验证时直接看最新消息。
            app.jump_to_latest = true;
        }
        if !app.settings.last_project.is_empty() {
            let path = PathBuf::from(&app.settings.last_project);
            app.open_project(&path);
        }
        if let Ok(preview) = std::env::var("TOY_GUI_PREVIEW") {
            // 支持 settings / settings2 等写法，方便截图验证指定设置页。
            if let Some(section) = preview.strip_prefix("settings") {
                app.open_settings(section.parse().unwrap_or(0));
            }
        }
        if let Ok(needle) = std::env::var("TOY_GUI_SESSION") {
            // 截图验证时可以指定打开标题包含该关键字的会话。
            if let Some(id) = app
                .sessions
                .iter()
                .find(|summary| summary.title.contains(&needle))
                .map(|summary| summary.id.clone())
            {
                app.select_session(&id);
            }
        }
        app
    }

    pub(crate) fn open_project_dialog(&mut self) {
        self.pending_relocate_project = None;
        self.open_project_open = true;
        self.open_project_error = None;
        if let Some(root) = &self.project_root {
            self.project_input = crate::projects::display_path(root);
        }
    }

    pub(crate) fn refresh_session_body_matches(&mut self, query: &str) {
        let signature = self.session_search_signature();
        self.session_search_cache
            .refresh(query, signature, &self.projects, &self.session_cache);
    }

    pub(crate) fn session_body_snippet(
        &self,
        root: &std::path::Path,
        session_id: &str,
    ) -> Option<&str> {
        self.session_search_cache.snippet(root, session_id)
    }

    fn session_search_signature(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.projects.len().hash(&mut hasher);
        for project in &self.projects {
            project.root.hash(&mut hasher);
            project.sessions.len().hash(&mut hasher);
            for summary in &project.sessions {
                summary.id.hash(&mut hasher);
                summary.updated_at.hash(&mut hasher);
                summary.message_count.hash(&mut hasher);
            }
            self.session_cache
                .pending_count_for(&project.root)
                .hash(&mut hasher);
        }
        hasher.finish()
    }

    pub(crate) fn leave_settings(&mut self, ctx: &egui::Context) {
        if self.settings == self.draft {
            self.discard_settings(ctx);
        } else {
            self.confirm_leave_settings = true;
        }
    }

    pub(crate) fn discard_settings(&mut self, ctx: &egui::Context) {
        self.confirm_leave_settings = false;
        theme::apply(ctx, self.settings.theme);
        self.settings_open = false;
        self.settings_error = None;
    }

    pub(crate) fn open_settings(&mut self, section: usize) {
        self.confirm_leave_settings = false;
        self.draft = self.settings.clone();
        self.preset_index = detect_preset_index(&self.settings);
        self.settings_error = None;
        self.settings_section = section.min(6);
        self.settings_open = true;
    }

    pub(crate) fn open_project(&mut self, path: &std::path::Path) -> bool {
        // Normalize aliases before using the root as a running-task/cache key.
        let absolute = match path.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                let message = format!("无效路径: {error}");
                self.open_project_error = Some(message.clone());
                self.set_error(message);
                return false;
            }
        };
        if !absolute.is_dir() {
            let message = format!("不是项目目录: {}", crate::projects::display_path(&absolute));
            self.open_project_error = Some(message.clone());
            self.set_error(message);
            return false;
        }
        self.status.clear();
        self.save_input_draft();
        self.open_project_error = None;
        self.project_root = Some(absolute.clone());
        self.remember_workspace(&absolute);
        self.start_file_scan(absolute.clone());
        self.file_picker_open = false;
        self.file_query.clear();
        self.file_index = 0;
        self.settings.remember_project(&absolute.to_string_lossy());
        self.sync_project_settings();
        if let Err(error) = self.settings.save() {
            self.status = format!("设置保存失败: {error}");
        }
        self.current_id = None;
        self.session = None;
        self.session_tree = None;
        self.pending_delete_session = None;
        self.pending_delete_message = None;
        self.cancel_rename_session();
        self.display_messages.clear();
        self.cancel_edit();
        self.reload_sessions();
        if let Some(first) = self.sessions.first().map(|summary| summary.id.clone()) {
            self.select_session(&first);
        } else {
            self.new_session();
        }
        true
    }

    pub(crate) fn reload_sessions(&mut self) {
        let Some(root) = &self.project_root else {
            self.sessions.clear();
            return;
        };
        let root = root.clone();
        match self.session_cache.list(&root) {
            Ok(sessions) => self.sessions = sessions,
            Err(error) => self.set_error(format!("读取会话列表失败: {error}")),
        }
        self.refresh_workspace(&root);
    }

    pub(crate) fn select_session(&mut self, id: &str) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        match self.session_cache.load(&root, id) {
            Ok((session, tree)) => {
                self.save_input_draft();
                self.current_id = Some(id.to_string());
                let key = (root.clone(), id.to_string());
                self.unread_sessions.remove(&key);
                self.failed_sessions.remove(&key);
                if let Some(plan) = load_plan(&root, id) {
                    self.plans.insert(key, plan);
                } else {
                    self.plans.remove(&key);
                }
                self.restore_input_draft();
                self.session = Some(session);
                self.session_tree = Some(tree);
                self.cancel_edit();
                self.refresh_display();
                self.sync_running();
            }
            Err(error) => self.set_error(format!("打开会话失败: {error}")),
        }
    }

    pub(crate) fn new_session(&mut self) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if self
            .current_key()
            .is_some_and(|key| !self.turns.contains_key(&key))
            && self.session.as_ref().is_some_and(|s| {
                s.messages.is_empty() && s.archived.is_empty() && s.meta.parent_id.is_none()
            })
        {
            return;
        }
        let id = runtime::new_session_id();
        let tree = SessionTree::from_linear_session(&Session::new());
        match self.session_cache.save(&root, &id, &tree) {
            Ok((session, tree)) => {
                self.save_input_draft();
                self.session_tree = Some(tree);
                self.blank_sessions.insert((root.clone(), id.clone()));
                self.current_id = Some(id);
                self.restore_input_draft();
                self.session = Some(session);
                self.display_messages.clear();
                self.cancel_edit();
                self.last_usage = TokenUsage::default();
                self.reload_sessions();
                self.sync_running();
            }
            Err(error) => {
                self.reload_sessions();
                self.set_error(format!("新建会话未保存（内存已保留，ID {id}）: {error}"));
            }
        }
    }

    fn refresh_display(&mut self) {
        self.refresh_checkpoint_count();
        self.display_messages = match &self.session {
            Some(session) => build_display(&session.messages),
            None => Vec::new(),
        };
        if let Some(tree) = &self.session_tree {
            let notes = tree.active_display_entries();
            let mut start = 0;
            for message in &mut self.display_messages {
                if let Some(range) = notes.get(start..=message.source_index) {
                    message.reply_time = range
                        .iter()
                        .rev()
                        .flatten()
                        .find_map(|id| tree.reply_time(id));
                    let joined = range
                        .iter()
                        .filter_map(|id| tree.display_note((*id)?))
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    if !joined.is_empty() {
                        message.thinking = Some(joined);
                    }
                }
                start = message.source_index + 1;
            }
        }
        self.archived_messages = match (&self.session, self.archived_open) {
            (Some(session), true) => build_display(&session.archived),
            _ => Vec::new(),
        };
        self.last_usage = self
            .session
            .as_ref()
            .and_then(|session| {
                session
                    .messages
                    .iter()
                    .filter_map(|message| message.usage)
                    .next_back()
            })
            .unwrap_or_default();
    }

    fn persist(&mut self) -> bool {
        let (Some(root), Some(id), Some(tree)) = (
            self.project_root.clone(),
            self.current_id.clone(),
            self.session_tree.as_ref(),
        ) else {
            return false;
        };
        match self.session_cache.save(&root, &id, tree) {
            Ok((session, tree)) => {
                self.session = Some(session);
                self.session_tree = Some(tree);
                true
            }
            Err(error) => {
                self.refresh_display();
                self.reload_sessions();
                self.set_error(format!("保存会话失败（内存已保留）: {error}"));
                false
            }
        }
    }

    fn replace_messages(
        &mut self,
        messages: Vec<ConversationMessage>,
    ) -> Result<(), runtime::SessionError> {
        let tree = self
            .session_tree
            .as_mut()
            .ok_or_else(|| runtime::SessionError::Format("没有打开的会话树".into()))?;
        self.session = Some(tree.replace_active_messages(messages)?);
        Ok(())
    }

    fn current_key(&self) -> Option<SessionKey> {
        Some((self.project_root.clone()?, self.current_id.clone()?))
    }

    /// 切换工具权限并写入 gui.json，重启后继续生效。
    pub(crate) fn set_permission_mode(&mut self, mode: PermissionMode) {
        if self.permission_mode == mode && self.settings.permission_mode == mode {
            return;
        }
        self.permission_mode = mode;
        self.settings.permission_mode = mode;
        self.draft.permission_mode = mode;
        if let Err(error) = self.settings.save() {
            self.set_error(format!("保存权限模式失败：{error}"));
        }
    }

    /// 模式在下一轮快照中生效；当前运行任务继续使用开始时的配置。
    pub(crate) fn set_redteam_enabled(&mut self, enabled: bool) {
        self.update_selection(|selection| selection.redteam = Some(enabled));
        self.status = format!(
            "红队小猫模式已{}，下一轮生效",
            if enabled { "开启" } else { "关闭" }
        );
    }

    pub(crate) fn update_selection(
        &mut self,
        change: impl FnOnce(&mut crate::settings::SessionSelection),
    ) {
        if self.current_key().is_none() {
            self.new_session();
        }
        let Some(key) = self.current_key() else {
            return;
        };
        let mut next = self.settings.clone();
        change(
            next.session_selections
                .entry(serde_json::to_string(&key).unwrap_or_default())
                .or_default(),
        );
        match next.save() {
            Ok(()) => {
                self.draft.session_selections = next.session_selections.clone();
                self.settings = next;
            }
            Err(error) => self.set_error(format!("保存会话配置失败：{error}")),
        }
    }

    pub(crate) fn selected_settings(&self) -> Settings {
        self.settings_for(self.current_key().as_ref())
    }

    fn settings_for(&self, key: Option<&SessionKey>) -> Settings {
        let mut settings = self.settings.clone();
        settings.redteam_enabled = false;
        if self.settings.session_selections.is_empty() {
            return settings;
        }
        if let Some(selection) = key
            .and_then(|k| serde_json::to_string(k).ok())
            .and_then(|k| self.settings.session_selections.get(&k))
        {
            if let Some((custom, name, url, model)) = &selection.preset {
                if *custom {
                    if let Some(p) = self.settings.custom_presets.iter().find(|p| {
                        &p.name == name
                            && &p.base_url == url
                            && (p.model == *model
                                || p.additional_models.lines().any(|id| id.trim() == model))
                    }) {
                        settings.apply_custom_preset(p);
                        settings.model.clone_from(model);
                    }
                } else if let Some(p) = crate::settings::PRESETS.iter().find(|p| p.name == name) {
                    settings.apply_builtin_preset(p);
                    settings.model.clone_from(model);
                }
            }
            if let Some(value) = selection.redteam {
                settings.redteam_enabled = value;
            }
        }
        settings
    }

    pub(crate) fn current_skill_diagnostics(&self) -> Option<&[runtime::ResourceDiagnostic]> {
        let (key, diagnostics) = self.skill_diagnostics.as_ref()?;
        (self.current_key().as_ref() == Some(key)).then_some(diagnostics.as_slice())
    }

    pub(crate) fn set_error(&mut self, message: impl Into<String>) {
        let mut msg = message.into();
        if !msg.contains("排查建议：") && !msg.contains("已自动压缩") {
            if let Some(hint) = api::error_remediation_hint(&msg) {
                msg.push_str("\n排查建议：");
                msg.push_str(hint);
            }
        }
        self.error = Some(msg);
        self.status.clear();
    }

    /// 会话估算 token 超过阈值或请求预算不足时，把早期消息压缩成摘要并立即写盘。
    pub(crate) fn auto_compact_if_needed(&mut self) -> bool {
        const RESERVED_SYSTEM_PROMPT_TOKENS: usize = 4_000;
        const RESERVED_TOOL_DEFINITION_TOKENS: usize = 4_000;
        const SAFETY_MARGIN_TOKENS: usize = 1_000;

        let settings = self.turn_settings();
        // Stateful Codex owns its context and compression. A local fallback
        // capacity must never discard history or rewrite its transcript.
        if settings.protocol == crate::settings::ApiProtocol::CodexAppServer {
            return false;
        }
        let threshold = settings.auto_compact_tokens as usize;
        let Some(session) = self.session.as_ref() else {
            return false;
        };
        let estimated_tokens = runtime::estimate_session_tokens(session);
        let mut budget = runtime::TokenBudget::from_parts(
            settings.context_window as usize,
            "",
            session,
            0,
            self.input.trim(),
            settings.max_tokens as usize,
            SAFETY_MARGIN_TOKENS,
        );
        // The worker builds the final system prompt and tool definitions after
        // this UI-side check. Reserve conservative space for both so a session
        // does not look safe merely because those sections are not available here.
        budget.system_prompt_tokens = RESERVED_SYSTEM_PROMPT_TOKENS;
        budget.tool_definition_tokens = RESERVED_TOOL_DEFINITION_TOKENS;
        if estimated_tokens < threshold && !budget.needs_compaction() {
            return false;
        }
        if self.running {
            return false;
        }
        let Some(removed) = self.compact_history() else {
            return false;
        };
        self.status = format!("上下文较长，已压缩 {removed} 条历史消息并保存");
        true
    }

    /// 上游已判定上下文超限时使用：跳过阈值，直接压缩并写盘。
    pub(crate) fn force_compact(&mut self) -> Option<usize> {
        if self.running {
            return None;
        }
        self.compact_history()
    }

    /// 把早期消息压缩成摘要并立即写盘，返回被压缩的消息数。
    fn compact_history(&mut self) -> Option<usize> {
        let tree = self.session_tree.as_mut()?;
        let result = match tree.apply_compaction(runtime::CompactionConfig {
            max_estimated_tokens: 0,
            ..runtime::CompactionConfig::default()
        }) {
            Ok(result) => result,
            Err(error) => {
                self.set_error(format!("压缩失败: {error}"));
                return None;
            }
        };
        if result.removed_message_count == 0 {
            return None;
        }
        self.session = Some(result.compacted_session);
        let saved = self.persist();
        self.refresh_display();
        saved.then_some(result.removed_message_count)
    }

    pub(crate) fn send_message(&mut self) {
        if self.exit_pending {
            return;
        }
        if self
            .current_key()
            .is_some_and(|key| self.turns.contains_key(&key))
        {
            self.queue_message();
            return;
        }
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(root) = self.project_root.clone() else {
            self.set_error("请先打开项目");
            return;
        };
        let Some(session_id) = self.current_id.clone() else {
            self.set_error("请先打开项目");
            return;
        };
        if self.session.is_none() {
            self.set_error("请先打开项目");
            return;
        }
        if self.selected_settings().token.trim().is_empty() {
            self.set_error("请先在设置中填写 API Token");
            self.open_settings(0);
            return;
        }
        self.auto_compact_if_needed();
        if !self.persist() {
            return;
        }
        let Some(tree) = self.session_tree.clone() else {
            return;
        };
        self.auto_scroll = true;
        self.jump_to_latest = true;
        self.prompt_history.push(&text);
        self.input.clear();
        self.spawn_turn_for(root, session_id, tree, text, "生成中…".to_string());
    }

    /// 为任意会话启动一轮 Runtime（当前输入的发送与计划自动推进共用）。
    fn spawn_turn_for(
        &mut self,
        root: PathBuf,
        session_id: String,
        tree: SessionTree,
        text: String,
        status: String,
    ) {
        self.blank_sessions
            .remove(&(root.clone(), session_id.clone()));
        self.scheduled_plan_turns
            .remove(&(root.clone(), session_id.clone()));
        let session_title = self
            .sessions
            .iter()
            .find(|summary| summary.id == session_id)
            .map_or_else(|| "对话".to_string(), |summary| summary.title.clone());
        self.error = None;
        self.status = status;
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let control = TurnControl::new(cancel.clone());
        let settings =
            self.budget_settings(self.settings_for(Some(&(root.clone(), session_id.clone()))));
        self.turns.insert(
            (root.clone(), session_id.clone()),
            RunningTurn {
                model_key: crate::settings::model_key(
                    &settings.active_endpoint,
                    &settings.base_url,
                    &settings.model,
                ),
                project_root: root.clone(),
                session_id: session_id.clone(),
                session_title,
                pending_user: Some(text.clone()),
                stream_text: String::new(),
                live_phases: Vec::new(),
                stream_thinking: String::new(),
                live_tools: Vec::new(),
                started: std::time::Instant::now(),
                cancel: cancel.clone(),
                control: control.clone(),
                receipts: Vec::new(),
                rx,
            },
        );
        self.sync_running();
        let request = TurnRequest {
            project_root: root,
            session_id,
            tree,
            settings,
            permission_mode: self.permission_mode,
            user_input: text,
        };
        if let Some(ctx) = self.egui_ctx.clone() {
            worker::spawn_turn_notifying(request, tx, control, ctx);
        } else {
            worker::spawn_turn(request, tx, control);
        }
    }

    /// 当前会话是否就是后台正在生成的那一个。
    fn sync_running(&mut self) {
        self.running = self
            .current_key()
            .is_some_and(|key| self.turns.contains_key(&key));
    }

    pub(crate) fn is_session_running(&self, id: &str) -> bool {
        self.project_root
            .as_ref()
            .is_some_and(|root| self.turns.contains_key(&(root.clone(), id.to_owned())))
    }

    pub(crate) fn any_turn_running(&self) -> bool {
        !self.turns.is_empty()
    }

    pub(crate) fn is_viewing_turn(&self, turn: &RunningTurn) -> bool {
        self.project_root.as_ref() == Some(&turn.project_root)
            && self.current_id.as_deref() == Some(turn.session_id.as_str())
    }

    pub(crate) fn resolve_permission(&mut self, decision: runtime::PermissionPromptDecision) {
        if let Some(pending) = self.pending_permission.take() {
            let _ = pending.reply.send(decision);
        }
        self.advance_permission();
    }

    pub(crate) fn current_turn(&self) -> Option<&RunningTurn> {
        self.current_key().and_then(|key| self.turns.get(&key))
    }

    pub(crate) fn current_plan(&self) -> Option<&SessionPlan> {
        self.current_key().and_then(|key| self.plans.get(&key))
    }

    pub(crate) fn clear_current_plan(&mut self) {
        if let Some(key) = self.current_key() {
            self.scheduled_plan_turns.remove(&key);
            self.plans.remove(&key);
            remove_plan(&key.0, &key.1);
            self.status = "已清除当前会话的计划".into();
        }
    }

    /// 模型通过 `SubmitPlan` 提交计划：首次创建需要用户批准，之后只合并步骤状态。
    fn handle_plan_request(
        &mut self,
        key: &SessionKey,
        mut steps: Vec<worker::PlanStep>,
        reply: std::sync::mpsc::Sender<worker::PlanDecision>,
    ) {
        ensure_step_ids(&mut steps);
        if let Some(plan) = self.plans.get_mut(key).filter(|plan| {
            plan.approved
                && plan
                    .steps
                    .iter()
                    .any(|step| step.status != worker::PlanStepStatus::Completed)
        }) {
            let mut remaining = 0;
            for (index, existing) in plan.steps.iter_mut().enumerate() {
                // 优先按稳定 id 匹配，其次按标题，最后按序号兜底。
                let incoming = steps
                    .iter()
                    .find(|step| !step.id.is_empty() && step.id == existing.id)
                    .or_else(|| {
                        steps
                            .iter()
                            .find(|step| step.title.trim() == existing.title.trim())
                    })
                    .or_else(|| steps.get(index));
                if let Some(incoming) = incoming {
                    existing.status = incoming.status;
                }
                if existing.status != worker::PlanStepStatus::Completed {
                    remaining += 1;
                }
            }
            if remaining == 0 {
                plan.auto_continue = false;
            }
            let _ = save_plan(&key.0, &key.1, plan);
            let summary = plan_summary(&plan.steps);
            let message = if remaining == 0 {
                format!(
                    "计划状态已更新（列表内容保持不变）。{summary}\n所有步骤均已完成，请给出最终总结，无需再调用 SubmitPlan。"
                )
            } else {
                format!(
                    "计划状态已更新（列表内容保持不变）。{summary}\n请继续执行下一个未完成步骤；开始或完成步骤后再次调用 SubmitPlan 只更新状态。"
                )
            };
            let _ = reply.send(worker::PlanDecision {
                approved: true,
                message,
            });
            return;
        }
        if self.exit_pending || !self.turns.contains_key(key) {
            let _ = reply.send(worker::PlanDecision {
                approved: false,
                message: "计划请求已失效：当前对话没有在运行。".into(),
            });
            return;
        }
        self.status = "AI 提交了执行计划，等待批准…".into();
        self.pending_plans.push_back(PendingPlan {
            key: key.clone(),
            steps,
            reply,
        });
    }

    pub(crate) fn resolve_plan_approval(&mut self, approved: bool) {
        let Some(pending) = self.pending_plans.pop_front() else {
            return;
        };
        let viewing = self.current_key().as_ref() == Some(&pending.key);
        if approved && (self.exit_pending || !self.turns.contains_key(&pending.key)) {
            let _ = pending.reply.send(worker::PlanDecision {
                approved: false,
                message: "计划请求已失效：当前对话已停止。".into(),
            });
            return;
        }
        if approved {
            let summary = plan_summary(&pending.steps);
            let plan = SessionPlan {
                steps: pending.steps,
                approved: true,
                auto_continue: true,
                continuations: 0,
            };
            let _ = save_plan(&pending.key.0, &pending.key.1, &plan);
            self.plans.insert(pending.key.clone(), plan);
            let _ = pending.reply.send(worker::PlanDecision {
                approved: true,
                message: format!(
                    "用户已批准计划，并可能修改过步骤，请以下面的列表为准：\n{summary}\n请严格按列表顺序逐步执行；开始或完成某一步后调用 SubmitPlan 只更新状态（不要修改步骤内容）；全部完成后把所有步骤标记为 completed 并给出总结。遇到需要用户手动确认或手动测试的环节时不要停下等待，先自问「该任务是否阻塞流程，如果不阻塞请继续」，不阻塞就继续推进。"
                ),
            });
            if viewing {
                self.status = "已批准计划，开始执行".into();
            }
        } else {
            let _ = pending.reply.send(worker::PlanDecision {
                approved: false,
                message: "用户拒绝了该计划。请不要执行计划步骤，先向用户说明并等待新的指示。"
                    .into(),
            });
            if viewing {
                self.status = "已拒绝计划".into();
            }
        }
    }

    /// 每轮成功结束后检查计划：仍有未完成步骤时自动向同一会话发送核对/继续指令。
    fn maybe_continue_plan(&mut self, key: &SessionKey, tree: SessionTree) {
        if self.exit_pending || self.turns.contains_key(key) {
            return;
        }
        let viewing = self.current_key().as_ref() == Some(key);
        let title = plan_title(self, key);
        let prompt = {
            let Some(plan) = self.plans.get_mut(key) else {
                return;
            };
            if !plan.approved || !plan.auto_continue {
                return;
            }
            let remaining = plan
                .steps
                .iter()
                .filter(|step| step.status != worker::PlanStepStatus::Completed)
                .count();
            if remaining == 0 {
                plan.auto_continue = false;
                let _ = save_plan(&key.0, &key.1, plan);
                return;
            }
            if plan.continuations >= MAX_PLAN_CONTINUATIONS {
                plan.auto_continue = false;
                let _ = save_plan(&key.0, &key.1, plan);
                self.status = "计划自动推进次数已达上限，请手动检查计划".into();
                return;
            }
            plan.continuations += 1;
            let _ = save_plan(&key.0, &key.1, plan);
            plan_continuation_prompt(plan)
        };
        let status = if viewing {
            "按计划继续推进…".to_string()
        } else {
            format!("「{title}」按计划继续推进…")
        };
        self.spawn_turn_for(key.0.clone(), key.1.clone(), tree, prompt, status);
    }

    pub(crate) fn stop_active_turn(&mut self) {
        if let Some(key) = self.current_key() {
            self.interrupt_turn(&key);
            self.status = "正在停止，未消费队列已清空，等待 Runtime 收尾并保存…".into();
        }
        self.deny_active_permission();
        // Keep the task until the canonical SessionFinished event.
    }

    fn try_finish_exit(&mut self) -> Result<bool, String> {
        if !self.exit_pending || !self.turns.is_empty() {
            return Ok(false);
        }
        self.session_cache.retry_pending()?;
        for (root, id) in self.blank_sessions.clone() {
            if let Ok((session, tree)) = runtime::load_session_state(&root, &id) {
                if session.messages.is_empty()
                    && session.archived.is_empty()
                    && tree.active_entry_id().is_none()
                {
                    runtime::delete_session(&root, &id).map_err(|e| e.to_string())?;
                    self.session_cache.forget(&root, &id);
                }
            }
            self.blank_sessions.remove(&(root, id));
        }
        Ok(true)
    }

    fn request_exit(&mut self) {
        if self.exit_pending {
            if self
                .exit_started
                .is_some_and(|start| start.elapsed().as_secs() >= 10)
            {
                if let Err(error) = self.session_cache.retry_pending() {
                    self.status = format!("无法保存会话：{error}");
                    return;
                }
                self.turns.clear();
            }
            return;
        }
        self.exit_started = Some(std::time::Instant::now());
        self.exit_pending = true;
        self.scheduled_plan_turns.clear();
        for key in self.turns.keys().cloned().collect::<Vec<_>>() {
            self.interrupt_turn(&key);
        }
        self.deny_all_permissions();
        self.status = "正在停止所有任务并保存会话…".into();
    }

    /// Developer helper: `TOY_GUI_SHOT=<path>` saves a PNG of the window once
    /// it has rendered a few frames, then exits. Used for visual verification.
    fn capture_if_requested(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot_path.clone() else {
            return;
        };
        if let Some(image) = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        }) {
            save_png(&path, &image);
            // 截图模式要真正退出，不能被“关闭时收进托盘”的逻辑拦下。
            self.quit_from_tray = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.shot_path = None;
            return;
        }
        if self.shot_requested {
            return;
        }
        self.shot_frames += 1;
        // 留够帧数，滚动到最新消息的动画要跑完才能截到真实位置。
        if self.shot_frames >= 24 {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint();
    }

    #[allow(clippy::too_many_lines)]
    fn poll_worker(&mut self, _ctx: &egui::Context) {
        let ids = self.turns.keys().cloned().collect::<Vec<_>>();
        let mut finished = Vec::new();
        for id in ids {
            let events = self
                .turns
                .get(&id)
                .map_or_else(Vec::new, |turn| {
                    let mut events = Vec::new();
                    loop {
                        match turn.rx.try_recv() {
                            Ok(event) => events.push(event),
                            Err(std::sync::mpsc::TryRecvError::Empty) => break,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                if !events.iter().any(|event| matches!(event, UiEvent::SessionFinished { .. })) {
                                    events.push(UiEvent::SessionFinished { tree: None, error: Some("后台任务已断开，未取得最终 Runtime 状态；没有用显示文本重建历史".into()), save_error: None });
                                }
                                break;
                            }
                        }
                    }
                    events
                });
            let mut pending_text_delta = String::new();
            let mut pending_thinking_delta = String::new();
            let flush_deltas = |turns: &mut HashMap<SessionKey, RunningTurn>,
                                id: &SessionKey,
                                text_buf: &mut String,
                                thinking_buf: &mut String| {
                if !text_buf.is_empty() {
                    if let Some(turn) = turns.get_mut(id) {
                        append_bounded(&mut turn.stream_text, text_buf, MAX_LIVE_TEXT_CHARS);
                    }
                    text_buf.clear();
                }
                if !thinking_buf.is_empty() {
                    if let Some(turn) = turns.get_mut(id) {
                        append_bounded(
                            &mut turn.stream_thinking,
                            thinking_buf,
                            MAX_LIVE_THINKING_CHARS,
                        );
                    }
                    thinking_buf.clear();
                }
            };
            for event in events {
                if let UiEvent::Agent(runtime::AgentEvent::TextDelta(text)) = event {
                    pending_text_delta.push_str(&text);
                    continue;
                }
                if let UiEvent::ThinkingDelta(text) = event {
                    pending_thinking_delta.push_str(&text);
                    continue;
                }
                flush_deltas(
                    &mut self.turns,
                    &id,
                    &mut pending_text_delta,
                    &mut pending_thinking_delta,
                );
                match event {
                    UiEvent::SkillDiagnostics(diagnostics) => {
                        self.skill_diagnostics =
                            Some((id.clone(), diagnostics.into_iter().take(512).collect()));
                    }
                    event @ (UiEvent::OwnerStarted { .. }
                    | UiEvent::InputRecorded { .. }
                    | UiEvent::InputsDiscarded { .. }
                    | UiEvent::OwnerFinished { .. }) => self.handle_batch_event(&id, event),
                    UiEvent::Agent(agent_event) => match agent_event {
                        runtime::AgentEvent::ContextBudget {
                            used_tokens,
                            context_window,
                            utilization_percent,
                            needs_compaction,
                        } => {
                            if needs_compaction && self.current_key().as_ref() == Some(&id) {
                                self.status = format!("上下文预算不足（{used_tokens}/{context_window}，{utilization_percent}%），本轮完成后将压缩历史");
                            }
                        }
                        runtime::AgentEvent::ToolCallStart { name, input, .. } => {
                            if let Some(turn) = self.turns.get_mut(&id) {
                                if !turn.stream_text.trim().is_empty() {
                                    let at = time::OffsetDateTime::now_utc().unix_timestamp();
                                    turn.live_phases
                                        .push((std::mem::take(&mut turn.stream_text), at));
                                }
                                turn.live_tools.push(LiveTool {
                                    name,
                                    input,
                                    output: None,
                                });
                            }
                        }
                        runtime::AgentEvent::ToolCallEnd {
                            output,
                            is_error,
                            duration_ms,
                            exit_code,
                            cancelled,
                            timed_out,
                            ..
                        } => {
                            if let Some(tool) = self
                                .turns
                                .get_mut(&id)
                                .and_then(|turn| turn.live_tools.last_mut())
                            {
                                let status = if cancelled {
                                    "cancelled".to_string()
                                } else if timed_out {
                                    "timed out".to_string()
                                } else if let Some(code) = exit_code {
                                    format!("exit code {code}")
                                } else if is_error {
                                    "error".to_string()
                                } else {
                                    "ok".to_string()
                                };
                                tool.output = Some((
                                    format!("{output}\n\n[耗时 {duration_ms} ms · {status}]"),
                                    is_error || cancelled || timed_out,
                                ));
                            }
                        }
                        runtime::AgentEvent::CompactionStart => {
                            if self.current_key().as_ref() == Some(&id) {
                                self.status = "正在压缩早期历史以释放上下文空间…".to_string();
                            }
                        }
                        runtime::AgentEvent::CompactionEnd {
                            removed_message_count,
                        } => {
                            if self.current_key().as_ref() == Some(&id) && removed_message_count > 0
                            {
                                self.status = format!(
                                    "已完成上下文压缩（已归档 {removed_message_count} 条早期消息）"
                                );
                            }
                        }
                        runtime::AgentEvent::AgentError(message)
                            if self.current_key().as_ref() == Some(&id) =>
                        {
                            self.set_error(message);
                        }
                        _ => {}
                    },
                    UiEvent::PermissionRequest { request, reply } => {
                        if self.exit_pending
                            || self.turns.get(&id).is_none_or(|turn| {
                                turn.cancel.load(std::sync::atomic::Ordering::Acquire)
                            })
                        {
                            let _ = reply.send(runtime::PermissionPromptDecision::Deny {
                                reason: "运行已取消".into(),
                            });
                        } else {
                            self.permission_queue.push_back(PendingPermission {
                                key: id.clone(),
                                request,
                                reply,
                            });
                            self.advance_permission();
                            self.status = "等待权限确认…".to_string();
                        }
                    }
                    UiEvent::PlanRequest { steps, reply } => {
                        self.handle_plan_request(&id, steps, reply);
                    }
                    UiEvent::RetryScheduled {
                        attempt,
                        max_attempts,
                        delay_secs,
                        error,
                    } => {
                        let viewing = self.current_key().as_ref() == Some(&id);
                        let reason = if crate::client::is_context_overflow_message(&error) {
                            "上游上下文已满，正在重建远端线程".to_string()
                        } else if crate::client::is_gateway_turn_timeout_message(&error) {
                            "上游 Codex 执行超时，正在重建远端线程".to_string()
                        } else if crate::client::is_remote_thread_lost_message(&error) {
                            "上游会话线程已失效，正在重建".to_string()
                        } else {
                            format!("上游暂时不可用：{}", truncate_chars(&error, 120))
                        };
                        if viewing {
                            self.status = format!(
                                "{reason}；{delay_secs} 秒后自动重试（{attempt}/{max_attempts}）"
                            );
                        } else if let Some(turn) = self.turns.get(&id) {
                            self.status = format!(
                                "「{}」{reason}，{delay_secs} 秒后自动重试（{attempt}/{max_attempts}）",
                                turn.session_title
                            );
                        }
                    }
                    UiEvent::ThinkingDelta(_) => {}
                    UiEvent::SessionFinished {
                        tree,
                        error,
                        save_error,
                    } => {
                        finished.push((id.clone(), tree, error, save_error));
                    }
                }
            }
            flush_deltas(
                &mut self.turns,
                &id,
                &mut pending_text_delta,
                &mut pending_thinking_delta,
            );
        }
        for (id, tree, error, save_error) in finished {
            self.learn_context_limit(&id, error.as_deref());
            self.finish_turn(&id, tree, error, save_error);
        }
    }

    pub(crate) fn learn_context_limit(&mut self, id: &SessionKey, error: Option<&str>) {
        let Some(limit) = error.and_then(crate::client::reported_context_limit) else {
            return;
        };
        let Some(turn) = self.turns.get(id) else {
            return;
        };
        let key = turn.model_key.clone();
        let profile = self
            .settings
            .model_parameters
            .entry(key.clone())
            .or_default();
        if profile.reported_context == limit {
            return;
        }
        profile.reported_context = limit;
        self.draft
            .model_parameters
            .entry(key)
            .or_default()
            .reported_context = limit;
        if let Err(err) = self.settings.save() {
            self.status = format!("容量已校准，但未能保存：{err}");
        }
    }

    fn record_turn_badge(&mut self, key: &SessionKey, viewing: bool, succeeded: bool) {
        if viewing {
            self.unread_sessions.remove(key);
            self.failed_sessions.remove(key);
        } else if succeeded {
            self.failed_sessions.remove(key);
            self.unread_sessions.insert(key.clone());
        } else {
            self.unread_sessions.remove(key);
            self.failed_sessions.insert(key.clone());
        }
    }

    fn finish_turn(
        &mut self,
        key: &SessionKey,
        tree: Option<SessionTree>,
        error: Option<String>,
        save_error: Option<String>,
    ) {
        let Some(turn) = self.turns.remove(key) else {
            return;
        };
        let turn_title = turn.session_title.clone();
        self.remember_receipts(key, turn.receipts);
        if save_error.is_some() || tree.is_none() {
            self.exit_pending = false;
        }
        let succeeded = error.is_none() && save_error.is_none();
        let final_tree = tree.clone();
        let viewing = self.current_key().as_ref() == Some(key);
        self.deny_permissions_for(key);
        if let Some(tree) = tree {
            if save_error.is_some() {
                self.session_cache.remember_failure(
                    &turn.project_root,
                    &turn.session_id,
                    tree.clone(),
                );
            } else {
                // A worker save supersedes any older failed GUI save for this key.
                self.session_cache
                    .forget(&turn.project_root, &turn.session_id);
            }
            if viewing {
                match tree.restore_session() {
                    Ok(session) => {
                        self.session = Some(session);
                        self.session_tree = Some(tree);
                        self.refresh_display();
                    }
                    Err(error) => self.set_error(format!("读取最终 Runtime 状态失败: {error}")),
                }
            }
        }
        self.reload_sessions();
        if self.project_root.as_ref() != Some(&key.0) {
            self.refresh_workspace(&key.0);
        }
        self.sync_running();
        self.record_turn_badge(key, viewing, succeeded);
        if viewing {
            if let Some(error) = save_error {
                self.set_error(format!("保存失败（内存状态已保留）: {error}"));
            } else if let Some(error) = error {
                if crate::client::is_context_overflow_message(&error) {
                    let removed = self.force_compact();
                    self.set_error(context_overflow_message(&error, removed));
                } else if crate::client::is_gateway_turn_timeout_message(&error) {
                    self.set_error(gateway_turn_timeout_message(&error));
                } else if crate::client::is_remote_thread_lost_message(&error) {
                    self.set_error(remote_thread_lost_message(&error));
                } else {
                    self.set_error(error);
                }
            } else {
                self.status = "完成".to_string();
                if !self.exit_pending {
                    self.auto_compact_if_needed();
                }
            }
        } else if let Some(error) = save_error {
            self.set_error(format!("「{turn_title}」保存失败（内存已保留）：{error}"));
        } else if let Some(error) = error {
            if crate::client::is_context_overflow_message(&error) {
                self.status =
                    format!("「{turn_title}」上游上下文已用尽，请打开该会话重新发送或新建会话");
            } else if crate::client::is_gateway_turn_timeout_message(&error) {
                self.status = format!("「{turn_title}」上游 Codex 执行超时，请打开该会话重新发送");
            } else if crate::client::is_remote_thread_lost_message(&error) {
                self.status = format!("「{turn_title}」上游会话线程已失效，请打开该会话重试");
            } else {
                self.status = format!("「{turn_title}」生成失败：{error}");
            }
        } else {
            self.status = format!("「{turn_title}」已完成");
        }
        if succeeded {
            if let Some(tree) = final_tree {
                if !self.exit_pending
                    && self.plans.get(key).is_some_and(|plan| {
                        plan.approved
                            && plan.auto_continue
                            && plan.continuations < MAX_PLAN_CONTINUATIONS
                            && plan
                                .steps
                                .iter()
                                .any(|step| step.status != worker::PlanStepStatus::Completed)
                    })
                {
                    self.scheduled_plan_turns.insert(
                        key.clone(),
                        std::time::Instant::now() + std::time::Duration::from_secs(60),
                    );
                    self.status = format!("「{turn_title}」将在 60 秒后继续推进计划");
                } else {
                    self.maybe_continue_plan(key, tree);
                }
            }
        }
    }

    pub(crate) fn branch_from(&mut self, source_index: usize) {
        if self.running {
            self.set_error("生成中，无法创建分支");
            return;
        }
        let (Some(root), Some(current_id), Some(session)) = (
            self.project_root.clone(),
            self.current_id.clone(),
            self.session.clone(),
        ) else {
            return;
        };
        if source_index >= session.messages.len() {
            return;
        }
        let keep = session.clean_prefix_len(source_index + 1);
        let mut child = Session::new();
        child.messages = session.messages[..keep].to_vec();
        child.archived = session.archived;
        child.meta.parent_id = Some(current_id);
        child.meta.fork_index = Some(keep);
        self.save_branch(&root, &child, false);
    }

    /// 打开“早期对话”窗口，展示被压缩掉的消息。
    pub(crate) fn open_archived(&mut self) {
        self.archived_open = true;
        self.refresh_display();
    }

    pub(crate) fn close_archived(&mut self) {
        self.archived_open = false;
        self.archived_messages.clear();
    }

    /// 从已压缩的早期消息处开新分支。
    pub(crate) fn branch_from_archived(&mut self, source_index: usize) {
        if self.running {
            self.set_error("生成中，无法创建分支");
            return;
        }
        let (Some(root), Some(current_id), Some(session)) = (
            self.project_root.clone(),
            self.current_id.clone(),
            self.session.clone(),
        ) else {
            return;
        };
        if source_index >= session.archived.len() {
            return;
        }
        let keep = Session::clean_prefix_len_of(&session.archived, source_index + 1);
        if keep == 0 {
            self.set_error("这里没有可用的分支点");
            return;
        }
        let mut child = Session::new();
        child.messages = session.archived[..keep].to_vec();
        child.meta.parent_id = Some(current_id);
        child.meta.fork_index = Some(keep);
        self.save_branch(&root, &child, true);
    }

    fn save_branch(&mut self, root: &std::path::Path, child: &Session, from_archive: bool) {
        let id = runtime::new_session_id();
        let tree = SessionTree::from_linear_session(child);
        // 分支继承父会话的计划，避免同一份计划在分支里丢失。
        if let Some(parent) = self.current_id.clone() {
            if let Some(plan) = self.plans.get(&(root.to_path_buf(), parent)).cloned() {
                let _ = save_plan(root, &id, &plan);
                self.plans.insert((root.to_path_buf(), id.clone()), plan);
            }
        }
        match self.session_cache.save(root, &id, &tree) {
            Ok(_) => {
                if from_archive {
                    self.close_archived();
                }
                self.reload_sessions();
                self.select_session(&id);
                self.status = "已创建分支会话".into();
            }
            Err(error) => {
                self.reload_sessions();
                self.set_error(format!("创建分支失败（内存已保留，ID {id}）: {error}"));
            }
        }
    }

    /// 重新生成最后一条回答：截断到最后一条用户消息之前，再发送同样的内容。
    pub(crate) fn regenerate_last(&mut self) {
        if self.running {
            self.set_error("生成中，无法重新生成");
            return;
        }
        let Some(session) = &self.session else {
            self.set_error("当前没有可重新生成的对话");
            return;
        };
        let Some(user_index) = session
            .messages
            .iter()
            .rposition(|message| message.role == MessageRole::User)
        else {
            self.set_error("没有找到可重新生成的用户消息");
            return;
        };
        let text = join_text(&session.messages[user_index].blocks)
            .trim()
            .to_string();
        if text.is_empty() {
            self.set_error("上一条用户消息为空");
            return;
        }
        let mut candidate = session.clone();
        candidate.truncate_to_clean_prefix(user_index);
        if let Err(error) = self.replace_messages(candidate.messages) {
            self.set_error(format!("重新生成失败: {error}"));
            return;
        }
        if !self.persist() {
            return;
        }
        self.refresh_display();
        self.input = text;
        self.send_message();
    }

    /// 整段对话的 Markdown 文本，用于复制或粘贴到其他工具。
    pub(crate) fn conversation_text(&self) -> String {
        let mut output = String::new();
        for message in &self.display_messages {
            let speaker = match message.role {
                MessageRole::User => "你",
                MessageRole::Assistant => "Toy",
                _ => continue,
            };
            let text = message.text.trim();
            if text.is_empty() {
                continue;
            }
            output.push_str("### ");
            output.push_str(speaker);
            output.push_str("\n\n");
            output.push_str(text);
            output.push_str("\n\n");
        }
        output.trim_end().to_string()
    }

    /// Formats a copyable session status report inspired by Codex CLI `/status`.
    pub(crate) fn session_status_report(&self) -> String {
        let mut lines = Vec::new();
        if let Some(root) = &self.project_root {
            lines.push(format!("Project: {}", crate::projects::display_path(root)));
        }
        if let Some(id) = &self.current_id {
            lines.push(format!("Session ID: {id}"));
        }
        let model = self.selected_settings().model;
        if !model.trim().is_empty() {
            lines.push(format!("Model: {model}"));
        }
        lines.push(format!("Permission mode: {:?}", self.permission_mode));
        lines.push(format!("Checkpoints: {}", self.checkpoint_count));
        if let Some(session) = &self.session {
            lines.push(format!("Title: {}", session.title()));
            lines.push(format!("Pinned: {}", session.meta.pinned));
            lines.push(
                session
                    .stats()
                    .format_status_report((!model.trim().is_empty()).then_some(model.as_str())),
            );
        } else {
            lines.push("Session: (none loaded)".to_string());
        }
        lines.join("\n")
    }

    pub(crate) fn delete_message(&mut self, source_index: usize) {
        if self.running {
            self.set_error("生成中，无法删除消息");
            return;
        }
        let Some(mut session) = self.session.clone() else {
            return;
        };
        if let Err(error) = session
            .remove_message(source_index)
            .and_then(|()| self.replace_messages(session.messages))
        {
            self.set_error(format!("删除消息失败: {error}"));
            return;
        }
        let saved = self.persist();
        self.reload_sessions();
        self.refresh_display();
        if saved {
            self.status = "已删除该条回答（仅移出上下文，历史仍保留）".to_string();
        }
    }

    pub(crate) fn begin_edit_message(&mut self, source_index: usize) {
        if self.running {
            self.set_error("生成中，无法编辑消息");
            return;
        }
        let Some(message) = self
            .session
            .as_ref()
            .and_then(|session| session.messages.get(source_index))
        else {
            return;
        };
        if !matches!(
            message.role,
            MessageRole::User | MessageRole::Assistant | MessageRole::System
        ) {
            return;
        }
        self.edit_buffer = join_text(&message.blocks);
        self.editing_message = Some(source_index);
        self.edit_error = None;
    }

    /// 正在编辑的消息是否是用户提问。
    pub(crate) fn editing_is_user(&self) -> bool {
        self.editing_message
            .and_then(|index| self.session.as_ref()?.messages.get(index))
            .is_some_and(|message| message.role == MessageRole::User)
    }

    /// 正在编辑的消息是否是压缩后的记忆摘要。
    pub(crate) fn editing_is_memory(&self) -> bool {
        self.editing_message
            .and_then(|index| self.session.as_ref()?.messages.get(index))
            .is_some_and(|message| message.role == MessageRole::System)
    }

    pub(crate) fn save_edit_message(&mut self) {
        let Some(source_index) = self.editing_message else {
            return;
        };
        if self.running {
            self.edit_error = Some("生成中，无法保存修改".to_string());
            return;
        }
        let Some(role) = self
            .session
            .as_ref()
            .and_then(|session| session.messages.get(source_index))
            .map(|message| message.role)
        else {
            self.cancel_edit();
            return;
        };
        let text = self.edit_buffer.trim_end().to_string();
        if text.trim().is_empty() {
            self.edit_error = Some("内容不能为空".to_string());
            return;
        }
        if role == MessageRole::User {
            if !self.create_edited_branch(source_index) {
                return;
            }
            self.cancel_edit();
            self.input = text;
            self.send_message();
            return;
        }
        let Some(mut session) = self.session.clone() else {
            self.cancel_edit();
            return;
        };
        if let Err(error) = session
            .edit_message_text(source_index, text)
            .and_then(|()| self.replace_messages(session.messages))
        {
            self.edit_error = Some(format!("保存失败: {error}"));
            return;
        }
        if !self.persist() {
            return;
        }
        self.reload_sessions();
        self.refresh_display();
        self.status = if role == MessageRole::System {
            "已更新压缩记忆".to_string()
        } else {
            "已更新这条回答".to_string()
        };
        self.cancel_edit();
    }

    /// Copy the canonical tree, not its display/linear projection. The parent
    /// session and every original tree entry remain untouched.
    fn create_edited_branch(&mut self, source_index: usize) -> bool {
        let (Some(root), Some(parent), Some(mut tree), Some(mut session)) = (
            self.project_root.clone(),
            self.current_id.clone(),
            self.session_tree.clone(),
            self.session.clone(),
        ) else {
            self.edit_error = Some("没有打开的会话树".into());
            return false;
        };
        // Preserve completed tool exchanges even when the prefix ends in a
        // tool result. Shared context validation rejects incomplete pairs.
        session.messages.truncate(source_index);
        let keep = session.messages.len();
        let mut meta = Session::new().meta;
        meta.parent_id = Some(parent);
        meta.fork_index = Some(keep);
        if let Err(error) = tree
            .replace_active_messages(session.messages)
            .and_then(|_| tree.update_metadata(meta))
        {
            self.edit_error = Some(format!("创建编辑分支失败: {error}"));
            return false;
        }
        let id = runtime::new_session_id();
        if let Err(error) = self.session_cache.save(&root, &id, &tree) {
            self.reload_sessions();
            self.edit_error = Some(format!("保存编辑分支失败（内存已保留，ID {id}）: {error}"));
            return false;
        }
        self.reload_sessions();
        self.select_session(&id);
        self.current_id.as_deref() == Some(id.as_str())
    }

    pub(crate) fn cancel_edit(&mut self) {
        self.editing_message = None;
        self.edit_buffer.clear();
        self.edit_error = None;
    }

    /// 用系统默认程序打开注入词文件。
    pub(crate) fn open_inject_file(&mut self) {
        let inject_file = crate::settings::default_inject_file();
        let Some(path) = crate::worker::injection_path(self.project_root.as_deref(), &inject_file)
        else {
            self.set_error("无法定位用户主目录，无法打开注入文件");
            return;
        };
        if !path.exists() {
            if let Some(parent) = path.parent() {
                if let Err(error) = std::fs::create_dir_all(parent) {
                    self.set_error(format!("创建注入目录失败: {error}"));
                    return;
                }
            }
            if let Err(error) = std::fs::write(&path, runtime::DEFAULT_USER_INSTRUCTIONS_TEMPLATE) {
                self.set_error(format!("创建注入模板失败: {error}"));
                return;
            }
        }
        self.open_external_file(&path);
    }

    /// 用系统默认程序打开助手设定文件；文件不存在时先创建空文件。
    pub(crate) fn open_instruction_file(&mut self, path: &std::path::Path) {
        self.open_external_file(path);
    }

    fn open_external_file(&mut self, path: &std::path::Path) {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() && !parent.exists() {
                    if let Err(error) = std::fs::create_dir_all(parent) {
                        self.set_error(format!("创建目录失败: {error}"));
                        return;
                    }
                }
            }
            if let Err(error) = std::fs::write(path, "") {
                self.set_error(format!("创建文件失败: {error}"));
                return;
            }
        }
        match open_with_system(path) {
            Ok(()) => self.status = format!("已用系统默认程序打开 {}", path.display()),
            Err(error) => self.set_error(format!("打开文件失败: {error}")),
        }
    }

    pub(crate) fn elapsed_secs(&self) -> u64 {
        self.current_turn()
            .map_or(0, |turn| turn.started.elapsed().as_secs())
    }

    /// 上一轮请求的上下文规模，含缓存命中的部分。
    pub(crate) fn context_tokens(&self) -> u32 {
        self.last_usage.input_tokens
            + self.last_usage.cache_creation_input_tokens
            + self.last_usage.cache_read_input_tokens
    }

    /// 上一轮请求的上下文规模，含缓存命中的部分；若接口未返回输入 token 且会话已有消息，则退回本地估算。
    pub(crate) fn effective_context_tokens(&self) -> (u32, bool) {
        let reported = self.context_tokens();
        if reported > 0 {
            return (reported, false);
        }
        let Some(session) = self.session.as_ref() else {
            return (0, false);
        };
        if session.messages.is_empty() {
            return (0, false);
        }
        let estimated =
            u32::try_from(runtime::estimate_session_tokens(session)).unwrap_or(u32::MAX);
        (estimated, estimated > 0)
    }

    pub(crate) fn context_capacity(&self) -> crate::context_capacity::Capacity {
        self.context_discovery.capacity(&self.selected_settings())
    }

    /// Legacy saved token values never override the selected model's limits.
    fn turn_settings(&self) -> Settings {
        self.budget_settings(self.selected_settings())
    }
    fn budget_settings(&self, mut settings: Settings) -> Settings {
        settings.context_window = self.context_discovery.capacity(&settings).budget();
        settings.max_tokens = self.context_discovery.output_tokens(&settings);
        settings.auto_compact_tokens = self.context_discovery.compact_tokens(&settings);
        settings
    }

    pub(crate) fn context_usage_summary(&self) -> (crate::context_capacity::Capacity, Option<f32>) {
        let capacity = self.context_capacity();
        let (used, _) = self.effective_context_tokens();
        #[allow(clippy::cast_precision_loss)]
        let percent = capacity
            .tokens
            .map(|window| (used as f32 / window as f32 * 100.0).clamp(0.0, 100.0));
        (capacity, percent)
    }

    #[cfg(test)]
    pub(crate) fn context_percent(&self) -> Option<f32> {
        self.context_usage_summary().1
    }

    pub(crate) fn begin_rename_session(&mut self, id: &str) {
        let title = self
            .sessions
            .iter()
            .find(|summary| summary.id == id)
            .map_or_else(String::new, |summary| summary.title.clone());
        self.rename_buffer = title;
        self.rename_error = None;
        self.pending_rename_session = Some(id.to_string());
    }

    pub(crate) fn toggle_pin_session(&mut self, root: &std::path::Path, id: &str, pinned: bool) {
        if let Err(error) = runtime::set_session_pinned(root, id, pinned) {
            self.set_error(format!("更新置顶状态失败: {error}"));
            return;
        }
        if self.project_root.as_deref() == Some(root) && self.current_id.as_deref() == Some(id) {
            if let Some(session) = &mut self.session {
                session.meta.pinned = pinned;
            }
        }
        self.refresh_workspace(root);
        if self.project_root.as_deref() == Some(root) {
            self.reload_sessions();
        }
        self.status = if pinned {
            "已置顶会话".to_string()
        } else {
            "已取消置顶".to_string()
        };
    }

    pub(crate) fn save_rename_session(&mut self) {
        let Some(id) = self.pending_rename_session.clone() else {
            return;
        };

        let title = self.rename_buffer.trim().to_string();
        if title.is_empty() {
            self.rename_error = Some("标题不能为空".to_string());
            return;
        }
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if let Err(e) = runtime::save_session_title(&root, &id, &title) {
            self.rename_error = Some(e.to_string());
            return;
        }
        if let Some(turn) = self.turns.get_mut(&(root.clone(), id.clone())) {
            turn.session_title = title;
            self.reload_sessions();
            self.cancel_rename_session();
            return;
        }
        let result = self
            .session_cache
            .load(&root, &id)
            .and_then(|(mut session, mut tree)| {
                session.meta.title = Some(title);
                tree.update_metadata(session.meta)?;
                self.session_cache.save(&root, &id, &tree)
            });
        match result {
            Ok((session, tree)) => {
                if self.current_id.as_deref() == Some(id.as_str()) {
                    self.session = Some(session);
                    self.session_tree = Some(tree);
                }
            }
            Err(error) => {
                if self.current_id.as_deref() == Some(id.as_str()) {
                    if let Ok((session, tree)) = self.session_cache.load(&root, &id) {
                        self.session = Some(session);
                        self.session_tree = Some(tree);
                    }
                }
                self.reload_sessions();
                self.rename_error = Some(format!("保存失败（内存已保留）: {error}"));
                return;
            }
        }
        self.reload_sessions();
        self.pending_rename_session = None;
        self.rename_buffer.clear();
        self.rename_error = None;
        self.status = "已重命名会话".to_string();
    }

    pub(crate) fn cancel_rename_session(&mut self) {
        self.pending_rename_session = None;
        self.rename_buffer.clear();
        self.rename_error = None;
    }

    fn start_file_scan(&mut self, root: PathBuf) {
        self.project_files.clear();
        self.project_files_scanned = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let scan_root = root.clone();
        std::thread::spawn(move || {
            let files = collect_project_files(&scan_root);
            let _ = tx.send(files);
        });
        self.file_scan_rx = Some((root, rx));
    }

    fn poll_file_scan(&mut self) {
        let Some((root, rx)) = &self.file_scan_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(files) => {
                if self.project_root.as_ref() == Some(root) {
                    self.project_files = files;
                    self.project_files_scanned = true;
                }
                self.file_scan_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.file_scan_rx = None;
            }
        }
    }

    pub(crate) fn open_file_picker(&mut self) {
        self.poll_file_scan();
        let Some(root) = self.project_root.clone() else {
            self.set_error("请先打开项目");
            return;
        };
        if self.project_files.is_empty() && !self.project_files_scanned {
            // 若后台扫描尚未完成，则立即就地扫描保证 Ctrl+P 可用。
            self.project_files = collect_project_files(&root);
            self.project_files_scanned = true;
            self.file_scan_rx = None;
        }
        if self.project_files.is_empty() {
            self.set_error("项目中没找到可引用的文件");
            return;
        }
        self.file_query.clear();
        self.file_index = 0;
        self.file_focus = true;
        self.file_picker_open = true;
    }

    pub(crate) fn refresh_checkpoint_count(&mut self) {
        self.checkpoint_count = match (&self.project_root, &self.current_id) {
            (Some(root), Some(id)) => {
                runtime::list_checkpoints(root, id).map_or(0, |items| items.len())
            }
            _ => 0,
        };
    }

    /// 撤销当前会话最近一次代码修改检查点，恢复被编辑的文件并清理该轮新建的文件。
    pub(crate) fn undo_last_file_checkpoint(&mut self) {
        if self.running {
            self.status = "生成进行中，无法撤销代码改动".to_string();
            return;
        }
        let (Some(root), Some(id)) = (self.project_root.clone(), self.current_id.clone()) else {
            self.status = "请先打开项目和会话".to_string();
            return;
        };
        match runtime::undo_latest_checkpoint(&root, &id) {
            Ok(Some((_, report))) => {
                self.refresh_checkpoint_count();
                self.status = format!(
                    "已撤销上次代码改动（恢复 {} 个文件，移除 {} 个新建文件）",
                    report.restored_files, report.removed_files
                );
            }
            Ok(None) => {
                self.checkpoint_count = 0;
                self.status = "当前会话没有可撤销的代码改动".to_string();
            }
            Err(error) => {
                self.set_error(format!("撤销代码改动失败：{error}"));
            }
        }
    }

    /// 按文件名优先、路径其次的规则过滤项目文件，供 Ctrl+P 与输入框 `@` 补全共用。
    pub(crate) fn match_files_for_query(&self, raw_query: &str, limit: usize) -> Vec<usize> {
        let query = raw_query.trim().to_lowercase();
        let mut cache = self.file_match_cache.borrow_mut();
        let first = self.project_files.first().map_or("", String::as_str);
        let last = self.project_files.last().map_or("", String::as_str);
        if cache.files_len != self.project_files.len()
            || cache.first_file != first
            || cache.last_file != last
        {
            cache.files_len = self.project_files.len();
            first.clone_into(&mut cache.first_file);
            last.clone_into(&mut cache.last_file);
            cache.lower_paths = self
                .project_files
                .iter()
                .map(|path| path.to_lowercase())
                .collect();
            cache.last_query = None;
        }
        if let Some((cached_query, cached_limit, cached_result)) = &cache.last_query {
            if *cached_query == query && *cached_limit == limit {
                return cached_result.clone();
            }
        }
        let mut ranked = if query.is_empty() {
            (0..cache.lower_paths.len().min(limit))
                .map(|index| (1_u8, index))
                .collect::<Vec<_>>()
        } else {
            cache
                .lower_paths
                .iter()
                .enumerate()
                .filter_map(|(index, lower)| {
                    let name = lower.rsplit('/').next().unwrap_or(lower.as_str());
                    if name.starts_with(&query) {
                        Some((0_u8, index))
                    } else if lower.contains(&query) {
                        Some((1_u8, index))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        ranked.sort_by_key(|(rank, _)| *rank);
        let result = ranked
            .into_iter()
            .take(limit)
            .map(|(_, index)| index)
            .collect::<Vec<_>>();
        cache.last_query = Some((query, limit, result.clone()));
        result
    }

    /// 按文件名优先、路径其次的规则过滤项目文件，最多返回 200 条。
    pub(crate) fn file_matches(&self) -> Vec<usize> {
        self.match_files_for_query(&self.file_query, 200)
    }

    /// 把文件路径插入输入框，便于在提问里引用具体文件。
    pub(crate) fn insert_file_reference(&mut self, path: &str) {
        if !self.input.is_empty() && !self.input.ends_with([' ', '\n']) {
            self.input.push(' ');
        }
        self.input.push_str(path);
        self.input.push(' ');
        self.file_picker_open = false;
        self.file_query.clear();
        self.file_index = 0;
        self.status = format!("已引用 {path}");
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::Key;
        let (palette, file_picker, new_chat, settings, search, escape) = ctx.input(|input| {
            (
                input.modifiers.command && input.key_pressed(Key::K),
                input.modifiers.command && input.key_pressed(Key::P),
                input.modifiers.command && input.key_pressed(Key::N),
                input.modifiers.command && input.key_pressed(Key::Comma),
                input.modifiers.command && input.key_pressed(Key::F),
                input.key_pressed(Key::Escape),
            )
        });

        if palette && !self.settings_open && self.editing_message.is_none() {
            self.palette_open = !self.palette_open;
            self.palette_query.clear();
            self.palette_index = 0;
            self.palette_focus = self.palette_open;
            if self.palette_open {
                self.file_picker_open = false;
            }
        }
        if file_picker && !self.settings_open && self.editing_message.is_none() && !self.running {
            self.palette_open = false;
            self.open_file_picker();
        }
        if escape {
            if self.palette_open {
                self.palette_open = false;
            } else if self.file_picker_open {
                self.file_picker_open = false;
            } else if self.editing_message.is_some() {
                self.cancel_edit();
            } else if self.settings_open {
                self.leave_settings(ctx);
            }
        }

        if self.palette_open || self.file_picker_open || self.settings_open {
            return;
        }
        if new_chat {
            self.new_session();
        }
        if search {
            self.sidebar_open = Some(true);
            self.focus_session_search = true;
        }
        if settings {
            self.open_settings(0);
        }
    }

    pub(crate) fn delete_session(&mut self, id: &str) {
        if self.is_session_running(id) {
            self.set_error("生成中，无法删除该会话");
            return;
        }
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if let Err(error) = runtime::delete_session(&root, id) {
            self.set_error(format!("删除会话失败: {error}"));
            return;
        }
        self.session_cache.forget(&root, id);
        self.input_drafts.remove(&(root.clone(), id.to_string()));
        let key = (root.clone(), id.to_string());
        self.scheduled_plan_turns.remove(&key);
        self.plans.remove(&key);
        if let Ok(serialized_key) = serde_json::to_string(&key) {
            if self
                .settings
                .session_selections
                .remove(&serialized_key)
                .is_some()
            {
                let _ = self.settings.save();
            }
        }
        remove_plan(&root, id);
        self.reload_sessions();
        if self.current_id.as_deref() == Some(id) {
            self.current_id = None;
            self.input.clear();
            self.session = None;
            self.session_tree = None;
            self.display_messages.clear();
            if let Some(first) = self.sessions.first().map(|summary| summary.id.clone()) {
                self.select_session(&first);
            } else {
                self.new_session();
            }
        }
        self.status = "已删除会话".to_string();
    }
}

impl eframe::App for ToyApp {
    // Keep controller/tray/save progress alive even when eframe hides the UI.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_running();
        self.context_discovery.tick(&self.selected_settings(), ctx);
        if let Some(tray) = &mut self.tray {
            tray.poll(ctx);
            if tray.take_quit() {
                self.quit_from_tray = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        if close_requested {
            let hide_to_tray = self.tray.is_some()
                && !self.quit_from_tray
                // 截图验证时会主动发 Close，不能在这里被托盘拦截。
                && self.shot_path.is_none();
            if hide_to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                // 直接用 Win32 隐藏窗口：这样托盘线程还能把它显示回来。
                crate::tray::hide_main_window();
            } else {
                self.request_exit();
                if !self.turns.is_empty() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
            }
        }
        self.poll_file_scan();
        self.poll_project_picker(ctx);
        self.poll_worker(ctx);
        let now = std::time::Instant::now();
        let mut ready = Vec::new();
        self.scheduled_plan_turns.retain(|key, deadline| {
            if *deadline > now {
                ctx.request_repaint_after(*deadline - now);
                true
            } else {
                ready.push(key.clone());
                false
            }
        });
        for key in ready {
            match self.session_cache.load(&key.0, &key.1) {
                Ok((_, tree)) => self.maybe_continue_plan(&key, tree),
                Err(error) => self.set_error(format!("无法继续推进计划：{error}")),
            }
        }
        if self.exit_pending {
            match self.try_finish_exit() {
                Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Ok(false) => {
                    if self
                        .exit_started
                        .is_some_and(|start| start.elapsed().as_secs() >= 10)
                    {
                        self.status =
                            "任务仍未停止，再次退出将结束 Toy，本轮未保存的输出可能丢失".into();
                    }
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                Err(error) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.exit_pending = false;
                    self.set_error(format!(
                        "会话尚未保存，退出已取消；修复路径后再次退出可重试：{error}"
                    ));
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        if self.exit_pending {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(&self.status);
                ui.spinner();
            });
            return;
        }
        self.capture_if_requested(ctx);
        self.handle_shortcuts(ctx);
        if self.settings_open {
            crate::ui::settings::show(self, ui);
            crate::ui::dialogs::show(self, ctx);
            return;
        }
        crate::ui::sidebar::show(self, ui);
        crate::ui::topbar::show(self, ui);
        crate::ui::composer::show(self, ui);
        crate::ui::chat::show(self, ui);
        crate::ui::dialogs::show(self, ctx);
    }
}

/// 上下文耗尽后的中文提示：说明已做的本地恢复动作和后续操作。
fn context_overflow_message(error: &str, removed: Option<usize>) -> String {
    let action = removed.map_or_else(
        || "本地历史无需压缩".to_string(),
        |count| format!("已压缩 {count} 条本地历史"),
    );
    format!(
        "上游会话上下文已用尽（远端线程达到模型窗口上限），本次未继续自动重试；{action}。请重新发送上一条消息；若仍失败请新建会话后继续。\n上游原始错误：{}",
        truncate_chars(error, 400)
    )
}

/// 远端线程失效（网关重启／线程过期）后的中文提示。
fn remote_thread_lost_message(error: &str) -> String {
    format!(
        "上游会话线程已失效（网关可能已重启或线程过期），已尝试重建线程但本次请求仍未成功；请重新发送上一条消息。\n上游原始错误：{}",
        truncate_chars(error, 400)
    )
}

/// 网关等待 Codex 本轮超时后的中文提示。
fn gateway_turn_timeout_message(error: &str) -> String {
    format!(
        "上游 Codex 本轮执行超时（网关等待超时），已尝试重建远端线程但本次仍未成功；本轮可能仍在远端执行，请稍后重新发送上一条消息；若任务本身较重可考虑新建会话。\n上游原始错误：{}",
        truncate_chars(error, 400)
    )
}

/// 根据当前接口配置找出匹配的预设下标（内置在前，自定义在后）。
fn detect_preset_index(settings: &Settings) -> usize {
    if settings.base_url.is_empty() {
        return usize::MAX;
    }
    if let Some(index) = crate::settings::PRESETS.iter().position(|preset| {
        !settings.preset_removed(preset.name) && preset.base_url == settings.base_url
    }) {
        return index;
    }
    settings
        .custom_presets
        .iter()
        .position(|preset| preset.base_url == settings.base_url && preset.model == settings.model)
        .map_or(usize::MAX, |index| crate::settings::PRESETS.len() + index)
}

/// 用系统默认程序打开文件。
fn open_with_system(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        // start 会把第一个带引号的参数当作窗口标题，先传空标题避免路径被吞掉。
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]).arg(path);
        runtime::hide_console_window(&mut command);
        command.spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(path).spawn()?;
    }
    Ok(())
}

fn build_display(messages: &[ConversationMessage]) -> Vec<DisplayMessage> {
    let mut results: HashMap<String, (String, bool)> = HashMap::new();
    for message in messages {
        for block in &message.blocks {
            if let ContentBlock::ToolResult {
                tool_use_id,
                output,
                is_error,
                ..
            } = block
            {
                results.insert(tool_use_id.clone(), (output.clone(), *is_error));
            }
        }
    }

    let mut display = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        match message.role {
            MessageRole::User => {
                let text = join_text(&message.blocks);
                if !text.trim().is_empty() {
                    display.push(DisplayMessage {
                        role: MessageRole::User,
                        reply_time: None,
                        thinking: None,
                        source_index: index,
                        text,
                        tools: Vec::new(),
                    });
                }
            }
            MessageRole::Assistant => {
                let text = join_text(&message.blocks);
                let tools = message
                    .blocks
                    .iter()
                    .filter_map(|block| {
                        if let ContentBlock::ToolUse { id, name, input } = block {
                            Some(DisplayTool {
                                name: name.clone(),
                                // bash 保留原始 JSON，折叠时才能从中取到完整 command；
                                // 其他工具保留格式化后的参数，展开后再看。
                                input: if name == "bash" {
                                    input.clone()
                                } else {
                                    truncate_chars(&pretty_json(input), 4_000)
                                },
                                output: results.get(id).map(|(output, is_error)| {
                                    (truncate_chars(output, 20_000), *is_error)
                                }),
                            })
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>();
                if !text.trim().is_empty() || !tools.is_empty() {
                    // 连续出现的纯工具调用合并成一张卡片，
                    // 避免一轮任务被拆成十几个 bash 卡片把页面撑得很长。
                    if text.trim().is_empty() && !tools.is_empty() {
                        if let Some(previous) = display.last_mut() {
                            let previous: &mut DisplayMessage = previous;
                            if previous.role == MessageRole::Assistant
                                && previous.text.trim().is_empty()
                            {
                                previous.tools.extend(tools);
                                previous.source_index = index;
                                continue;
                            }
                        }
                    }
                    display.push(DisplayMessage {
                        role: MessageRole::Assistant,
                        reply_time: None,
                        thinking: None,
                        source_index: index,
                        text,
                        tools,
                    });
                }
            }
            MessageRole::System => {
                let text = join_text(&message.blocks);
                if !text.trim().is_empty() {
                    display.push(DisplayMessage {
                        role: MessageRole::System,
                        reply_time: None,
                        thinking: None,
                        source_index: index,
                        text,
                        tools: Vec::new(),
                    });
                }
            }
            MessageRole::Tool => {}
        }
    }
    display
}

fn join_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

const FILE_CACHE_LIMIT: usize = 5_000;

/// 扫描项目内的文件路径，跳过隐藏/构建目录，最多收集 5000 条。
fn collect_project_files(root: &std::path::Path) -> Vec<String> {
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>, depth: usize) {
        if out.len() >= FILE_CACHE_LIMIT || depth > 12 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries = entries.flatten().collect::<Vec<_>>();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            if out.len() >= FILE_CACHE_LIMIT {
                return;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.')
                    || matches!(
                        name.as_ref(),
                        "node_modules" | "target" | "dist" | "build" | "__pycache__" | ".venv"
                    )
                {
                    continue;
                }
                walk(root, &path, out, depth + 1);
            } else if file_type.is_file() {
                if let Ok(relative) = path.strip_prefix(root) {
                    out.push(relative.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files, 0);
    files
}

fn pretty_json(input: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(input) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| input.to_string()),
        Err(_) => input.to_string(),
    }
}

#[allow(clippy::cast_possible_truncation)]
fn save_png(path: &std::path::Path, image: &egui::ColorImage) {
    let width = image.size[0] as u32;
    let height = image.size[1] as u32;
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for pixel in &image.pixels {
        bytes.extend_from_slice(&pixel.to_array());
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(file) = std::fs::File::create(path) else {
        return;
    };
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let Ok(mut writer) = encoder.write_header() else {
        return;
    };
    let _ = writer.write_image_data(&bytes);
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod session_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_unicode_display_is_not_a_history_source() {
        let mut display = String::new();
        append_bounded(&mut display, "早期文本", 4);
        append_bounded(&mut display, "正在生成的回答", 4);
        assert_eq!(display, "成的回答");
    }
}

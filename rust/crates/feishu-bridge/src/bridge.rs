//! 飞书事件处理与单飞任务队列。
//!
//! 消息接收在 tokio 任务里丢进队列，真正的 turn 交给唯一的 worker 线程
//! 按 FIFO 顺序执行，避免多个 turn 同时操作进程级 cwd。

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use open_lark::prelude::{CreateMessageRequest, CreateMessageRequestBody, LarkClient};
use runtime::{ContentBlock, MessageRole, Session};

use crate::agent::{Progress, TurnOutcome, TurnRequest};
use crate::config::{FeishuConfig, GuiSettings};
use crate::logging;
use crate::session_owner::SessionOwner;
use crate::text::{split_message, strip_mention_prefix};
use crate::ws::IncomingMessage;

/// 飞书单条文本消息的切分上限。
const MAX_FEISHU_CHARS: usize = 4_000;
/// 一轮对话运行时，往日志里刷进展的间隔。
const PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(10);

pub enum Job {
    Turn { chat_id: String, text: String },
    New { chat_id: String },
}

pub struct Bridge {
    client: Arc<LarkClient>,
    config: Arc<FeishuConfig>,
    settings: Arc<GuiSettings>,
    project_root: PathBuf,
    tx: mpsc::Sender<Job>,
    handle: tokio::runtime::Handle,
}

impl Bridge {
    pub fn new(
        client: Arc<LarkClient>,
        config: Arc<FeishuConfig>,
        settings: Arc<GuiSettings>,
        project_root: PathBuf,
        tx: mpsc::Sender<Job>,
        handle: tokio::runtime::Handle,
    ) -> Self {
        Self {
            client,
            config,
            settings,
            project_root,
            tx,
            handle,
        }
    }

    pub async fn handle_message(&self, message: IncomingMessage) {
        // 机器人自己发出的消息 sender_type 为 app，直接忽略。
        if message.sender_type != "user" {
            return;
        }
        let sender = message.open_id.clone();
        let chat_id = message.chat_id.clone();
        // 打出来方便把 open_id 填进 allow_open_ids 白名单。
        logging::info(&format!("收到消息 chat={chat_id} open_id={sender}"));
        if !self.config.allows_sender(&sender) {
            send_text(&self.client, &chat_id, "无权限").await;
            return;
        }
        if message.message_type != "text" {
            logging::info(&format!(
                "忽略非文本消息：{} from {chat_id}",
                message.message_type
            ));
            return;
        }
        let Ok(content) = serde_json::from_str::<serde_json::Value>(&message.content) else {
            logging::error("无法解析消息内容 JSON，已忽略");
            return;
        };
        let Some(raw_text) = content.get("text").and_then(|value| value.as_str()) else {
            logging::error("文本消息缺少 text 字段，已忽略");
            return;
        };
        let text = strip_mention_prefix(raw_text, &message.mention_keys);
        if text.is_empty() {
            return;
        }
        let job = if text == "/new" {
            Job::New { chat_id }
        } else {
            Job::Turn { chat_id, text }
        };
        if self.tx.send(job).is_err() {
            logging::error("任务队列已关闭，消息被丢弃");
        }
    }

    fn run_job(&self, job: Job, sessions: &mut SessionOwner) {
        match job {
            Job::New { chat_id } => match sessions.new_session(&chat_id) {
                Ok((id, _)) => {
                    logging::info(&format!("chat {chat_id} 新建会话 {id}"));
                    self.send_blocking(&chat_id, "已开启新会话");
                }
                Err(error) => self.finish_with_error(&chat_id, &error),
            },
            Job::Turn { chat_id, text } => self.run_turn(&chat_id, text, sessions),
        }
    }

    fn run_turn(&self, chat_id: &str, text: String, sessions: &mut SessionOwner) {
        let (session_id, tree) = match sessions.for_chat(chat_id) {
            Ok(value) => value,
            Err(error) => {
                self.finish_with_error(chat_id, &format!("读取会话失败：{error}"));
                return;
            }
        };
        let progress = Arc::new(Mutex::new(Progress::new()));
        let (turn_tx, turn_rx) = mpsc::channel::<TurnOutcome>();
        let turn_thread = crate::agent::spawn_turn(
            TurnRequest {
                project_root: self.project_root.clone(),
                session_id: session_id.clone(),
                tree,
                settings: (*self.settings).clone(),
                user_input: text,
            },
            turn_tx,
            progress.clone(),
        );

        let outcome = loop {
            match turn_rx.recv_timeout(PROGRESS_LOG_INTERVAL) {
                Ok(value) => break value,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let guard = progress
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let elapsed = guard.elapsed_secs();
                    match guard.tool_name() {
                        Some(tool) => logging::info(&format!("已运行 {elapsed} 秒 · 执行 {tool}")),
                        None => logging::info(&format!("已运行 {elapsed} 秒 · 思考中")),
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = turn_thread.join();
                    self.finish_with_error(
                        chat_id,
                        "任务线程异常退出；无法保证本轮未返回的状态已保存",
                    );
                    return;
                }
            }
        };

        // Cleanup is part of ownership: don't save/advance on channel delivery alone.
        let join_failed = turn_thread.join().is_err();
        let checkpoint = sessions.checkpoint(&session_id, outcome.tree);
        let session = match checkpoint {
            Ok(session) => session,
            Err(save_error) => {
                let error = outcome.error.map_or(save_error.clone(), |runtime_error| {
                    format!("{save_error}；运行错误：{runtime_error}")
                });
                self.finish_with_error(chat_id, &error);
                return;
            }
        };
        if let Some(error) = outcome.error {
            self.finish_with_error(chat_id, &error);
            return;
        }
        if join_failed {
            self.finish_with_error(chat_id, "任务线程收尾失败；已保存返回的 canonical 状态");
            return;
        }

        let answer = final_answer(&session);
        let answer = if answer.trim().is_empty() {
            "（模型没有返回文本内容）".to_string()
        } else {
            answer
        };
        let chunks = split_message(&answer, MAX_FEISHU_CHARS);
        for chunk in chunks {
            self.send_blocking(chat_id, &chunk);
        }
    }

    fn finish_with_error(&self, chat_id: &str, error: &str) {
        logging::error(&format!("chat {chat_id} 执行失败：{error}"));
        self.send_blocking(chat_id, &format!("❌ 执行失败：{error}"));
    }

    fn send_blocking(&self, chat_id: &str, text: &str) {
        let client = self.client.clone();
        let chat_id = chat_id.to_string();
        let text = text.to_string();
        self.handle
            .block_on(async move { send_text(&client, &chat_id, &text).await });
    }
}

/// 唯一的 worker：串行消费任务队列。
pub fn spawn_worker(rx: mpsc::Receiver<Job>, bridge: Arc<Bridge>, mut sessions: SessionOwner) {
    std::thread::spawn(move || {
        while let Ok(job) = rx.recv() {
            bridge.run_job(job, &mut sessions);
        }
        logging::error("任务队列已关闭，worker 退出");
    });
}

/// 发送文本消息，返回 `message_id；失败只打日志`。
async fn send_text(client: &LarkClient, chat_id: &str, text: &str) -> Option<String> {
    let content = serde_json::json!({ "text": text }).to_string();
    let body = CreateMessageRequestBody::builder()
        .receive_id(chat_id)
        .msg_type("text")
        .content(content)
        .build();
    let request = CreateMessageRequest::builder()
        .receive_id_type("chat_id")
        .request_body(body)
        .build();
    match client.im.v1.message.create(request, None).await {
        Ok(message) => Some(message.message_id),
        Err(error) => {
            logging::error(&format!("发送消息到 {chat_id} 失败：{error:?}"));
            None
        }
    }
}

/// 从会话中取最后一条包含文本的助手消息作为最终答案。
fn final_answer(session: &Session) -> String {
    for message in session.messages.iter().rev() {
        if message.role == MessageRole::User {
            break;
        }
        if message.role != MessageRole::Assistant {
            continue;
        }
        let text = message
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } if !text.trim().is_empty() => {
                    Some(text.trim().to_string())
                }
                ContentBlock::Text { .. }
                | ContentBlock::ToolUse { .. }
                | ContentBlock::ToolResult { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

#[cfg(test)]
mod loopback_tests;

#[cfg(test)]
mod tests {
    use super::final_answer;
    use runtime::{ContentBlock, ConversationMessage, Session};

    #[test]
    fn picks_last_assistant_text() {
        let mut session = Session::new();
        session
            .messages
            .push(ConversationMessage::user_text("你好"));
        session.messages.push(ConversationMessage::assistant(vec![
            ContentBlock::Text {
                text: "中间回复".to_string(),
            },
            ContentBlock::ToolUse {
                id: "t1".to_string(),
                name: "bash".to_string(),
                input: "{}".to_string(),
            },
        ]));
        session
            .messages
            .push(ConversationMessage::tool_result("t1", "bash", "ok", false));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "最终回复".to_string(),
            }]));
        assert_eq!(final_answer(&session), "最终回复");
    }

    #[test]
    fn current_turn_without_text_never_replays_an_old_answer() {
        let mut session = Session::new();
        session
            .messages
            .push(ConversationMessage::user_text("old question"));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "old answer must not be replayed".into(),
            }]));
        session
            .messages
            .push(ConversationMessage::user_text("new question"));
        session
            .messages
            .push(ConversationMessage::assistant(Vec::new()));
        assert_eq!(final_answer(&session), "");
    }

    #[test]
    fn empty_when_no_assistant_text() {
        let mut session = Session::new();
        session.messages.push(ConversationMessage::user_text("hi"));
        assert_eq!(final_answer(&session), "");
    }
}

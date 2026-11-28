//! Bounded, non-persistent receipt projection; never used to restore history.
use super::{truncate_chars, SessionKey, ToyApp, UiEvent};
use crate::worker::{InputId, InputKind};

const MAX_RECEIPTS: usize = 128;

pub(crate) struct InputReceipt {
    pub id: InputId,
    pub preview: String,
    pub kind: InputKind,
    pub state: ReceiptState,
}

pub(crate) enum ReceiptState {
    Pending,
    Executing,
    Recorded(InputId),
    Finished {
        owner: InputId,
        error: Option<String>,
    },
    Discarded(String),
    Unknown,
}

impl ReceiptState {
    fn terminal(&self) -> bool {
        matches!(
            self,
            Self::Finished { .. } | Self::Discarded(_) | Self::Unknown
        )
    }
    pub fn label(&self, id: InputId) -> String {
        match self {
            Self::Pending => "已接受，等待执行/记录确认".into(),
            Self::Executing => "正在独立执行".into(),
            Self::Recorded(owner) => format!("已记录到输入 #{owner} 的内存历史，尚未确认保存"),
            Self::Finished {
                owner,
                error: Some(error),
            } => format!("输入 #{owner} 收尾失败（不代表可安全重试）: {error}"),
            Self::Finished { owner, error: None } if *owner == id => "已独立执行并保存".into(),
            Self::Finished { owner, error: None } => {
                format!("已并入输入 #{owner} 并保存，无独立回答")
            }
            Self::Discarded(reason) => format!("未执行: {reason}"),
            Self::Unknown => "未取得最终收据，请核对 canonical 历史；不要盲目重试".into(),
        }
    }
}

impl ToyApp {
    pub(crate) fn queue_message(&mut self) {
        if self.exit_pending {
            return;
        }
        let text = self.input.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let kind = self.input_kind;
        let result = self
            .current_key()
            .and_then(|key| self.turns.get_mut(&key))
            .map(|turn| {
                let id = turn.control.enqueue(text.clone(), kind)?;
                if turn.receipts.len() >= MAX_RECEIPTS {
                    if let Some(index) = turn
                        .receipts
                        .iter()
                        .position(|receipt| receipt.state.terminal())
                    {
                        turn.receipts.remove(index);
                    }
                }
                turn.receipts.push(InputReceipt {
                    id,
                    preview: truncate_chars(&text, 512),
                    kind,
                    state: ReceiptState::Pending,
                });
                Ok::<_, String>(())
            });
        match result {
            Some(Ok(())) => {
                self.input.clear();
                self.error = None;
                self.status = "输入已接受；最终以 Runtime 记录及保存结果为准".into();
            }
            Some(Err(error)) => self.set_error(error),
            None => self.set_error("当前会话没有运行中的批次"),
        }
    }

    fn mark_discarded(&mut self, key: &SessionKey, ids: &[InputId], reason: &str) {
        if let Some(turn) = self.turns.get_mut(key) {
            for receipt in &mut turn.receipts {
                if ids.contains(&receipt.id) {
                    receipt.state = ReceiptState::Discarded(reason.into());
                }
            }
        }
    }

    pub(crate) fn interrupt_turn(&mut self, key: &SessionKey) {
        self.scheduled_plan_turns.remove(key);
        if let Some(turn) = self.turns.get(key) {
            match turn.control.interrupt() {
                Ok(ids) => self.mark_discarded(key, &ids, "批次已停止"),
                Err(error) => self.set_error(error),
            }
        }
    }

    pub(crate) fn cancel_active_turn(&mut self) {
        if let Some(key) = self.current_key() {
            self.scheduled_plan_turns.remove(&key);
        }
        if let Some(turn) = self.current_turn() {
            if let Err(error) = turn.control.cancel() {
                self.set_error(error);
            }
        }
        self.deny_active_permission();
        self.status = "正在停止当前会话生成，保留排队输入，等待保存…".into();
    }

    pub(crate) fn deny_active_permission(&mut self) {
        if let Some(key) = self.current_key() {
            self.deny_permissions_for(&key);
        }
    }

    pub(crate) fn advance_permission(&mut self) {
        while self.pending_permission.is_none() {
            let Some(pending) = self.permission_queue.pop_front() else {
                break;
            };
            if self.exit_pending
                || self
                    .turns
                    .get(&pending.key)
                    .is_none_or(|turn| turn.cancel.load(std::sync::atomic::Ordering::Acquire))
            {
                let _ = pending.reply.send(runtime::PermissionPromptDecision::Deny {
                    reason: "运行已结束或取消".into(),
                });
            } else {
                self.pending_permission = Some(pending);
            }
        }
    }

    pub(crate) fn deny_permissions_for(&mut self, key: &SessionKey) {
        self.permission_queue.retain(|pending| {
            if &pending.key != key {
                return true;
            }
            let _ = pending.reply.send(runtime::PermissionPromptDecision::Deny {
                reason: "运行已结束或取消".into(),
            });
            false
        });
        if self
            .pending_permission
            .as_ref()
            .is_some_and(|pending| &pending.key == key)
        {
            self.resolve_permission(runtime::PermissionPromptDecision::Deny {
                reason: "运行已结束或取消".into(),
            });
        }
    }

    pub(crate) fn deny_all_permissions(&mut self) {
        for pending in self.permission_queue.drain(..) {
            let _ = pending.reply.send(runtime::PermissionPromptDecision::Deny {
                reason: "程序正在退出".into(),
            });
        }
        self.resolve_permission(runtime::PermissionPromptDecision::Deny {
            reason: "程序正在退出".into(),
        });
    }

    pub(crate) fn handle_batch_event(&mut self, key: &SessionKey, event: UiEvent) {
        match event {
            UiEvent::OwnerStarted { id, prompt, cancel } => {
                if let Some(turn) = self.turns.get_mut(key) {
                    turn.pending_user = Some(prompt);
                    turn.cancel = cancel;
                    turn.stream_text.clear();
                    turn.live_phases.clear();
                    turn.stream_thinking.clear();
                    turn.live_tools.clear();
                    turn.started = std::time::Instant::now();
                    if let Some(receipt) = turn.receipts.iter_mut().find(|receipt| receipt.id == id)
                    {
                        receipt.state = ReceiptState::Executing;
                    }
                }
            }
            UiEvent::InputRecorded { id, owner } => {
                if let Some(receipt) = self
                    .turns
                    .get_mut(key)
                    .and_then(|turn| turn.receipts.iter_mut().find(|receipt| receipt.id == id))
                {
                    receipt.state = ReceiptState::Recorded(owner);
                }
            }
            UiEvent::InputsDiscarded { ids, reason } => self.mark_discarded(key, &ids, &reason),
            UiEvent::OwnerFinished {
                id,
                incorporated,
                tree,
                error,
                save_error,
            } => {
                self.learn_context_limit(key, error.as_deref());
                self.deny_permissions_for(key);
                if let Some(turn) = self.turns.get_mut(key) {
                    turn.pending_user = None;
                    turn.stream_text.clear();
                    turn.live_phases.clear();
                    turn.stream_thinking.clear();
                    turn.live_tools.clear();
                    for receipt in &mut turn.receipts {
                        if receipt.id == id || incorporated.contains(&receipt.id) {
                            receipt.state = ReceiptState::Finished {
                                owner: id,
                                error: error.clone(),
                            };
                        }
                    }
                }
                if let Some(tree) = tree {
                    if save_error.is_some() {
                        self.session_cache
                            .remember_failure(&key.0, &key.1, tree.clone());
                    } else {
                        self.session_cache.forget(&key.0, &key.1);
                    }
                    if self.current_key().as_ref() == Some(key) {
                        match tree.restore_session() {
                            Ok(session) => {
                                self.session = Some(session);
                                self.session_tree = Some(tree);
                                self.refresh_display();
                            }
                            Err(error) => {
                                self.set_error(format!("读取 Runtime 检查点失败: {error}"));
                            }
                        }
                    }
                }
            }
            _ => unreachable!("only batch projection events"),
        }
    }

    pub(crate) fn remember_receipts(&mut self, key: &SessionKey, mut receipts: Vec<InputReceipt>) {
        for receipt in &mut receipts {
            if !receipt.state.terminal() {
                receipt.state = ReceiptState::Unknown;
            }
        }
        self.last_receipts = Some((key.clone(), receipts));
    }

    pub(crate) fn current_receipts(&self) -> &[InputReceipt] {
        if let Some(turn) = self.current_turn() {
            return &turn.receipts;
        }
        self.last_receipts
            .as_ref()
            .filter(|(key, _)| self.current_key().as_ref() == Some(key))
            .map_or(&[], |(_, receipts)| receipts.as_slice())
    }
}

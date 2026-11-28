//! Per-canonical-session host scheduling metadata, never conversation history.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

pub const CAPACITY: usize = 64;
pub type InputId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputKind {
    #[default]
    Steering,
    FollowUp,
}

#[derive(Debug)]
pub(super) struct Input {
    pub id: InputId,
    pub prompt: String,
}

struct State {
    queue: runtime::TurnQueue<Input>,
    transferred: VecDeque<InputId>,
    token: Arc<AtomicBool>,
    next_id: InputId,
    closed: bool,
}

#[derive(Clone)]
pub struct TurnControl(Arc<Mutex<State>>);

impl TurnControl {
    pub fn new(token: Arc<AtomicBool>) -> Self {
        Self(Arc::new(Mutex::new(State {
            queue: runtime::TurnQueue::default(),
            transferred: VecDeque::new(),
            token,
            next_id: 1,
            closed: false,
        })))
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, String> {
        self.0.lock().map_err(|poison| {
            poison.get_ref().token.store(true, Ordering::Release);
            "GUI input lock poisoned".to_string()
        })
    }

    pub fn enqueue(&self, prompt: String, kind: InputKind) -> Result<InputId, String> {
        let mut state = self.lock()?;
        if state.closed || state.queue.is_interrupted() {
            return Err("本批次已停止或结束，请等待 canonical 收尾后再发送".into());
        }
        if state.queue.len() + state.transferred.len() >= CAPACITY {
            return Err(format!(
                "输入队列已满（最多 {CAPACITY} 个排队或已移交输入）"
            ));
        }
        let id = state.next_id;
        state.next_id = id.checked_add(1).ok_or("输入编号已耗尽")?;
        let input = Input { id, prompt };
        match kind {
            InputKind::Steering => state.queue.enqueue_steering(input),
            InputKind::FollowUp => state.queue.enqueue_follow_up(input),
        }
        Ok(id)
    }

    pub fn cancel(&self) -> Result<(), String> {
        self.lock()?.token.store(true, Ordering::Release);
        Ok(())
    }

    pub fn interrupt(&self) -> Result<Vec<InputId>, String> {
        let mut state = self.lock()?;
        state.token.store(true, Ordering::Release);
        let discarded = state
            .queue
            .discard_pending()
            .into_iter()
            .map(|input| input.into_input().id)
            .collect();
        state.queue.interrupt();
        Ok(discarded)
    }

    pub(super) fn token(&self) -> Result<Arc<AtomicBool>, String> {
        Ok(self.lock()?.token.clone())
    }

    pub(super) fn poll(&self) -> Result<Option<String>, String> {
        let mut state = self.lock()?;
        if state.closed || state.token.load(Ordering::Acquire) {
            return Ok(None);
        }
        Ok(state.queue.drain_steering().map(|input| {
            state.transferred.push_back(input.id);
            input.prompt
        }))
    }

    pub(super) fn recorded(&self) -> Result<Vec<InputId>, String> {
        Ok(self.lock()?.transferred.iter().copied().collect())
    }

    /// Freeze the whole group's outcome once, under the same short lock as controls.
    pub(super) fn freeze(
        &self,
        runtime_error: Option<String>,
        save_error: Option<&str>,
    ) -> Result<Option<String>, String> {
        let state = self.lock()?;
        Ok(save_error.map(str::to_owned).or_else(|| {
            if state.token.load(Ordering::Acquire) {
                Some("运行已取消".into())
            } else {
                runtime_error
            }
        }))
    }

    /// Called only after publishing the frozen group. Transfer does not release capacity.
    pub(super) fn advance(&self) -> Result<Option<Input>, String> {
        let mut state = self.lock()?;
        state.transferred.clear();
        let next = state
            .queue
            .drain_next()
            .map(runtime::QueuedTurn::into_input);
        if next.is_some() {
            state.token = Arc::new(AtomicBool::new(false));
        } else {
            state.closed = true;
        }
        Ok(next)
    }

    pub(super) fn close(&self) -> Result<Vec<InputId>, String> {
        let mut state = self.lock()?;
        state.closed = true;
        let pending = state
            .queue
            .discard_pending()
            .into_iter()
            .map(|input| input.into_input().id)
            .collect();
        state.transferred.clear();
        Ok(pending)
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
mod tests;

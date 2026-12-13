//! 进程内的会话映射与单写者互斥，不是历史存储。
//! 历史是否连续、是否需要重放由网关 v2 的上下文指纹与 rebase 负责。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use runtime::RunContext;
use tokio::sync::Mutex as AsyncMutex;

use super::{AnthropicClient, AuthSource};
use crate::error::ApiError;
use crate::types::{MessageRequest, MessageResponse};

const MAX_SESSIONS: usize = 128;

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    endpoint: String,
    auth: AuthSource,
    session: String,
}

struct Entry {
    /// 每个本地会话对应一个稳定的网关会话；进程重启后重新建立并整段重放。
    remote_session: String,
    /// 同一会话同时只允许一个在途请求，避免交错写入网关。
    writer: AsyncMutex<()>,
    /// 最近一次访问序号，用于满容时淘汰最久未用的空闲会话。
    last_used: AtomicU64,
}

type Registry = HashMap<Key, Arc<Entry>>;
static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
static NAMESPACE: OnceLock<String> = OnceLock::new();
static SEQUENCE: AtomicU64 = AtomicU64::new(1);
static ACCESS_TICK: AtomicU64 = AtomicU64::new(1);

fn fail(message: &str) -> ApiError {
    ApiError::Gateway(message.to_string())
}

fn key_for(client: &AnthropicClient, session: &str) -> Key {
    Key {
        endpoint: client.base_url.trim_end_matches('/').to_string(),
        auth: client.auth.clone(),
        session: session.to_string(),
    }
}

/// 网关远程线程一旦耗尽模型上下文窗口就无法继续，只能按上游提示重建新线程。
/// 失败后丢弃本地映射，下一次请求会带着本地（通常已压缩的）历史重新开线程。
fn reset_session(client: &AnthropicClient, session: &str) {
    if let Some(registry) = REGISTRY.get() {
        if let Ok(mut registry) = registry.lock() {
            registry.remove(&key_for(client, session));
        }
    }
}

fn is_context_window_exhausted(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "ran out of room in the model's context window",
        "remote compact task",
        "prompt is too long",
        "input is too long",
        "request_too_large",
        "context_length_exceeded",
        "exceeds the maximum number of tokens",
        "too many tokens",
    ];
    let lower = message.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 网关重启或线程过期后，旧线程已无法继续；重建线程并重放历史即可恢复。
fn is_remote_session_lost(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "unknown thread",
        "thread not found",
        "no such thread",
        "unknown session",
        "session not found",
        "thread has expired",
        "session has expired",
    ];
    let lower = message.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 这些失败意味着远端线程状态已不可信：下次请求必须换新线程，不能续用。
fn needs_fresh_thread(message: &str) -> bool {
    is_context_window_exhausted(message)
        || is_remote_session_lost(message)
        || message.contains("remote outcome is unknown")
        || is_turn_timeout(message)
}

/// 网关等待 Codex 本轮完成超时：本轮可能仍在远端执行，线程不能继续追加。
fn is_turn_timeout(message: &str) -> bool {
    message.contains("Timed out waiting for the Codex turn")
}

fn session_state(client: &AnthropicClient, session: &str) -> Result<Arc<Entry>, ApiError> {
    if session.trim().is_empty() {
        return Err(fail("nonempty session identity required"));
    }
    let key = key_for(client, session);
    let mut registry = REGISTRY
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| fail("continuity registry unavailable"))?;
    let now = ACCESS_TICK.fetch_add(1, Ordering::Relaxed);
    if let Some(state) = registry.get(&key) {
        state.last_used.store(now, Ordering::Relaxed);
        return Ok(Arc::clone(state));
    }
    if registry.len() >= MAX_SESSIONS {
        let evict_key = registry
            .iter()
            .filter(|(_, entry)| Arc::strong_count(entry) == 1 && entry.writer.try_lock().is_ok())
            .min_by_key(|(_, entry)| entry.last_used.load(Ordering::Relaxed))
            .map(|(k, _)| k.clone());
        if let Some(evict_key) = evict_key {
            registry.remove(&evict_key);
        } else {
            return Err(fail(
                "process continuity registry full; restart Toy and create a new session",
            ));
        }
    }
    let namespace = NAMESPACE.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("{:x}-{nanos:x}", std::process::id())
    });
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let state = Arc::new(Entry {
        remote_session: format!("toy-{namespace}-{sequence:x}"),
        writer: AsyncMutex::new(()),
        last_used: AtomicU64::new(now),
    });
    registry.insert(key, Arc::clone(&state));
    Ok(state)
}

impl AnthropicClient {
    pub(super) async fn guarded_gateway_turn(
        &self,
        request: &MessageRequest,
        context: &RunContext,
    ) -> Result<MessageResponse, ApiError> {
        // 先校验并计算指纹：这些错误不会发出任何请求。
        let prepared = crate::codex::prepare(context.session_id(), request)?;
        if context.is_cancelled() {
            return Err(fail("request cancelled or timed out before dispatch"));
        }
        let entry = session_state(self, context.session_id())?;
        // 并发写入是错误，而不是静默排队一个过期请求。
        let _writer = entry
            .writer
            .try_lock()
            .map_err(|_| fail("another request owns this session"))?;
        let result = self
            .gateway_turn_prepared(&entry.remote_session, &prepared, Some(context))
            .await;
        if let Err(error) = &result {
            if needs_fresh_thread(&error.to_string()) {
                reset_session(self, context.session_id());
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{is_context_window_exhausted, is_remote_session_lost, needs_fresh_thread};

    #[test]
    fn detects_exhausted_and_lost_remote_threads() {
        assert!(is_context_window_exhausted(
            "Error running remote compact task: Codex ran out of room in the model's context window"
        ));
        assert!(is_context_window_exhausted(
            "prompt is too long: 213245 tokens"
        ));
        assert!(is_remote_session_lost("unknown thread thread-1"));
        assert!(is_remote_session_lost(
            "anthropic api returned 404 Not Found: {\"error\":\"thread not found\"}"
        ));
        assert!(needs_fresh_thread(
            "codex gateway error: request cancelled or timed out; remote outcome is unknown"
        ));
        assert!(needs_fresh_thread(
            "anthropic api returned 502 Bad Gateway: {\"error\":\"Timed out waiting for the Codex turn\"}"
        ));
        assert!(!needs_fresh_thread(
            "anthropic api returned 400: invalid tool schema"
        ));
    }

    #[test]
    fn registry_evicts_idle_sessions_past_capacity() {
        let client = super::AnthropicClient::new("evict-test")
            .with_base_url("http://127.0.0.1:9/evict-test");
        for index in 0..(super::MAX_SESSIONS + 20) {
            let entry = super::session_state(&client, &format!("evict-session-{index}"))
                .expect("idle sessions should be evicted past MAX_SESSIONS");
            assert_ne!(entry.remote_session, "");
        }
    }
}

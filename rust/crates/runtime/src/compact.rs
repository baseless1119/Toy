use crate::session::{ContentBlock, ConversationMessage, MessageRole, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionConfig {
    pub preserve_recent_messages: usize,
    /// 最近消息保留的 token 预算，避免单条超长工具输出被整段留下。
    pub preserve_recent_tokens: usize,
    pub max_estimated_tokens: usize,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            preserve_recent_messages: 4,
            preserve_recent_tokens: 24_000,
            max_estimated_tokens: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionResult {
    pub summary: String,
    pub formatted_summary: String,
    pub compacted_session: Session,
    pub removed_message_count: usize,
}

/// Durable-shaped representation of a compaction event. It is kept separate
/// from `Session` for now so the existing session file format remains
/// backwards compatible; `SessionEntry` will persist it in the session tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionRecord {
    pub summary: String,
    pub formatted_summary: String,
    pub removed_message_count: usize,
}

impl CompactionResult {
    #[must_use]
    pub fn record(&self) -> CompactionRecord {
        CompactionRecord {
            summary: self.summary.clone(),
            formatted_summary: self.formatted_summary.clone(),
            removed_message_count: self.removed_message_count,
        }
    }
}

impl CompactionRecord {
    /// Converts the record into an archived session entry. Archived entries are
    /// intentionally excluded from the model request, but remain available to
    /// the GUI and future session-tree operations.
    #[must_use]
    pub fn to_archived_message(&self) -> ConversationMessage {
        ConversationMessage {
            role: MessageRole::System,
            blocks: vec![ContentBlock::Text {
                text: format!(
                    "<compaction-record removed_messages=\"{}\">\n{}\n</compaction-record>",
                    self.removed_message_count, self.formatted_summary
                ),
            }],
            usage: None,
        }
    }
}

/// A request-level context budget. The budget deliberately keeps the major
/// contributors separate so callers can explain why a request needs compacting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenBudget {
    pub context_window: usize,
    pub system_prompt_tokens: usize,
    pub conversation_tokens: usize,
    pub tool_definition_tokens: usize,
    pub user_input_tokens: usize,
    pub reserved_output_tokens: usize,
    pub safety_margin_tokens: usize,
}

impl TokenBudget {
    #[must_use]
    pub fn new(context_window: usize) -> Self {
        Self {
            context_window,
            system_prompt_tokens: 0,
            conversation_tokens: 0,
            tool_definition_tokens: 0,
            user_input_tokens: 0,
            reserved_output_tokens: 0,
            safety_margin_tokens: 0,
        }
    }

    #[must_use]
    pub fn from_parts(
        context_window: usize,
        system_prompt: &str,
        conversation: &Session,
        tool_definition_tokens: usize,
        user_input: &str,
        reserved_output_tokens: usize,
        safety_margin_tokens: usize,
    ) -> Self {
        Self {
            context_window,
            system_prompt_tokens: estimate_text_tokens(system_prompt),
            conversation_tokens: estimate_session_tokens(conversation),
            tool_definition_tokens,
            user_input_tokens: estimate_text_tokens(user_input),
            reserved_output_tokens,
            safety_margin_tokens,
        }
    }

    #[must_use]
    pub fn used_input_tokens(self) -> usize {
        self.system_prompt_tokens
            .saturating_add(self.conversation_tokens)
            .saturating_add(self.tool_definition_tokens)
            .saturating_add(self.user_input_tokens)
    }

    #[must_use]
    pub fn required_tokens(self) -> usize {
        self.used_input_tokens()
            .saturating_add(self.reserved_output_tokens)
            .saturating_add(self.safety_margin_tokens)
    }

    #[must_use]
    pub fn available_input_tokens(self) -> usize {
        self.context_window.saturating_sub(self.required_tokens())
    }

    #[must_use]
    pub fn needs_compaction(self) -> bool {
        self.context_window == 0 || self.required_tokens() > self.context_window
    }

    #[must_use]
    pub fn utilization_percent(self) -> usize {
        if self.context_window == 0 {
            return 100;
        }
        self.required_tokens()
            .saturating_mul(100)
            .saturating_div(self.context_window)
    }
}

/// Conservative, provider-independent token estimate used before an API call.
/// This is intentionally not presented as an exact tokenizer result; a provider
/// tokenizer can replace it later without changing the budget API.
#[must_use]
pub fn estimate_text_tokens(text: &str) -> usize {
    if text.is_ascii() {
        return text.len().div_ceil(4).max(1);
    }
    let mut ascii = 0usize;
    let mut unicode = 0usize;
    for &byte in text.as_bytes() {
        if byte.is_ascii() {
            ascii += 1;
        } else if byte >= 0xC0 {
            unicode += if byte < 0xE0 { 1 } else { 2 };
        }
    }
    ascii.div_ceil(4).saturating_add(unicode).max(1)
}

#[must_use]
pub fn estimate_session_tokens(session: &Session) -> usize {
    session.messages.iter().map(estimate_message_tokens).sum()
}

#[must_use]
pub fn should_compact(session: &Session, config: CompactionConfig) -> bool {
    session.messages.len() > config.preserve_recent_messages
        && estimate_session_tokens(session) >= config.max_estimated_tokens
}

#[must_use]
pub fn format_compact_summary(summary: &str) -> String {
    let without_analysis = strip_tag_block(summary, "analysis");
    let formatted = if let Some(content) = extract_tag_block(&without_analysis, "summary") {
        without_analysis.replace(
            &format!("<summary>{content}</summary>"),
            &format!("Summary:\n{}", content.trim()),
        )
    } else {
        without_analysis
    };

    collapse_blank_lines(&formatted).trim().to_string()
}

#[must_use]
pub fn get_compact_continuation_message(
    summary: &str,
    suppress_follow_up_questions: bool,
    recent_messages_preserved: bool,
) -> String {
    build_continuation_from_formatted(
        &format_compact_summary(summary),
        suppress_follow_up_questions,
        recent_messages_preserved,
    )
}

fn build_continuation_from_formatted(
    formatted_summary: &str,
    suppress_follow_up_questions: bool,
    recent_messages_preserved: bool,
) -> String {
    let mut base = format!(
        "This session is being continued from a previous conversation that ran out of context. The summary below covers the earlier portion of the conversation.\n\n{formatted_summary}"
    );

    if recent_messages_preserved {
        base.push_str("\n\nRecent messages are preserved verbatim.");
    }

    if suppress_follow_up_questions {
        base.push_str("\nContinue the conversation from where it left off without asking the user any further questions. Resume directly — do not acknowledge the summary, do not recap what was happening, and do not preface with continuation text.");
    }

    base
}

#[must_use]
pub fn compact_session(session: &Session, config: CompactionConfig) -> CompactionResult {
    compact_internal(session, config, None)
}

/// 使用外部摘要（通常由模型生成）执行压缩；摘要为空时回退到启发式摘要。
/// 这让宿主可以先请求一份高质量摘要，再把它注入会话，而不必依赖本地拼接。
#[must_use]
pub fn compact_session_with_summary(
    session: &Session,
    config: CompactionConfig,
    summary: &str,
) -> CompactionResult {
    compact_internal(session, config, Some(summary))
}

fn compact_internal(
    session: &Session,
    config: CompactionConfig,
    external_summary: Option<&str>,
) -> CompactionResult {
    if !should_compact(session, config) {
        return CompactionResult {
            summary: String::new(),
            formatted_summary: String::new(),
            compacted_session: session.clone(),
            removed_message_count: 0,
        };
    }

    let keep_from = recent_start_index(session, config);
    let removed = &session.messages[..keep_from];
    let preserved = session.messages[keep_from..].to_vec();
    let summary = match external_summary {
        Some(text) if !text.trim().is_empty() => text.trim().to_string(),
        _ => summarize_messages(removed),
    };
    let formatted_summary = format_compact_summary(&summary);
    let continuation =
        build_continuation_from_formatted(&formatted_summary, true, !preserved.is_empty());
    let record = CompactionRecord {
        summary: summary.clone(),
        formatted_summary: formatted_summary.clone(),
        removed_message_count: removed.len(),
    };

    let mut compacted_messages = vec![ConversationMessage {
        role: MessageRole::System,
        blocks: vec![ContentBlock::Text { text: continuation }],
        usage: None,
    }];
    compacted_messages.extend(preserved);

    CompactionResult {
        summary,
        formatted_summary,
        compacted_session: Session {
            version: session.version,
            meta: session.meta.clone(),
            messages: compacted_messages,
            // 压缩掉的消息不丢弃，归档在会话文件里供 GUI 回看和开分支。
            archived: session
                .archived
                .iter()
                .chain(removed.iter())
                .cloned()
                .chain(std::iter::once(record.to_archived_message()))
                .collect(),
        },
        removed_message_count: removed.len(),
    }
}

/// 启发式摘要的总体积上限（字符）。超出时保留靠前的重要章节，截断尾部时间线。
const MAX_SUMMARY_CHARS: usize = 24_000;
/// 时间线最多保留的条目数，避免摘要随历史线性膨胀。
const MAX_TIMELINE_ENTRIES: usize = 40;
/// 交给模型做摘要的转录总体积上限（字符），保证摘要请求自身不会撑爆上下文。
const MAX_TRANSCRIPT_CHARS: usize = 80_000;
/// 转录中单条消息的体积上限（字符），头尾各保留一部分。
const MAX_TRANSCRIPT_MESSAGE_CHARS: usize = 2_000;

/// 模型摘要请求的系统提示：要求结构化、增量合并、避免嵌套续接样板。
const SUMMARY_SYSTEM_PROMPT: &str = "You are compacting a coding-agent conversation so it can continue within a limited context window. \
Do not call any tools; respond with text only. \
Read the transcript (which may begin with a previous summary) and produce ONE consolidated summary that replaces the earlier history. \
If a previous summary is present, UPDATE it incrementally: merge new facts, drop stale ones, and never nest summaries or repeat continuation boilerplate. \
Be concise and factual; preserve exact file paths, identifiers, commands, errors and decisions. Do not invent data. \
Write an <analysis> block with your reasoning, then a <summary> block containing these sections: \
## Goal (the user's underlying objective and success criteria), \
## Constraints & Preferences (rules, conventions, user corrections), \
## Progress (what is done, with outcomes), \
## Key Decisions (choices made and why), \
## Next Steps (remaining work in execution order), \
## Critical Context (errors, values, references needed to continue). \
End the summary with <read-files> and <modified-files> lists of exact paths touched. \
Keep the whole summary tight enough to fit comfortably in context.";

/// 为一次压缩构造模型摘要请求：返回 (系统提示分节, 待摘要的对话转录)。
/// 会话尚不需要压缩时返回 `None`。转录有界，避免摘要请求自身超窗。
#[allow(dead_code)]
#[must_use]
pub fn build_summary_prompt(
    session: &Session,
    config: CompactionConfig,
) -> Option<(Vec<String>, String)> {
    build_summary_prompt_for_window(session, config, 0)
}

/// 按真实模型上下文窗口动态缩放摘要转录体积，避免 16k/32k 小窗模型在摘要阶段自身超窗。
#[must_use]
pub fn build_summary_prompt_for_window(
    session: &Session,
    config: CompactionConfig,
    context_window: usize,
) -> Option<(Vec<String>, String)> {
    if !should_compact(session, config) {
        return None;
    }
    let keep_from = recent_start_index(session, config);
    if keep_from == 0 {
        return None;
    }
    let removed = &session.messages[..keep_from];
    let max_transcript_chars = if context_window > 0 {
        context_window
            .saturating_sub(4_000)
            .saturating_mul(3)
            .clamp(8_000, MAX_TRANSCRIPT_CHARS)
    } else {
        MAX_TRANSCRIPT_CHARS
    };
    let transcript = render_transcript_bounded(removed, max_transcript_chars);
    Some((vec![SUMMARY_SYSTEM_PROMPT.to_string()], transcript))
}

/// 当单条超大工具输出导致无法靠丢弃旧消息腾出空间时，截断会话内过长的工具输出，
/// 确保超窗恢复总能向前推进而不会死锁。返回被截断的工具块数量。
pub fn truncate_oversized_tool_results(session: &mut Session, max_output_chars: usize) -> usize {
    let mut truncated = 0usize;
    let head = (max_output_chars / 3).max(200);
    for block in session
        .messages
        .iter_mut()
        .flat_map(|message| message.blocks.iter_mut())
    {
        let ContentBlock::ToolResult { output, .. } = block else {
            continue;
        };
        if output.chars().count() > max_output_chars {
            *output = truncate_tail(output, max_output_chars, head);
            truncated += 1;
        }
    }
    truncated
}

/// Truncates tool outputs exceeding either `max_output_chars` or `max_output_bytes`,
/// preserving both the head (command/error header) and tail (stack trace/summary)
/// safely along UTF-8 character boundaries.
pub fn truncate_oversized_tool_results_with_bytes(
    session: &mut Session,
    max_output_chars: usize,
    max_output_bytes: usize,
) -> usize {
    let mut truncated = 0usize;
    let head = (max_output_chars / 3).max(200);
    for block in session
        .messages
        .iter_mut()
        .flat_map(|message| message.blocks.iter_mut())
    {
        let ContentBlock::ToolResult { output, .. } = block else {
            continue;
        };
        let mut changed = false;
        if output.chars().count() > max_output_chars {
            *output = truncate_tail(output, max_output_chars, head);
            changed = true;
        }
        if output.len() > max_output_bytes {
            *output = truncate_head_tail_bytes(output, max_output_bytes);
            changed = true;
        }
        if changed {
            truncated += 1;
        }
    }
    truncated
}

/// 把待压缩消息渲染成有界转录：单条头尾截断，总量超限时保留首尾。
fn render_transcript_bounded(
    messages: &[ConversationMessage],
    max_transcript_chars: usize,
) -> String {
    let mut lines = Vec::new();
    for message in messages {
        let role = match message.role {
            MessageRole::System => "system",
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "tool",
        };
        let content = message
            .blocks
            .iter()
            .map(|block| match block {
                ContentBlock::Text { text } => text.clone(),
                ContentBlock::ToolUse { name, input, .. } => {
                    format!("tool_use {name}({})", truncate_tail(input, 600, 200))
                }
                ContentBlock::ToolResult {
                    tool_name,
                    output,
                    is_error,
                    ..
                } => format!(
                    "tool_result {tool_name}{}: {}",
                    if *is_error { " [error]" } else { "" },
                    truncate_tail(output, 1_200, 200)
                ),
            })
            .collect::<Vec<_>>()
            .join(" | ");
        lines.push(format!(
            "{role}: {}",
            truncate_tail(&content, MAX_TRANSCRIPT_MESSAGE_CHARS, 800)
        ));
    }
    let joined = lines.join("\n");
    truncate_tail(&joined, max_transcript_chars, max_transcript_chars / 3)
}

/// 从工具调用输入与前次压缩摘要中累计提取读取/修改过的文件路径，避免多次压缩后遗忘早期修改文件。
fn collect_file_activity(messages: &[ConversationMessage]) -> (Vec<String>, Vec<String>) {
    let mut read = Vec::new();
    let mut modified = Vec::new();
    for message in messages {
        if message.role == MessageRole::System {
            if let Some(text) = first_text_block(message) {
                if let Some(prev_read) = extract_tag_block(text, "read-files") {
                    for line in prev_read.lines() {
                        let path = line.trim().trim_start_matches(['-', '*', ' ']).trim();
                        if !path.is_empty() {
                            read.push(path.to_string());
                        }
                    }
                }
                if let Some(prev_modified) = extract_tag_block(text, "modified-files") {
                    for line in prev_modified.lines() {
                        let path = line.trim().trim_start_matches(['-', '*', ' ']).trim();
                        if !path.is_empty() {
                            modified.push(path.to_string());
                        }
                    }
                }
            }
        }
        for block in &message.blocks {
            let ContentBlock::ToolUse { name, input, .. } = block else {
                continue;
            };
            let Some(path) = serde_json::from_str::<serde_json::Value>(input)
                .ok()
                .and_then(|value| {
                    ["path", "file_path", "filePath", "target_file"]
                        .iter()
                        .find_map(|key| value.get(key).and_then(serde_json::Value::as_str))
                        .map(str::to_string)
                })
            else {
                continue;
            };
            match name.as_str() {
                "read_file" => read.push(path),
                "write_file" | "edit_file" | "NotebookEdit" => modified.push(path),
                _ => {}
            }
        }
    }
    read.sort();
    read.dedup();
    modified.sort();
    modified.dedup();
    (
        read.into_iter().take(30).collect(),
        modified.into_iter().take(30).collect(),
    )
}

/// 去掉续接样板，只保留上一份摘要正文，避免多次压缩后样板嵌套膨胀。
fn extract_previous_summary(text: &str) -> String {
    let mut body = text.to_string();
    if let Some(index) = body.find("\n\n") {
        body = body[index + 2..].to_string();
    }
    for marker in [
        "\n\nRecent messages are preserved verbatim.",
        "\nContinue the conversation from where it left off",
    ] {
        if let Some(index) = body.find(marker) {
            body = body[..index].to_string();
        }
    }
    if let Some(inner) = extract_tag_block(&body, "summary") {
        body = inner;
    }
    let body = body.trim();
    body.strip_prefix("Summary:")
        .unwrap_or(body)
        .trim()
        .to_string()
}

/// 保留头部 `head` 字符与尾部剩余预算，中间用省略标记连接。
/// 尾部优先保留错误信息、落盘路径等关键收尾内容。
pub(crate) fn truncate_tail(content: &str, max_chars: usize, head: usize) -> String {
    if content.len() <= max_chars {
        return content.to_string();
    }
    let total = content.chars().count();
    if total <= max_chars {
        return content.to_string();
    }
    let head = head.min(max_chars);
    let tail = max_chars - head;
    let prefix_end = content
        .char_indices()
        .nth(head)
        .map_or(content.len(), |(index, _)| index);
    let suffix_start = if tail == 0 {
        content.len()
    } else {
        content
            .char_indices()
            .rev()
            .nth(tail - 1)
            .map_or(0, |(index, _)| index)
    };
    let prefix = &content[..prefix_end];
    let suffix = &content[suffix_start..];
    let omitted = total.saturating_sub(head.saturating_add(tail));
    format!("{prefix}\n…[truncated {omitted} chars omitted of {total}]…\n{suffix}")
}

/// Preserves ~1/3 head and ~2/3 tail within `max_bytes`, never splitting a UTF-8 codepoint.
pub(crate) fn truncate_head_tail_bytes(content: &str, max_bytes: usize) -> String {
    if content.len() <= max_bytes {
        return content.to_string();
    }
    let head_budget = max_bytes / 3;
    let tail_budget = max_bytes.saturating_sub(head_budget);
    let mut prefix_end = head_budget.min(content.len());
    while prefix_end > 0 && !content.is_char_boundary(prefix_end) {
        prefix_end -= 1;
    }
    let mut suffix_start = content.len().saturating_sub(tail_budget);
    while suffix_start < content.len() && !content.is_char_boundary(suffix_start) {
        suffix_start += 1;
    }
    if suffix_start < prefix_end {
        suffix_start = prefix_end;
    }
    let omitted_bytes = suffix_start.saturating_sub(prefix_end);
    let omitted_chars = content[prefix_end..suffix_start].chars().count();
    let prefix = &content[..prefix_end];
    let suffix = &content[suffix_start..];
    format!(
        "{prefix}\n…[truncated {omitted_bytes} bytes / {omitted_chars} chars omitted]…\n{suffix}"
    )
}

/// 选出需要保留的最近消息起点：同时受消息条数和 token 预算限制，
/// 并向前回退到工具调用边界，避免保留的工具结果找不到对应的 `tool_use`。
fn recent_start_index(session: &Session, config: CompactionConfig) -> usize {
    let mut start = session.messages.len();
    let mut kept = 0;
    let mut used = 0;
    while start > 0 && kept < config.preserve_recent_messages {
        let tokens = estimate_message_tokens(&session.messages[start - 1]);
        if kept > 0 && used + tokens > config.preserve_recent_tokens {
            break;
        }
        used += tokens;
        start -= 1;
        kept += 1;
    }
    // 保留区间不能以工具结果开头，否则对应的 tool_use 已被压缩掉，接口会拒绝。
    while start > 0
        && start < session.messages.len()
        && session.messages[start].role == MessageRole::Tool
    {
        start -= 1;
    }
    start
}

#[allow(clippy::too_many_lines)]
fn summarize_messages(messages: &[ConversationMessage]) -> String {
    let user_messages = messages
        .iter()
        .filter(|message| message.role == MessageRole::User)
        .count();
    let assistant_messages = messages
        .iter()
        .filter(|message| message.role == MessageRole::Assistant)
        .count();
    let tool_messages = messages
        .iter()
        .filter(|message| message.role == MessageRole::Tool)
        .count();
    let recent_user_requests = collect_recent_role_summaries(messages, MessageRole::User, 3);
    let recent_assistant_work = collect_recent_role_summaries(messages, MessageRole::Assistant, 3);
    let pending_work = infer_pending_work(messages);
    let key_files = collect_key_files(messages);
    let verification = collect_verification_summaries(messages);

    let mut tool_names = messages
        .iter()
        .flat_map(|message| message.blocks.iter())
        .filter_map(|block| match block {
            ContentBlock::ToolUse { name, .. } => Some(name.as_str()),
            ContentBlock::ToolResult { tool_name, .. } => Some(tool_name.as_str()),
            ContentBlock::Text { .. } => None,
        })
        .collect::<Vec<_>>();
    tool_names.sort_unstable();
    tool_names.dedup();

    let goal = recent_user_requests
        .last()
        .cloned()
        .unwrap_or_else(|| "未识别到明确目标".to_string());
    let mut lines = vec![
        "<summary>".to_string(),
        "Conversation summary:".to_string(),
        format!(
            "- Scope: {} earlier messages compacted (user={}, assistant={}, tool={}).",
            messages.len(),
            user_messages,
            assistant_messages,
            tool_messages
        ),
        "## Goal".to_string(),
        format!("- {goal}"),
        "## Constraints".to_string(),
        "- 遵循已有项目规则，并保持当前任务范围。".to_string(),
    ];

    if let Some(previous) = messages
        .iter()
        .rev()
        .filter(|message| message.role == MessageRole::System)
        .find_map(first_text_block)
    {
        let content = extract_previous_summary(previous);
        if !content.trim().is_empty() {
            lines.push("- Previous memory summary:".to_string());
            lines.push(truncate_summary(&content, 6_000));
        }
    }

    lines.push("## Progress".to_string());
    if recent_assistant_work.is_empty() {
        lines.push("- 暂无可提取的助手进展。".to_string());
    } else {
        lines.extend(
            recent_assistant_work
                .into_iter()
                .map(|item| format!("- {item}")),
        );
    }
    if let Some(current_work) = infer_current_work(messages) {
        lines.push(format!("- Current work: {current_work}"));
    }

    lines.push("## In Progress".to_string());
    if pending_work.is_empty() {
        lines.push("- 未识别到明确的未完成事项。".to_string());
    } else {
        lines.extend(pending_work.iter().map(|item| format!("- {item}")));
    }

    lines.push("## Key Decisions".to_string());
    lines.push("- 已 compact 的历史内容继续通过本摘要和归档消息保留。".to_string());
    if !tool_names.is_empty() {
        lines.push(format!("- 使用过的工具：{}。", tool_names.join(", ")));
    }

    let (read_files, modified_files) = collect_file_activity(messages);
    lines.push("## Files".to_string());
    if !read_files.is_empty() {
        lines.push(format!("- Read: {}.", read_files.join(", ")));
    }
    if !modified_files.is_empty() {
        lines.push(format!("- Modified: {}.", modified_files.join(", ")));
    }
    if key_files.is_empty() && read_files.is_empty() && modified_files.is_empty() {
        lines.push("- 未识别到文件路径。".to_string());
    } else if !key_files.is_empty() {
        lines.push(format!("- Referenced: {}.", key_files.join(", ")));
    }

    lines.push("## Verification".to_string());
    if verification.is_empty() {
        lines.push("- 未发现明确的验证记录。".to_string());
    } else {
        lines.extend(verification.into_iter().map(|item| format!("- {item}")));
    }

    let unresolved_errors = collect_unresolved_errors(messages);
    if !unresolved_errors.is_empty() {
        lines.push("## Unresolved Errors".to_string());
        lines.extend(
            unresolved_errors
                .into_iter()
                .map(|item| format!("- {item}")),
        );
    }

    lines.push("## Next Steps".to_string());
    if pending_work.is_empty() {
        lines.push("- 继续处理用户目标，并在修改后执行适当验证。".to_string());
    } else {
        lines.extend(pending_work.into_iter().map(|item| format!("- {item}")));
    }

    // 保留一份有界时间线，方便模型在摘要之外恢复具体上下文。
    lines.push("- Recent user requests:".to_string());
    lines.extend(
        recent_user_requests
            .into_iter()
            .map(|item| format!("  - {item}")),
    );
    lines.push("- Key timeline:".to_string());
    let non_system: Vec<&ConversationMessage> = messages
        .iter()
        .filter(|message| message.role != MessageRole::System)
        .collect();
    let skip = non_system.len().saturating_sub(MAX_TIMELINE_ENTRIES);
    for message in &non_system[skip..] {
        let role = match message.role {
            MessageRole::System => "system",
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "tool",
        };
        let content = message
            .blocks
            .iter()
            .map(summarize_block)
            .collect::<Vec<_>>()
            .join(" | ");
        lines.push(format!("  - {role}: {content}"));
    }
    lines.push("</summary>".to_string());
    let joined = lines.join("\n");
    if joined.chars().count() > MAX_SUMMARY_CHARS {
        truncate_summary(&joined, MAX_SUMMARY_CHARS)
    } else {
        joined
    }
}

fn looks_like_verification_output(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    [
        "test", "check", "clippy", "build", "cargo", "pytest", "vitest", "jest", "npm", "go test",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn collect_verification_summaries(messages: &[ConversationMessage]) -> Vec<String> {
    let mut items: Vec<String> = messages
        .iter()
        .filter(|message| message.role == MessageRole::Tool)
        .flat_map(|message| message.blocks.iter())
        .rev()
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_name,
                output,
                is_error,
                ..
            } if tool_name == "bash" && (*is_error || looks_like_verification_output(output)) => {
                Some(format!(
                    "bash {}: {}",
                    if *is_error { "failed" } else { "completed" },
                    truncate_summary(output, 180)
                ))
            }
            _ => None,
        })
        .take(5)
        .collect();
    items.reverse();
    items
}

/// Collects failing tool calls that were not subsequently followed by a successful
/// result from the same tool, preserving head and tail context for debugging.
fn collect_unresolved_errors(messages: &[ConversationMessage]) -> Vec<String> {
    let mut last_success_idx: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::new();
    let mut errors: Vec<(usize, &str, &str)> = Vec::new();
    let mut seq = 0usize;
    for message in messages {
        if message.role != MessageRole::Tool {
            continue;
        }
        for block in &message.blocks {
            if let ContentBlock::ToolResult {
                tool_name,
                output,
                is_error,
                ..
            } = block
            {
                if *is_error {
                    errors.push((seq, tool_name.as_str(), output.as_str()));
                } else {
                    last_success_idx.insert(tool_name.as_str(), seq);
                }
                seq += 1;
            }
        }
    }
    let mut unresolved: Vec<String> = errors
        .into_iter()
        .rev()
        .filter(|(idx, name, _)| last_success_idx.get(name).is_none_or(|ok| ok < idx))
        .take(5)
        .map(|(_, name, output)| format!("{name} error: {}", truncate_tail(output, 220, 80)))
        .collect();
    unresolved.reverse();
    unresolved
}

fn summarize_block(block: &ContentBlock) -> String {
    let raw = match block {
        ContentBlock::Text { text } => text.clone(),
        ContentBlock::ToolUse { name, input, .. } => format!("tool_use {name}({input})"),
        ContentBlock::ToolResult {
            tool_name,
            output,
            is_error,
            ..
        } => format!(
            "tool_result {tool_name}: {}{output}",
            if *is_error { "error " } else { "" }
        ),
    };
    truncate_summary(&raw, 160)
}

fn collect_recent_role_summaries(
    messages: &[ConversationMessage],
    role: MessageRole,
    limit: usize,
) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message.role == role)
        .rev()
        .filter_map(|message| first_text_block(message))
        .take(limit)
        .map(|text| truncate_summary(text, 160))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn infer_pending_work(messages: &[ConversationMessage]) -> Vec<String> {
    messages
        .iter()
        // 跳过系统续接/摘要消息，避免把续接样板误当成待办，导致多次压缩后样板嵌套膨胀。
        .filter(|message| message.role != MessageRole::System)
        .rev()
        .filter_map(first_text_block)
        .filter(|text| {
            let lowered = text.to_ascii_lowercase();
            lowered.contains("todo")
                || lowered.contains("next")
                || lowered.contains("pending")
                || lowered.contains("follow up")
                || lowered.contains("remaining")
        })
        .take(3)
        .map(|text| truncate_summary(text, 160))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn collect_key_files(messages: &[ConversationMessage]) -> Vec<String> {
    let mut files = messages
        .iter()
        .flat_map(|message| message.blocks.iter())
        .map(|block| match block {
            ContentBlock::Text { text } => text.as_str(),
            ContentBlock::ToolUse { input, .. } => input.as_str(),
            ContentBlock::ToolResult { output, .. } => output.as_str(),
        })
        .flat_map(extract_file_candidates)
        .collect::<Vec<_>>();
    files.sort();
    files.dedup();
    files.into_iter().take(8).collect()
}

fn infer_current_work(messages: &[ConversationMessage]) -> Option<String> {
    messages
        .iter()
        .rev()
        .filter_map(first_text_block)
        .find(|text| !text.trim().is_empty())
        .map(|text| truncate_summary(text, 200))
}

fn first_text_block(message: &ConversationMessage) -> Option<&str> {
    message.blocks.iter().find_map(|block| match block {
        ContentBlock::Text { text } if !text.trim().is_empty() => Some(text.as_str()),
        ContentBlock::ToolUse { .. }
        | ContentBlock::ToolResult { .. }
        | ContentBlock::Text { .. } => None,
    })
}

fn has_interesting_extension(candidate: &str) -> bool {
    std::path::Path::new(candidate)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["rs", "ts", "tsx", "js", "json", "md"]
                .iter()
                .any(|expected| extension.eq_ignore_ascii_case(expected))
        })
}

fn extract_file_candidates(content: &str) -> Vec<String> {
    content
        .split_whitespace()
        .filter_map(|token| {
            let candidate = token.trim_matches(|char: char| {
                matches!(char, ',' | '.' | ':' | ';' | ')' | '(' | '"' | '\'' | '`')
            });
            if candidate.contains('/') && has_interesting_extension(candidate) {
                Some(candidate.to_string())
            } else {
                None
            }
        })
        .collect()
}

fn truncate_summary(content: &str, max_chars: usize) -> String {
    if content.chars().count() <= max_chars {
        return content.to_string();
    }
    let mut truncated = content.chars().take(max_chars).collect::<String>();
    truncated.push('…');
    truncated
}

fn estimate_message_tokens(message: &ConversationMessage) -> usize {
    message
        .blocks
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => estimate_text_tokens(text),
            ContentBlock::ToolUse { name, input, .. } => {
                estimate_text_tokens(name) + estimate_text_tokens(input)
            }
            ContentBlock::ToolResult {
                tool_name, output, ..
            } => estimate_text_tokens(tool_name) + estimate_text_tokens(output),
        })
        .sum()
}

fn extract_tag_block(content: &str, tag: &str) -> Option<String> {
    let start = format!("<{tag}>");
    let end = format!("</{tag}>");
    let start_index = content.find(&start)? + start.len();
    let end_index = content[start_index..].find(&end)? + start_index;
    Some(content[start_index..end_index].to_string())
}

fn strip_tag_block(content: &str, tag: &str) -> String {
    let start = format!("<{tag}>");
    let end = format!("</{tag}>");
    if let (Some(start_index), Some(end_index_rel)) = (content.find(&start), content.find(&end)) {
        let end_index = end_index_rel + end.len();
        let mut stripped = String::new();
        stripped.push_str(&content[..start_index]);
        stripped.push_str(&content[end_index..]);
        stripped
    } else {
        content.to_string()
    }
}

fn collapse_blank_lines(content: &str) -> String {
    let mut result = String::new();
    let mut last_blank = false;
    for line in content.lines() {
        let is_blank = line.trim().is_empty();
        if is_blank && last_blank {
            continue;
        }
        result.push_str(line);
        result.push('\n');
        last_blank = is_blank;
    }
    result
}

#[cfg(test)]
#[allow(clippy::assert_is_empty, clippy::default_trait_access)]
mod tests {
    use super::{
        build_summary_prompt, collect_key_files, compact_session, compact_session_with_summary,
        estimate_session_tokens, estimate_text_tokens, format_compact_summary, infer_pending_work,
        should_compact, truncate_tail, CompactionConfig, TokenBudget, MAX_SUMMARY_CHARS,
        MAX_TIMELINE_ENTRIES, MAX_TRANSCRIPT_CHARS,
    };
    use crate::session::{ContentBlock, ConversationMessage, MessageRole, Session, SessionMeta};

    #[test]
    fn compaction_result_exposes_a_durable_record() {
        let result = compact_session(&Session::new(), CompactionConfig::default());
        let record = result.record();
        assert_eq!(record.summary, result.summary);
        assert_eq!(record.formatted_summary, result.formatted_summary);
        assert_eq!(record.removed_message_count, result.removed_message_count);
    }

    #[test]
    fn token_budget_accounts_for_all_request_sections() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![ConversationMessage::user_text("历史消息")],
            archived: Vec::new(),
        };
        let budget = TokenBudget::from_parts(100, "system prompt", &session, 10, "当前任务", 20, 5);

        assert_eq!(
            budget.system_prompt_tokens,
            estimate_text_tokens("system prompt")
        );
        assert_eq!(budget.tool_definition_tokens, 10);
        assert_eq!(budget.reserved_output_tokens, 20);
        assert!(budget.used_input_tokens() > budget.conversation_tokens);
        assert_eq!(budget.required_tokens(), budget.used_input_tokens() + 25);
        assert_eq!(
            budget.available_input_tokens(),
            100 - budget.required_tokens()
        );
        assert!(!budget.needs_compaction());
    }

    #[test]
    fn token_budget_detects_context_overflow_and_zero_window() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![ConversationMessage::user_text("x".repeat(200))],
            archived: Vec::new(),
        };
        let budget = TokenBudget::from_parts(10, "system", &session, 0, "", 1, 1);
        assert!(budget.needs_compaction());
        assert_eq!(budget.available_input_tokens(), 0);
        assert_eq!(budget.utilization_percent(), 550);

        let empty = TokenBudget::new(0);
        assert!(empty.needs_compaction());
        assert_eq!(empty.utilization_percent(), 100);
    }

    #[test]
    fn text_estimate_reserves_tokens_for_cjk_and_emoji_instead_of_dividing_them_by_four() {
        assert_eq!(estimate_text_tokens("abcd"), 1);
        assert_eq!(estimate_text_tokens("中文"), 4);
        assert_eq!(estimate_text_tokens("😀😀😀😀"), 8);
        assert_eq!(estimate_text_tokens("abcd中文"), 5);
        assert_eq!(estimate_text_tokens(""), 1);
    }

    #[test]
    fn formats_compact_summary_like_upstream() {
        let summary = "<analysis>scratch</analysis>\n<summary>Kept work</summary>";
        assert_eq!(format_compact_summary(summary), "Summary:\nKept work");
    }

    #[test]
    fn leaves_small_sessions_unchanged() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![ConversationMessage::user_text("hello")],
            archived: Vec::new(),
        };

        let result = compact_session(&session, CompactionConfig::default());
        assert_eq!(result.removed_message_count, 0);
        assert_eq!(result.compacted_session, session);
        assert!(result.summary.is_empty());
        assert!(result.formatted_summary.is_empty());
    }

    #[test]
    fn compacts_older_messages_into_a_system_summary() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![
                ConversationMessage::user_text("one ".repeat(2000)),
                ConversationMessage::assistant(vec![
                    ContentBlock::Text {
                        text: "two ".repeat(200),
                    },
                    ContentBlock::ToolUse {
                        id: "1".to_string(),
                        name: "bash".to_string(),
                        input: "{}".to_string(),
                    },
                ]),
                ConversationMessage::tool_result("1", "bash", "ok ".repeat(200), false),
                ConversationMessage {
                    role: MessageRole::Assistant,
                    blocks: vec![ContentBlock::Text {
                        text: "recent".to_string(),
                    }],
                    usage: None,
                },
            ],
            archived: Vec::new(),
        };

        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 2,
                max_estimated_tokens: 1,
                ..CompactionConfig::default()
            },
        );

        assert_eq!(result.removed_message_count, 1);
        assert_eq!(
            result.compacted_session.messages[0].role,
            MessageRole::System
        );
        assert!(matches!(
            &result.compacted_session.messages[0].blocks[0],
            ContentBlock::Text { text } if text.contains("Summary:")
        ));
        assert!(result.formatted_summary.contains("Scope:"));
        assert!(result.formatted_summary.contains("## Goal"));
        assert!(result.formatted_summary.contains("## Progress"));
        assert!(result.formatted_summary.contains("## Verification"));
        assert!(result.formatted_summary.contains("## Next Steps"));
        assert!(result.formatted_summary.contains("Key timeline:"));
        assert!(should_compact(
            &session,
            CompactionConfig {
                preserve_recent_messages: 2,
                max_estimated_tokens: 1,
                ..CompactionConfig::default()
            }
        ));
        assert!(
            estimate_session_tokens(&result.compacted_session) < estimate_session_tokens(&session)
        );
        // 被压缩掉的消息要归档下来，供 GUI 回看和开分支。
        assert_eq!(
            result.compacted_session.archived.len(),
            result.removed_message_count + 1
        );
        assert_eq!(result.compacted_session.archived[0].role, MessageRole::User);
        assert!(matches!(
            &result.compacted_session.archived.last().unwrap().blocks[0],
            ContentBlock::Text { text } if text.starts_with("<compaction-record")
        ));
    }

    #[test]
    fn drops_oversized_tool_output_from_recent_messages() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![
                ConversationMessage::user_text("old request"),
                ConversationMessage::assistant(vec![ContentBlock::ToolUse {
                    id: "1".to_string(),
                    name: "bash".to_string(),
                    input: "{}".to_string(),
                }]),
                ConversationMessage::tool_result("1", "bash", "x".repeat(40_000), false),
                ConversationMessage::user_text("continue"),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "recent".to_string(),
                }]),
            ],
            archived: Vec::new(),
        };

        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 4,
                preserve_recent_tokens: 100,
                max_estimated_tokens: 0,
            },
        );

        assert_eq!(result.removed_message_count, 3);
        assert_eq!(result.compacted_session.messages.len(), 3);
        assert!(estimate_session_tokens(&result.compacted_session) < 500);
    }

    #[test]
    fn preserved_suffix_starts_at_tool_boundary() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![
                ConversationMessage::user_text("old request"),
                ConversationMessage::assistant(vec![ContentBlock::ToolUse {
                    id: "1".to_string(),
                    name: "bash".to_string(),
                    input: "{}".to_string(),
                }]),
                ConversationMessage::tool_result("1", "bash", "ok", false),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "recent".to_string(),
                }]),
            ],
            archived: Vec::new(),
        };

        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 2,
                preserve_recent_tokens: 24_000,
                max_estimated_tokens: 0,
            },
        );

        let preserved = &result.compacted_session.messages[1..];
        assert_eq!(preserved[0].role, MessageRole::Assistant);
        assert!(matches!(
            preserved[0].blocks[0],
            ContentBlock::ToolUse { .. }
        ));
        assert_eq!(preserved[1].role, MessageRole::Tool);
    }

    #[test]
    fn keeps_previous_summary_when_compacting_again() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![
                ConversationMessage {
                    role: MessageRole::System,
                    blocks: vec![ContentBlock::Text {
                        text: "This session is being continued. <summary>Keep this fact</summary>"
                            .to_string(),
                    }],
                    usage: None,
                },
                ConversationMessage::user_text("old request"),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "old answer".to_string(),
                }]),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "recent".to_string(),
                }]),
            ],
            archived: Vec::new(),
        };

        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 1,
                max_estimated_tokens: 0,
                ..CompactionConfig::default()
            },
        );

        assert!(result.summary.contains("Previous memory summary"));
        assert!(result.summary.contains("Keep this fact"));
    }

    #[test]
    fn truncates_long_blocks_in_summary() {
        let summary = super::summarize_block(&ContentBlock::Text {
            text: "x".repeat(400),
        });
        assert!(summary.ends_with('…'));
        assert!(summary.chars().count() <= 161);
    }

    #[test]
    fn extracts_key_files_from_message_content() {
        let files = collect_key_files(&[ConversationMessage::user_text(
            "Update rust/crates/runtime/src/compact.rs and rust/crates/toy-cli/src/main.rs next.",
        )]);
        assert!(files.contains(&"rust/crates/runtime/src/compact.rs".to_string()));
        assert!(files.contains(&"rust/crates/toy-cli/src/main.rs".to_string()));
    }

    #[test]
    fn infers_pending_work_from_recent_messages() {
        let pending = infer_pending_work(&[
            ConversationMessage::user_text("done"),
            ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "Next: update tests and follow up on remaining CLI polish.".to_string(),
            }]),
        ]);
        assert_eq!(pending.len(), 1);
        assert!(pending[0].contains("Next: update tests"));
    }

    #[test]
    fn heuristic_summary_stays_bounded_over_long_history() {
        let messages = (0..500)
            .map(|index| {
                ConversationMessage::user_text(format!("step {index}: {}", "x".repeat(400)))
            })
            .collect();
        let session = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages,
            archived: Vec::new(),
        };
        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 2,
                ..CompactionConfig::default()
            },
        );
        assert!(result.removed_message_count > 400);
        assert!(result.summary.chars().count() <= MAX_SUMMARY_CHARS + 100);
        let timeline_entries = result
            .summary
            .lines()
            .filter(|line| line.trim_start().starts_with("- user:"))
            .count();
        assert!(timeline_entries <= MAX_TIMELINE_ENTRIES);
    }

    #[test]
    fn compact_session_with_summary_injects_external_summary() {
        let session = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: vec![
                ConversationMessage::user_text("old one"),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "old two".to_string(),
                }]),
                ConversationMessage::user_text("recent"),
            ],
            archived: Vec::new(),
        };
        let config = CompactionConfig {
            preserve_recent_messages: 1,
            max_estimated_tokens: 0,
            ..CompactionConfig::default()
        };
        let result = compact_session_with_summary(&session, config, "EXTERNAL SUMMARY MARKER");
        assert!(result.summary.contains("EXTERNAL SUMMARY MARKER"));
        assert_eq!(result.removed_message_count, 2);
        assert_eq!(result.compacted_session.messages.len(), 2);

        let fallback = compact_session_with_summary(&session, config, "   ");
        assert!(fallback.summary.contains("Conversation summary"));
    }

    #[test]
    fn build_summary_prompt_gates_and_bounds_transcript() {
        let small = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: vec![ConversationMessage::user_text("hi")],
            archived: Vec::new(),
        };
        assert!(build_summary_prompt(&small, CompactionConfig::default()).is_none());

        let big = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: (0..3)
                .map(|_| ConversationMessage::user_text("x".repeat(50_000)))
                .collect(),
            archived: Vec::new(),
        };
        let (system, transcript) = build_summary_prompt(
            &big,
            CompactionConfig {
                preserve_recent_messages: 1,
                max_estimated_tokens: 0,
                ..CompactionConfig::default()
            },
        )
        .expect("prompt");
        assert!(!system.is_empty());
        assert!(transcript.chars().count() <= MAX_TRANSCRIPT_CHARS + 200);
    }

    #[test]
    fn summary_tracks_read_and_modified_files() {
        let session = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: vec![
                ConversationMessage::assistant(vec![ContentBlock::ToolUse {
                    id: "1".to_string(),
                    name: "read_file".to_string(),
                    input: r#"{"path":"src/a.rs"}"#.to_string(),
                }]),
                ConversationMessage::assistant(vec![ContentBlock::ToolUse {
                    id: "2".to_string(),
                    name: "edit_file".to_string(),
                    input: r#"{"path":"src/b.rs"}"#.to_string(),
                }]),
                ConversationMessage::user_text("recent"),
            ],
            archived: Vec::new(),
        };
        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 1,
                max_estimated_tokens: 0,
                ..CompactionConfig::default()
            },
        );
        assert!(result.summary.contains("Read:"));
        assert!(result.summary.contains("src/a.rs"));
        assert!(result.summary.contains("Modified:"));
        assert!(result.summary.contains("src/b.rs"));
    }

    #[test]
    fn repeated_compaction_does_not_nest_continuation_boilerplate() {
        let mut session = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: vec![
                ConversationMessage::user_text("task one"),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "done one".to_string(),
                }]),
                ConversationMessage::user_text("task two"),
                ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "done two".to_string(),
                }]),
            ],
            archived: Vec::new(),
        };
        let config = CompactionConfig {
            preserve_recent_messages: 1,
            max_estimated_tokens: 0,
            ..CompactionConfig::default()
        };
        session = compact_session(&session, config).compacted_session;
        session
            .messages
            .push(ConversationMessage::user_text("task three"));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "done three".to_string(),
            }]));
        let second = compact_session(&session, config);
        assert!(
            second
                .summary
                .matches("This session is being continued")
                .count()
                <= 1
        );
    }

    #[test]
    fn truncate_tail_keeps_head_and_tail() {
        let text = format!("HEAD{}TAIL", "m".repeat(1_000));
        let truncated = truncate_tail(&text, 100, 20);
        assert!(truncated.starts_with("HEAD"));
        assert!(truncated.ends_with("TAIL"));
        assert!(truncated.contains("truncated"));
        assert!(truncated.contains("908 chars omitted of 1008"));
        assert_eq!(truncate_tail("short", 100, 20), "short");
    }

    #[test]
    fn truncate_head_tail_bytes_is_utf8_safe_and_caps_tool_results() {
        let content = format!("头部命令{}结尾报错", "中".repeat(200));
        let truncated = super::truncate_head_tail_bytes(&content, 60);
        assert!(truncated.starts_with("头部命令"));
        assert!(truncated.ends_with("结尾报错"));
        assert!(truncated.contains("bytes /"));
        assert!(truncated.contains("chars omitted"));

        let mut session = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: vec![ConversationMessage::tool_result("1", "bash", content, true)],
            archived: Vec::new(),
        };
        // Char count (~208) fits under max_output_chars=500, but byte length (>600) triggers byte cap.
        let count = super::truncate_oversized_tool_results_with_bytes(&mut session, 500, 120);
        assert_eq!(count, 1);
        let ContentBlock::ToolResult { output, .. } = &session.messages[0].blocks[0] else {
            panic!("expected tool result");
        };
        assert!(output.starts_with("头部命令"));
        assert!(output.ends_with("结尾报错"));
    }

    #[test]
    fn summary_captures_unresolved_errors_and_latest_verification() {
        let session = Session {
            version: 1,
            meta: SessionMeta::default(),
            messages: vec![
                ConversationMessage::tool_result("1", "read_file", "missing tmp.rs", true),
                ConversationMessage::tool_result("2", "read_file", "ok content", false),
                ConversationMessage::tool_result("3", "edit_file", "old_string not found", true),
                ConversationMessage::tool_result(
                    "4",
                    "bash",
                    "cargo clippy --workspace passed",
                    false,
                ),
                ConversationMessage::user_text("recent"),
            ],
            archived: Vec::new(),
        };
        let result = compact_session(
            &session,
            CompactionConfig {
                preserve_recent_messages: 1,
                max_estimated_tokens: 0,
                ..CompactionConfig::default()
            },
        );
        assert!(result.summary.contains("## Unresolved Errors"));
        assert!(result
            .summary
            .contains("edit_file error: old_string not found"));
        assert!(!result.summary.contains("read_file error: missing tmp.rs"));
        assert!(result.summary.contains("cargo clippy --workspace passed"));
    }
}

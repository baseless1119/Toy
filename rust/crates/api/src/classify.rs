//! Shared upstream error classification used across API, GUI, CLI, and bridge crates.

/// 正文中出现即视为过载/网络抖动的特征（不区分大小写）。
/// 反代可能用 403 携带这类正文表示繁忙，因此不能仅凭状态码判定。
const TRANSIENT_BODY_MARKERS: &[&str] = &[
    "busy",
    "overloaded",
    "rate limit",
    "temporarily",
    "繁忙",
    "timed out",
    "timeout",
    "connection",
    "broken pipe",
    "reset by peer",
    "econnreset",
    "epipe",
    "etimedout",
    "econnrefused",
    "network",
    "http error",
    "upstream_error",
    "upstream sse stream failed",
    "malformed_response",
    "throttling",
    "too many requests",
    "too many tokens, please wait",
];

/// 鉴权/权限失败特征：这类错误等待无法恢复，必须立即失败。
const AUTH_FAILURE_MARKERS: &[&str] = &[
    "returned 401",
    "returned 403",
    "authentication_error",
    "permission_error",
    "invalid api key",
    "invalid_api_key",
    "invalid x-api-key",
    "unauthorized",
];

/// 上游在“输入超过模型窗口”时返回的错误特征；这类错误必须走压缩兜底。
const CONTEXT_OVERFLOW_MARKERS: &[&str] = &[
    "ran out of room in the model's context window",
    "remote compact task",
    "prompt is too long",
    "input is too long",
    "input exceeds the context limit",
    "context limit exceeded:",
    "request_too_large",
    "context_length_exceeded",
    "maximum context length",
    "exceeds the maximum number of tokens",
    "decoded body exceeds",
    "payload too large",
    "returned 413",
];

/// 网关重启或线程过期特征：旧远端线程不存在，重建线程并重放历史即可恢复。
const REMOTE_THREAD_LOST_MARKERS: &[&str] = &[
    "unknown thread",
    "thread not found",
    "no such thread",
    "unknown session",
    "session not found",
    "thread has expired",
    "session has expired",
];

/// 529 是 Anthropic 的 overloaded，与 5xx 一样属于可重试的过载。
#[must_use]
pub const fn is_retryable_status_code(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// 从 api 错误文本（形如 `anthropic api returned 502 ...`）解析 HTTP 状态码。
fn returned_status(lower_message: &str) -> Option<u16> {
    let tail = lower_message.split_once("returned ")?.1;
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// 判断错误文本是否属于可重试的临时过载/网络抖动。
#[must_use]
pub fn is_transient_error_message(message: &str) -> bool {
    if message.contains("已停止生成") || message.contains("请求已超时") || message.contains("取消")
    {
        return false;
    }
    if is_context_overflow_message(message) || is_gateway_turn_timeout_message(message) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    let transient_body = TRANSIENT_BODY_MARKERS
        .iter()
        .any(|marker| lower.contains(marker));
    // 鉴权/权限失败且正文没有过载特征：立即失败，不重试。
    if !transient_body
        && AUTH_FAILURE_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
    {
        return false;
    }
    if transient_body {
        return true;
    }
    returned_status(&lower).is_some_and(is_retryable_status_code)
}

/// 从上游上下文溢出错误信息中提取其声明的模型上下文上限（token 数）。
#[must_use]
pub fn reported_context_limit(message: &str) -> Option<u32> {
    let lower = message.to_ascii_lowercase();
    let number = if let Some((_, tail)) = lower.split_once("context limit exceeded:") {
        tail.split(['.', '\n'])
            .next()?
            .split(',')
            .find_map(|field| {
                let (name, value) = field.split_once('=')?;
                (name.trim() == "context").then_some(value)
            })?
    } else {
        lower
            .split_once("input exceeds the context limit (")?
            .1
            .split_once(" tokens)")?
            .0
    };
    number
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (1000..=100_000_000).contains(n))
}

/// 判断错误文本或响应正文是否表示上下文窗口已耗尽（不区分大小写）。
#[must_use]
pub fn is_context_overflow_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    // Amazon Bedrock 限流会返回 "Too many tokens, please wait before trying again"，
    // 属于临时限流而非上下文溢出，不能误判成需要压缩历史。
    if lower.contains("too many tokens, please wait") || lower.contains("throttling") {
        return false;
    }
    if lower.contains("too many tokens") {
        return true;
    }
    CONTEXT_OVERFLOW_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

/// 网关重启或线程过期：旧远端线程不存在，重建线程并重放历史即可恢复。
#[must_use]
pub fn is_remote_thread_lost_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    REMOTE_THREAD_LOST_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

/// 网关等待 Codex 本轮完成超时：远端线程可能仍在执行，必须换新线程重试。
#[must_use]
pub fn is_gateway_turn_timeout_message(message: &str) -> bool {
    message
        .to_ascii_lowercase()
        .contains("timed out waiting for the codex turn")
}

/// 根据上游错误文本返回简明可执行的中文排查建议，供 CLI/GUI/桥接层复用。
#[must_use]
pub fn error_remediation_hint(message: &str) -> Option<&'static str> {
    if is_context_overflow_message(message) {
        return Some("上下文超出模型窗口：请运行 /compact 压缩历史或切换更大窗口模型。");
    }
    if is_gateway_turn_timeout_message(message) {
        return Some("网关等待本轮完成超时：远端线程可能仍在运行，请新建会话或稍后重试。");
    }
    if is_remote_thread_lost_message(message) {
        return Some("远端会话已过期或网关已重启：请重新发送以自动重建线程。");
    }
    let lower = message.to_ascii_lowercase();
    let has_transient_body = TRANSIENT_BODY_MARKERS
        .iter()
        .any(|marker| lower.contains(marker));
    if !has_transient_body
        && AUTH_FAILURE_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
    {
        return Some("鉴权失败（401/403）：请检查设置中的 API Key / Token、余额及网关访问权限。");
    }
    if lower.contains("certificate")
        || lower.contains("unknown issuer")
        || lower.contains("invalid peer certificate")
        || lower.contains("tls")
    {
        return Some(
            "TLS 证书校验失败：请在设置中配置正确的自定义 CA 证书路径（PEM）或检查系统时间。",
        );
    }
    if lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("throttling")
        || lower.contains("too many requests")
        || lower.contains("too many tokens, please wait")
        || lower.contains("overloaded")
        || lower.contains("529")
    {
        return Some("触发速率限制或上游繁忙：请稍候重试，或切换到备用模型/服务商。");
    }
    if lower.contains("econnrefused")
        || lower.contains("econnreset")
        || lower.contains("etimedout")
        || lower.contains("proxy")
        || lower.contains("timed out")
        || lower.contains("dns")
    {
        return Some("网络连接或代理异常：请检查代理配置、no_proxy 列表及上游服务可达性。");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        is_context_overflow_message, is_gateway_turn_timeout_message,
        is_remote_thread_lost_message, is_retryable_status_code, is_transient_error_message,
        reported_context_limit,
    };

    #[test]
    fn retryable_status_codes_match_expected_set() {
        for status in [408, 409, 429, 500, 502, 503, 504, 529] {
            assert!(is_retryable_status_code(status), "{status} should retry");
        }
        for status in [200, 400, 401, 403, 404, 413] {
            assert!(
                !is_retryable_status_code(status),
                "{status} should not retry"
            );
        }
    }

    #[test]
    fn context_overflow_is_case_insensitive_and_excludes_bedrock_throttling() {
        assert!(is_context_overflow_message(
            "PROMPT IS TOO LONG: 213245 tokens > 200000 maximum"
        ));
        assert!(is_context_overflow_message(
            "Error: Maximum Context Length exceeded"
        ));
        assert!(is_context_overflow_message(
            "gateway error: DECODED BODY EXCEEDS 50331648 bytes"
        ));
        assert!(is_context_overflow_message(
            "anthropic api returned 413: Payload Too Large"
        ));
        let bedrock = "ThrottlingException: Too many tokens, please wait before trying again";
        assert!(!is_context_overflow_message(bedrock));
        assert!(is_transient_error_message(bedrock));
    }

    #[test]
    fn transient_classifier_handles_proxy_busy_auth_socket_and_terminal_errors() {
        assert!(is_transient_error_message(
            "anthropic api returned 403 (forbidden): busy"
        ));
        assert!(!is_transient_error_message(
            "anthropic api returned 403 (permission_error): invalid api key"
        ));
        assert!(is_transient_error_message("read ECONNRESET"));
        assert!(is_transient_error_message(
            "upstream_error: upstream SSE stream failed"
        ));
        assert!(is_transient_error_message(
            "Provider stopped with: MALFORMED_RESPONSE"
        ));
        assert!(!is_transient_error_message("已停止生成"));
        assert!(!is_transient_error_message("request id 403 processed"));
        assert!(!is_transient_error_message(
            "anthropic api returned 502: {\"error\":\"Timed out waiting for the Codex turn\"}"
        ));
    }

    #[test]
    fn gateway_timeout_and_lost_thread_are_case_insensitive() {
        assert!(is_gateway_turn_timeout_message(
            "TIMED OUT WAITING FOR THE CODEX TURN"
        ));
        assert!(is_remote_thread_lost_message(
            "returned 404: Thread Not Found"
        ));
        assert!(!is_remote_thread_lost_message("busy"));
    }

    #[test]
    fn reported_context_limit_parses_known_formats() {
        assert_eq!(
            reported_context_limit(
                "Context limit exceeded: input=20000, context=16384, output=4096."
            ),
            Some(16384)
        );
        assert_eq!(
            reported_context_limit("input exceeds the context limit (131072 tokens)"),
            Some(131_072)
        );
        assert_eq!(
            reported_context_limit("input too long; request id: 1048568"),
            None
        );
        assert_eq!(
            reported_context_limit("input exceeds the context limit (50 tokens)"),
            None
        );
    }

    #[test]
    fn error_remediation_hint_maps_common_failures_to_actionable_advice() {
        assert!(super::error_remediation_hint("prompt is too long")
            .unwrap()
            .contains("/compact"));
        assert!(
            super::error_remediation_hint("Timed out waiting for the Codex turn")
                .unwrap()
                .contains("新建会话")
        );
        assert!(super::error_remediation_hint("Thread Not Found")
            .unwrap()
            .contains("重建线程"));
        assert!(
            super::error_remediation_hint("anthropic api returned 401: invalid api key")
                .unwrap()
                .contains("API Key")
        );
        assert!(
            super::error_remediation_hint("invalid peer certificate: Unknown Issuer")
                .unwrap()
                .contains("CA 证书")
        );
        assert!(
            super::error_remediation_hint("ThrottlingException: Too many tokens, please wait")
                .unwrap()
                .contains("速率限制")
        );
        assert!(super::error_remediation_hint("connect ECONNREFUSED")
            .unwrap()
            .contains("代理"));
        assert!(super::error_remediation_hint("totally custom bug").is_none());
    }
}

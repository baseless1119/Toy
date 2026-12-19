//! `WebFetch` and `WebSearch` tool implementations extracted from `tools/src/lib.rs`.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::Read;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

const MAX_WEB_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub(crate) struct WebFetchInput {
    pub(crate) url: String,
    pub(crate) prompt: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct WebSearchInput {
    pub(crate) query: String,
    pub(crate) allowed_domains: Option<Vec<String>>,
    pub(crate) blocked_domains: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WebFetchOutput {
    bytes: usize,
    code: u16,
    #[serde(rename = "codeText")]
    code_text: String,
    result: String,
    #[serde(rename = "durationMs")]
    duration_ms: u128,
    url: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct WebSearchOutput {
    query: String,
    results: Vec<WebSearchResultItem>,
    #[serde(rename = "durationSeconds")]
    duration_seconds: f64,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum WebSearchResultItem {
    SearchResult {
        tool_use_id: String,
        content: Vec<SearchHit>,
    },
    Commentary(String),
}

#[derive(Debug, Serialize)]
struct SearchHit {
    title: String,
    url: String,
}

pub(crate) fn execute_web_fetch(input: &WebFetchInput) -> Result<WebFetchOutput, String> {
    let started = Instant::now();
    let client = shared_http_client()?;
    let request_url = normalize_fetch_url(&input.url)?;
    let response = client
        .get(request_url)
        .send()
        .map_err(|error| error.to_string())?;

    let status = response.status();
    let final_url = response.url().to_string();
    let code = status.as_u16();
    let code_text = status.canonical_reason().unwrap_or("Unknown").to_string();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = read_response_text_bounded(response, MAX_WEB_RESPONSE_BYTES)?;
    let bytes = body.len();
    let normalized = normalize_fetched_content(&body, &content_type);
    let result = summarize_web_fetch(&final_url, &input.prompt, &normalized, &body, &content_type);

    Ok(WebFetchOutput {
        bytes,
        code,
        code_text,
        result,
        duration_ms: started.elapsed().as_millis(),
        url: final_url,
    })
}

pub(crate) fn execute_web_search(input: &WebSearchInput) -> Result<WebSearchOutput, String> {
    let started = Instant::now();
    let client = shared_http_client()?;
    let search_url = build_search_url(&input.query)?;
    let response = client
        .get(search_url)
        .send()
        .map_err(|error| error.to_string())?;

    let final_url = response.url().clone();
    let html = read_response_text_bounded(response, MAX_WEB_RESPONSE_BYTES)?;
    let mut hits = extract_search_hits(&html);

    if hits.is_empty() && final_url.host_str().is_some() {
        hits = extract_search_hits_from_generic_links(&html);
    }

    if let Some(allowed) = input.allowed_domains.as_ref() {
        hits.retain(|hit| host_matches_list(&hit.url, allowed));
    }
    if let Some(blocked) = input.blocked_domains.as_ref() {
        hits.retain(|hit| !host_matches_list(&hit.url, blocked));
    }

    dedupe_hits(&mut hits);
    hits.truncate(8);

    let summary = if hits.is_empty() {
        format!("No web search results matched the query {:?}.", input.query)
    } else {
        let rendered_hits = hits
            .iter()
            .map(|hit| format!("- [{}]({})", hit.title, hit.url))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "Search results for {:?}. Include a Sources section in the final answer.\n{}",
            input.query, rendered_hits
        )
    };

    Ok(WebSearchOutput {
        query: input.query.clone(),
        results: vec![
            WebSearchResultItem::Commentary(summary),
            WebSearchResultItem::SearchResult {
                tool_use_id: String::from("web_search_1"),
                content: hits,
            },
        ],
        duration_seconds: started.elapsed().as_secs_f64(),
    })
}

fn shared_http_client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::limited(10))
                .user_agent("toy-tools/0.2")
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn read_response_text_bounded(
    response: reqwest::blocking::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let mut bytes = Vec::new();
    let limit = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    response
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn normalize_fetch_url(url: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
    if parsed.scheme() == "http" {
        let host = parsed.host_str().unwrap_or_default();
        if host != "localhost" && host != "127.0.0.1" && host != "::1" {
            let mut upgraded = parsed;
            upgraded
                .set_scheme("https")
                .map_err(|()| String::from("failed to upgrade URL to https"))?;
            return Ok(upgraded.to_string());
        }
    }
    Ok(parsed.to_string())
}

fn build_search_url(query: &str) -> Result<reqwest::Url, String> {
    if let Ok(base) = std::env::var("TOY_WEB_SEARCH_BASE_URL") {
        let mut url = reqwest::Url::parse(&base).map_err(|error| error.to_string())?;
        url.query_pairs_mut().append_pair("q", query);
        return Ok(url);
    }

    let mut url = reqwest::Url::parse("https://html.duckduckgo.com/html/")
        .map_err(|error| error.to_string())?;
    url.query_pairs_mut().append_pair("q", query);
    Ok(url)
}

fn normalize_fetched_content(body: &str, content_type: &str) -> String {
    if content_type.contains("html") {
        html_to_text(body)
    } else {
        body.trim().to_string()
    }
}

fn summarize_web_fetch(
    url: &str,
    prompt: &str,
    content: &str,
    raw_body: &str,
    content_type: &str,
) -> String {
    let lower_prompt = prompt.to_lowercase();
    let compact: Cow<'_, str> = if content_type.contains("html") {
        // `html_to_text` already collapsed whitespace.
        Cow::Borrowed(content)
    } else {
        Cow::Owned(collapse_whitespace(content))
    };

    let detail = if lower_prompt.contains("title") {
        extract_title(content, raw_body, content_type).map_or_else(
            || preview_text(&compact, 600),
            |title| format!("Title: {title}"),
        )
    } else if lower_prompt.contains("summary") || lower_prompt.contains("summarize") {
        preview_text(&compact, 900)
    } else {
        let preview = preview_text(&compact, 900);
        format!("Prompt: {prompt}\nContent preview:\n{preview}")
    };

    format!("Fetched {url}\n{detail}")
}

pub(crate) fn extract_title(content: &str, raw_body: &str, content_type: &str) -> Option<String> {
    if content_type.contains("html") {
        // ASCII-only lowercasing preserves 1:1 byte offsets with `raw_body`,
        // avoiding UTF-8 char-boundary panics on case-expanding non-ASCII chars.
        let lowered = raw_body.to_ascii_lowercase();
        if let Some(start) = lowered.find("<title") {
            let tag_end = lowered[start..].find('>')?;
            let after = start + tag_end + 1;
            if let Some(end_rel) = lowered[after..].find("</title>") {
                let title =
                    collapse_whitespace(&decode_html_entities(&raw_body[after..after + end_rel]));
                if !title.is_empty() {
                    return Some(title);
                }
            }
        }
    }

    for line in content.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn strip_html_tag_blocks(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    if !lower.contains(&open) {
        return html.to_owned();
    }
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(rel_start) = lower[cursor..].find(&open) {
        let start = cursor + rel_start;
        out.push_str(&html[cursor..start]);
        let search_from = start + open.len();
        if let Some(rel_end) = lower[search_from..].find(&close) {
            cursor = search_from + rel_end + close.len();
        } else {
            cursor = html.len();
            break;
        }
    }
    out.push_str(&html[cursor..]);
    out
}

pub(crate) fn html_to_text(html: &str) -> String {
    let no_script = strip_html_tag_blocks(html, "script");
    let cleaned = strip_html_tag_blocks(&no_script, "style");
    let mut text = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    let mut previous_was_space = false;

    for ch in cleaned.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if in_tag => {}
            '&' => {
                text.push('&');
                previous_was_space = false;
            }
            ch if ch.is_whitespace() => {
                if !previous_was_space {
                    text.push(' ');
                    previous_was_space = true;
                }
            }
            _ => {
                text.push(ch);
                previous_was_space = false;
            }
        }
    }

    collapse_whitespace(&decode_html_entities(&text))
}

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &input[i..];
            if let Some((entity_len, replacement)) = if rest.starts_with("&amp;") {
                Some((5, '&'))
            } else if rest.starts_with("&lt;") {
                Some((4, '<'))
            } else if rest.starts_with("&gt;") {
                Some((4, '>'))
            } else if rest.starts_with("&quot;") {
                Some((6, '"'))
            } else if rest.starts_with("&#39;") {
                Some((5, '\''))
            } else if rest.starts_with("&nbsp;") {
                Some((6, ' '))
            } else {
                None
            } {
                out.push(replacement);
                i += entity_len;
                continue;
            }
        }
        let ch = input[i..].chars().next().expect("valid char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn preview_text(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let shortened = input.chars().take(max_chars).collect::<String>();
    format!("{}…", shortened.trim_end())
}

enum AnchorScan<'a> {
    Found {
        url: String,
        title: String,
        next: &'a str,
    },
    Skip(&'a str),
    Stop,
}

fn parse_next_anchor<'a>(remaining: &'a str, marker: &str, fallback_step: usize) -> AnchorScan<'a> {
    let Some(anchor_start) = remaining.find(marker) else {
        return AnchorScan::Stop;
    };
    let after_marker = &remaining[anchor_start..];
    let Some(href_idx) = after_marker.find("href=") else {
        return AnchorScan::Skip(&after_marker[fallback_step..]);
    };
    let href_slice = &after_marker[href_idx + 5..];
    let Some((url, rest)) = extract_quoted_value(href_slice) else {
        return AnchorScan::Skip(&after_marker[fallback_step..]);
    };
    let Some(close_tag_idx) = rest.find('>') else {
        return AnchorScan::Stop;
    };
    let after_tag = &rest[close_tag_idx + 1..];
    // No closing `</a>` anywhere later in the input means no further anchor can complete.
    let Some(end_anchor_idx) = after_tag.find("</a>") else {
        return AnchorScan::Stop;
    };
    let title = html_to_text(&after_tag[..end_anchor_idx]);
    AnchorScan::Found {
        url,
        title,
        next: &after_tag[end_anchor_idx + 4..],
    }
}

fn extract_search_hits(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut remaining = html;
    loop {
        match parse_next_anchor(remaining, "result__a", 1) {
            AnchorScan::Found { url, title, next } => {
                if let Some(decoded_url) = decode_duckduckgo_redirect(&url) {
                    hits.push(SearchHit {
                        title: title.trim().to_string(),
                        url: decoded_url,
                    });
                }
                remaining = next;
            }
            AnchorScan::Skip(next) => remaining = next,
            AnchorScan::Stop => break,
        }
    }
    hits
}

fn extract_search_hits_from_generic_links(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut remaining = html;
    loop {
        match parse_next_anchor(remaining, "<a", 2) {
            AnchorScan::Found { url, title, next } => {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    let decoded_url = decode_duckduckgo_redirect(&url).unwrap_or(url);
                    if decoded_url.starts_with("http://") || decoded_url.starts_with("https://") {
                        hits.push(SearchHit {
                            title: trimmed.to_string(),
                            url: decoded_url,
                        });
                    }
                }
                remaining = next;
            }
            AnchorScan::Skip(next) => remaining = next,
            AnchorScan::Stop => break,
        }
    }
    hits
}

fn extract_quoted_value(input: &str) -> Option<(String, &str)> {
    let quote = input.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = &input[quote.len_utf8()..];
    let end = rest.find(quote)?;
    Some((rest[..end].to_string(), &rest[end + quote.len_utf8()..]))
}

fn decode_duckduckgo_redirect(url: &str) -> Option<String> {
    if url.starts_with("http://") || url.starts_with("https://") {
        return Some(html_entity_decode_url(url));
    }

    let joined = if url.starts_with("//") {
        format!("https:{url}")
    } else if url.starts_with('/') {
        format!("https://duckduckgo.com{url}")
    } else {
        return None;
    };

    let parsed = reqwest::Url::parse(&joined).ok()?;
    if parsed.path() == "/l/" || parsed.path() == "/l" {
        for (key, value) in parsed.query_pairs() {
            if key == "uddg" {
                return Some(html_entity_decode_url(value.as_ref()));
            }
        }
    }
    Some(joined)
}

fn html_entity_decode_url(url: &str) -> String {
    decode_html_entities(url)
}

fn host_matches_list(url: &str, domains: &[String]) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    domains.iter().any(|domain| {
        let normalized = normalize_domain_filter(domain);
        !normalized.is_empty() && (host == normalized || host.ends_with(&format!(".{normalized}")))
    })
}

fn normalize_domain_filter(domain: &str) -> String {
    let trimmed = domain.trim();
    let candidate = reqwest::Url::parse(trimmed)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| trimmed.to_string());
    candidate
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn dedupe_hits(hits: &mut Vec<SearchHit>) {
    let mut seen = BTreeSet::new();
    hits.retain(|hit| seen.insert(hit.url.clone()));
}

#[cfg(test)]
mod tests {
    use super::{extract_search_hits, extract_search_hits_from_generic_links};

    #[test]
    fn truncated_multibyte_anchor_does_not_panic() {
        let broken = r#"<a class="result__a" href="https://example.com">中文标题未闭合"#;
        assert!(extract_search_hits(broken).is_empty());
        assert!(extract_search_hits_from_generic_links(broken).is_empty());
    }
}

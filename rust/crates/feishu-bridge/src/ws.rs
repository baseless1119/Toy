//! 飞书长连接（WebSocket）接收端。
//!
//! 没有直接用 open-lark 的 `LarkWsClient`：它的 `P2ImMessageReceiveV1` 模型把
//! `sender_id.user_id` 声明成必填 `String`，而飞书在拿不到 `user_id` 时会返回 null，
//! 导致整条事件反序列化失败（`Failed to handle event: invalid type: null`）。
//! 这里只实现接收消息所需的最小协议：取接入点、收 protobuf 帧、回 ack、发心跳。

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lark_websocket_protobuf::pbbp2::{Frame, Header};
use prost::Message as ProstMessage;
use serde::Deserialize;
use serde_json::json;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_tls_with_config, Connector};

use crate::logging;

#[cfg(test)]
mod tests;

/// 获取长连接接入点的接口（飞书的路径本身带双斜杠，不要"修正"）。
const ENDPOINT_URL: &str = "https://open.feishu.cn//callback/ws/endpoint";
/// 超过该时长收不到任何帧就判定连接已死，交给外层重连。
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// 空闲检查间隔。
const CHECK_INTERVAL: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_SEEN_EVENT_IDS: usize = 1024;

#[derive(Default)]
struct EventDeduper {
    seen: HashSet<String>,
    order: VecDeque<String>,
}

impl EventDeduper {
    fn mark_if_new(&mut self, event_id: &str) -> bool {
        if event_id.is_empty() {
            return true;
        }
        if !self.seen.insert(event_id.to_owned()) {
            return false;
        }
        self.order.push_back(event_id.to_owned());
        while self.order.len() > MAX_SEEN_EVENT_IDS {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        true
    }
}

/// 收到的一条用户消息。
#[derive(Debug, Clone)]
pub struct IncomingMessage {
    pub chat_id: String,
    pub open_id: String,
    pub sender_type: String,
    pub message_type: String,
    pub content: String,
    pub mention_keys: Vec<String>,
}

#[derive(Deserialize)]
struct EndpointEnvelope {
    code: i32,
    msg: String,
    data: Option<Endpoint>,
}

#[derive(Deserialize)]
struct Endpoint {
    #[serde(rename = "URL")]
    url: String,
    #[serde(rename = "ClientConfig")]
    client_config: Option<ClientConfig>,
}

#[derive(Deserialize)]
struct ClientConfig {
    #[serde(rename = "PingInterval")]
    ping_interval: Option<u64>,
}

#[derive(Deserialize)]
struct EventEnvelope {
    header: Option<EventHeader>,
    event: serde_json::Value,
}

#[derive(Deserialize)]
struct EventHeader {
    event_id: Option<String>,
    event_type: Option<String>,
}

struct Connection {
    url: String,
    ping_interval: Duration,
}

/// 建立连接并持续接收事件，连接断开或出错时返回错误，由调用方重连。
pub async fn run(
    app_id: &str,
    app_secret: &str,
    on_message: Arc<dyn Fn(IncomingMessage) + Send + Sync>,
) -> Result<(), String> {
    let connection = fetch_endpoint(app_id, app_secret).await?;
    run_connection(connection, on_message).await
}

// Keep certificate-loading failures fail-closed. The newer upstream default can
// continue with a partial certificate set after errors; the old connector did not.
fn native_tls_config() -> Result<rustls::ClientConfig, std::io::Error> {
    let loaded = rustls_native_certs::load_native_certs();
    if !loaded.errors.is_empty() {
        return Err(std::io::Error::other(format!(
            "native certificate loading failed: {:?}",
            loaded.errors
        )));
    }
    let mut roots = rustls::RootCertStore::empty();
    let (added, _) = roots.add_parsable_certificates(loaded.certs);
    if added == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no usable native root certificates",
        ));
    }
    Ok(rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth())
}

async fn run_connection(
    connection: Connection,
    on_message: Arc<dyn Fn(IncomingMessage) + Send + Sync>,
) -> Result<(), String> {
    let service_id = parse_service_id(&connection.url);
    let request = connection
        .url
        .into_client_request()
        .map_err(|error| format!("连接地址无效：{error}"))?;
    let connector = if request.uri().scheme_str() == Some("wss") {
        let tls_config = tokio::task::spawn_blocking(native_tls_config)
            .await
            .map_err(|error| format!("加载本机证书任务失败：{error}"))?
            .map_err(|error| format!("加载本机证书失败：{error}"))?;
        Some(Connector::Rustls(Arc::new(tls_config)))
    } else {
        None
    };
    let (socket, _) = tokio::time::timeout(
        CONNECT_TIMEOUT,
        connect_async_tls_with_config(request, None, false, connector),
    )
    .await
    .map_err(|_| "连接长连接超时".to_string())?
    .map_err(|error| format!("连接长连接失败：{error}"))?;
    logging::info("飞书长连接已建立");

    let (mut sink, mut stream) = socket.split();
    let mut ping = tokio::time::interval(connection.ping_interval);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut check = tokio::time::interval(CHECK_INTERVAL);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_inbound = Instant::now();
    let mut deduper = EventDeduper::default();

    loop {
        tokio::select! {
            inbound = stream.next() => {
                let Some(message) = inbound else {
                    return Err("长连接被对端关闭".to_string());
                };
                let message = message.map_err(|error| format!("读取长连接失败：{error}"))?;
                last_inbound = Instant::now();
                let Message::Binary(bytes) = message else {
                    continue;
                };
                let frame = Frame::decode(&*bytes)
                    .map_err(|error| format!("解析帧失败：{error}"))?;
                if frame.method != 1 || header_value(&frame, "type").as_deref() != Some("event") {
                    continue;
                }
                // 先回 ack，飞书要求 3 秒内确认收到。
                let mut response = frame.clone();
                response.headers.push(Header {
                    key: "biz_rt".to_string(),
                    value: "0".to_string(),
                });
                response.payload = Some(br#"{"code":200,"headers":{},"data":[]}"#.to_vec());
                tokio::time::timeout(
                    SEND_TIMEOUT,
                    sink.send(Message::Binary(response.encode_to_vec().into())),
                )
                .await
                .map_err(|_| "回复 ack 超时".to_string())?
                .map_err(|error| format!("回复 ack 失败：{error}"))?;
                if let Some(payload) = frame.payload.as_deref() {
                    dispatch(payload, &mut deduper, on_message.as_ref());
                }
            }
            _ = ping.tick() => {
                let frame = Frame {
                    seq_id: 0,
                    log_id: 0,
                    service: service_id,
                    method: 0,
                    headers: vec![Header {
                        key: "type".to_string(),
                        value: "ping".to_string(),
                    }],
                    payload_encoding: None,
                    payload_type: None,
                    payload: None,
                    log_id_new: None,
                };
                tokio::time::timeout(
                    SEND_TIMEOUT,
                    sink.send(Message::Binary(frame.encode_to_vec().into())),
                )
                .await
                .map_err(|_| "发送心跳超时".to_string())?
                .map_err(|error| format!("发送心跳失败：{error}"))?;
            }
            _ = check.tick() => {
                if last_inbound.elapsed() > IDLE_TIMEOUT {
                    return Err("长连接长时间无数据，主动重连".to_string());
                }
            }
        }
    }
}

fn endpoint_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

async fn fetch_endpoint(app_id: &str, app_secret: &str) -> Result<Connection, String> {
    let response = endpoint_http_client()
        .post(ENDPOINT_URL)
        .header("locale", "zh")
        .json(&json!({ "AppID": app_id, "AppSecret": app_secret }))
        .send()
        .await
        .map_err(|error| format!("请求长连接接入点失败：{error}"))?;
    let envelope: EndpointEnvelope = response
        .json()
        .await
        .map_err(|error| format!("解析接入点响应失败：{error}"))?;
    if envelope.code != 0 {
        return Err(format!(
            "获取长连接接入点失败：{} {}",
            envelope.code, envelope.msg
        ));
    }
    let data = envelope.data.ok_or("接入点响应缺少 data")?;
    if data.url.is_empty() {
        return Err("接入点地址为空".to_string());
    }
    let ping_interval = data
        .client_config
        .and_then(|config| config.ping_interval)
        .unwrap_or(90)
        .max(10);
    Ok(Connection {
        url: data.url,
        ping_interval: Duration::from_secs(ping_interval),
    })
}

/// 从接入点 URL 的 query 里取 `service_id，取不到就用` 0。
fn parse_service_id(url: &str) -> i32 {
    url.split(['?', '&'])
        .find_map(|part| part.strip_prefix("service_id="))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn header_value(frame: &Frame, key: &str) -> Option<String> {
    frame
        .headers
        .iter()
        .find(|header| header.key == key)
        .map(|header| header.value.clone())
}

/// 把事件载荷解析成我们自己的结构，缺字段时按空值处理。
fn dispatch(
    payload: &[u8],
    deduper: &mut EventDeduper,
    on_message: &(dyn Fn(IncomingMessage) + Send + Sync),
) {
    let envelope = match serde_json::from_slice::<EventEnvelope>(payload) {
        Ok(value) => value,
        Err(error) => {
            logging::error(&format!("解析事件失败：{error}"));
            return;
        }
    };
    if let Some(event_id) = envelope
        .header
        .as_ref()
        .and_then(|header| header.event_id.as_deref())
    {
        if !deduper.mark_if_new(event_id) {
            logging::info(&format!("忽略重复事件 {event_id}"));
            return;
        }
    }
    let event_type = envelope
        .header
        .as_ref()
        .and_then(|header| header.event_type.as_deref())
        .unwrap_or_default();
    if event_type != "im.message.receive_v1" {
        logging::info(&format!("忽略事件 {event_type}"));
        return;
    }

    let event = &envelope.event;
    let message = &event["message"];
    let chat_id = text(message, "chat_id");
    if chat_id.is_empty() {
        logging::error("事件缺少 chat_id，已忽略");
        return;
    }
    let mention_keys = message["mentions"]
        .as_array()
        .map_or_else(Vec::new, |mentions| {
            mentions
                .iter()
                .map(|mention| text(mention, "key"))
                .filter(|key| !key.is_empty())
                .collect()
        });

    on_message(IncomingMessage {
        chat_id,
        open_id: text(&event["sender"]["sender_id"], "open_id"),
        sender_type: text(&event["sender"], "sender_type"),
        message_type: text(message, "message_type"),
        content: text(message, "content"),
        mention_keys,
    });
}

/// 取 JSON 字符串字段，缺失或非字符串时返回空串。
fn text(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|field| field.as_str())
        .unwrap_or_default()
        .to_string()
}

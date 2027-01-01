//! Feishu bot long-connection transport.
//!
//! Feishu pushes events over an outbound WebSocket connection. The control
//! plane only needs to consume complete event payloads from the returned
//! channel; acknowledgements, ping/pong, reconnects and binary framing remain
//! inside this module.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Long-connection setup or transport failure.
#[derive(Debug, Error)]
pub enum FeishuError {
    #[error("Feishu endpoint request failed: {0}")]
    Http(String),
    #[error("Feishu returned no long-connection endpoint")]
    MissingEndpoint,
    #[error("Feishu long-connection frame is malformed: {0}")]
    Frame(String),
}

#[derive(Debug, Deserialize)]
struct EndpointEnvelope {
    code: i32,
    #[serde(default)]
    msg: String,
    data: Option<EndpointData>,
}

#[derive(Debug, Deserialize)]
struct EndpointData {
    #[serde(rename = "URL")]
    url: String,
    #[serde(rename = "ClientConfig", default)]
    config: ClientConfig,
}

#[derive(Clone, Debug, Deserialize)]
struct ClientConfig {
    #[serde(rename = "ReconnectInterval", default = "default_reconnect")]
    reconnect_interval: u64,
    #[serde(rename = "PingInterval", default = "default_ping")]
    ping_interval: u64,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            reconnect_interval: default_reconnect(),
            ping_interval: default_ping(),
        }
    }
}

fn default_reconnect() -> u64 {
    5
}

fn default_ping() -> u64 {
    120
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Header {
    key: String,
    value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Frame {
    seq_id: u64,
    log_id: u64,
    service: i32,
    method: i32,
    headers: Vec<Header>,
    payload_encoding: String,
    payload_type: String,
    payload: Vec<u8>,
    log_id_new: String,
}

impl Frame {
    fn header(&self, key: &str) -> &str {
        self.headers
            .iter()
            .find(|header| header.key == key)
            .map(|header| header.value.as_str())
            .unwrap_or_default()
    }

    fn ping(service: i32) -> Self {
        Self {
            service,
            headers: vec![Header {
                key: "type".to_owned(),
                value: "ping".to_owned(),
            }],
            ..Self::default()
        }
    }

    fn pong(service: i32) -> Self {
        Self {
            service,
            headers: vec![Header {
                key: "type".to_owned(),
                value: "pong".to_owned(),
            }],
            ..Self::default()
        }
    }
}

fn varint(mut value: u64, output: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        output.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn field_varint(field: u32, value: u64, output: &mut Vec<u8>) {
    varint(u64::from(field << 3), output);
    varint(value, output);
}

fn field_bytes(field: u32, value: &[u8], output: &mut Vec<u8>) {
    varint(u64::from((field << 3) | 2), output);
    varint(value.len() as u64, output);
    output.extend_from_slice(value);
}

fn encode_frame(frame: &Frame) -> Vec<u8> {
    let mut output = Vec::new();
    field_varint(1, frame.seq_id, &mut output);
    field_varint(2, frame.log_id, &mut output);
    field_varint(3, frame.service as u64, &mut output);
    field_varint(4, frame.method as u64, &mut output);
    for header in &frame.headers {
        let mut encoded = Vec::new();
        field_bytes(1, header.key.as_bytes(), &mut encoded);
        field_bytes(2, header.value.as_bytes(), &mut encoded);
        field_bytes(5, &encoded, &mut output);
    }
    if !frame.payload_encoding.is_empty() {
        field_bytes(6, frame.payload_encoding.as_bytes(), &mut output);
    }
    if !frame.payload_type.is_empty() {
        field_bytes(7, frame.payload_type.as_bytes(), &mut output);
    }
    if !frame.payload.is_empty() {
        field_bytes(8, &frame.payload, &mut output);
    }
    if !frame.log_id_new.is_empty() {
        field_bytes(9, frame.log_id_new.as_bytes(), &mut output);
    }
    output
}

fn read_varint(bytes: &[u8], index: &mut usize) -> Result<u64, FeishuError> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *bytes
            .get(*index)
            .ok_or_else(|| FeishuError::Frame("truncated varint".to_owned()))?;
        *index += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(FeishuError::Frame("varint is too long".to_owned()))
}

fn read_bytes<'a>(bytes: &'a [u8], index: &mut usize) -> Result<&'a [u8], FeishuError> {
    let length = read_varint(bytes, index)? as usize;
    let end = index
        .checked_add(length)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| FeishuError::Frame("truncated byte field".to_owned()))?;
    let value = &bytes[*index..end];
    *index = end;
    Ok(value)
}

fn decode_header(bytes: &[u8]) -> Result<Header, FeishuError> {
    let mut index = 0;
    let mut header = Header::default();
    while index < bytes.len() {
        let key = read_varint(bytes, &mut index)?;
        match (key >> 3, key & 7) {
            (1, 2) => header.key = String::from_utf8_lossy(read_bytes(bytes, &mut index)?).into(),
            (2, 2) => header.value = String::from_utf8_lossy(read_bytes(bytes, &mut index)?).into(),
            (_, wire) => skip_wire(bytes, &mut index, wire)?,
        }
    }
    Ok(header)
}

fn skip_wire(bytes: &[u8], index: &mut usize, wire: u64) -> Result<(), FeishuError> {
    match wire {
        0 => {
            read_varint(bytes, index)?;
        }
        1 => *index = index.saturating_add(8),
        2 => {
            read_bytes(bytes, index)?;
        }
        5 => *index = index.saturating_add(4),
        _ => return Err(FeishuError::Frame(format!("unsupported wire type {wire}"))),
    }
    if *index > bytes.len() {
        return Err(FeishuError::Frame("truncated field".to_owned()));
    }
    Ok(())
}

fn decode_frame(bytes: &[u8]) -> Result<Frame, FeishuError> {
    let mut index = 0;
    let mut frame = Frame::default();
    while index < bytes.len() {
        let key = read_varint(bytes, &mut index)?;
        match (key >> 3, key & 7) {
            (1, 0) => frame.seq_id = read_varint(bytes, &mut index)?,
            (2, 0) => frame.log_id = read_varint(bytes, &mut index)?,
            (3, 0) => frame.service = read_varint(bytes, &mut index)? as i32,
            (4, 0) => frame.method = read_varint(bytes, &mut index)? as i32,
            (5, 2) => frame
                .headers
                .push(decode_header(read_bytes(bytes, &mut index)?)?),
            (6, 2) => {
                frame.payload_encoding =
                    String::from_utf8_lossy(read_bytes(bytes, &mut index)?).into()
            }
            (7, 2) => {
                frame.payload_type = String::from_utf8_lossy(read_bytes(bytes, &mut index)?).into()
            }
            (8, 2) => frame.payload = read_bytes(bytes, &mut index)?.to_vec(),
            (9, 2) => {
                frame.log_id_new = String::from_utf8_lossy(read_bytes(bytes, &mut index)?).into()
            }
            (_, wire) => skip_wire(bytes, &mut index, wire)?,
        }
    }
    Ok(frame)
}

fn complete_event_payload(
    fragments: &mut HashMap<String, Vec<Option<Vec<u8>>>>,
    frame: &Frame,
) -> Option<Vec<u8>> {
    let sum = frame
        .header("sum")
        .parse::<usize>()
        .unwrap_or(1)
        .clamp(1, 128);
    if sum == 1 {
        return Some(frame.payload.clone());
    }
    let sequence = frame.header("seq").parse::<usize>().ok()?;
    let message_id = frame.header("message_id").to_owned();
    let parts = fragments
        .entry(message_id.clone())
        .or_insert_with(|| vec![None; sum]);
    if parts.len() != sum || sequence >= sum {
        fragments.remove(&message_id);
        return None;
    }
    parts[sequence] = Some(frame.payload.clone());
    if parts.iter().any(Option::is_none) {
        return None;
    }
    Some(
        fragments
            .remove(&message_id)
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .flatten()
            .collect(),
    )
}

async fn endpoint(
    client: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
) -> Result<(String, ClientConfig), FeishuError> {
    endpoint_at(client, "https://open.feishu.cn", app_id, app_secret).await
}

async fn endpoint_at(
    client: &reqwest::Client,
    api_base: &str,
    app_id: &str,
    app_secret: &str,
) -> Result<(String, ClientConfig), FeishuError> {
    let response = client
        .post(format!(
            "{}/callback/ws/endpoint",
            api_base.trim_end_matches('/')
        ))
        .json(&serde_json::json!({
            "AppID": app_id,
            "AppSecret": app_secret,
        }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| FeishuError::Http(error.to_string()))?
        .json::<EndpointEnvelope>()
        .await
        .map_err(|error| FeishuError::Http(error.to_string()))?;
    if response.code != 0 {
        return Err(FeishuError::Http(format!(
            "code {}: {}",
            response.code, response.msg
        )));
    }
    let data = response
        .data
        .filter(|data| !data.url.trim().is_empty())
        .ok_or(FeishuError::MissingEndpoint)?;
    Ok((data.url, data.config))
}

/// Starts one bot connection. Complete event payloads are sent to the
/// receiver while protocol acknowledgements are handled automatically.
pub async fn spawn_bot(
    app_id: String,
    app_secret: String,
) -> Result<(mpsc::Receiver<Vec<u8>>, tokio::task::JoinHandle<()>), FeishuError> {
    let client = reqwest::Client::new();
    let (url, config) = endpoint(&client, &app_id, &app_secret).await?;
    let (sender, receiver) = mpsc::channel(128);
    let task = tokio::spawn(async move {
        let mut next_url = url;
        let mut next_config = config;
        loop {
            match connect_once(&next_url, next_config.clone(), &sender).await {
                Ok(()) => tracing::warn!(%app_id, "Feishu long connection closed"),
                Err(error) => {
                    tracing::warn!(%app_id, error = %error, "Feishu long connection failed")
                }
            }
            tokio::time::sleep(Duration::from_secs(
                next_config.reconnect_interval.clamp(1, 300),
            ))
            .await;
            match endpoint(&client, &app_id, &app_secret).await {
                Ok((url, config)) => {
                    next_url = url;
                    next_config = config;
                }
                Err(error) => {
                    tracing::warn!(%app_id, error = %error, "could not refresh Feishu endpoint")
                }
            }
        }
    });
    Ok((receiver, task))
}

async fn connect_once(
    url: &str,
    config: ClientConfig,
    events: &mpsc::Sender<Vec<u8>>,
) -> Result<(), FeishuError> {
    let (socket, _) = tokio_tungstenite::connect_async(url)
        .await
        .map_err(|error| FeishuError::Http(error.to_string()))?;
    let (mut writer, mut reader) = socket.split();
    let mut ping = tokio::time::interval(Duration::from_secs(config.ping_interval.clamp(1, 300)));
    let mut service = 0i32;
    let mut fragments = HashMap::<String, Vec<Option<Vec<u8>>>>::new();
    loop {
        tokio::select! {
            _ = ping.tick() => {
                writer
                    .send(Message::Binary(encode_frame(&Frame::ping(service)).into()))
                    .await
                    .map_err(|error| FeishuError::Http(error.to_string()))?;
            }
            incoming = reader.next() => {
                let Some(incoming) = incoming else {
                    return Ok(());
                };
                let message = incoming.map_err(|error| FeishuError::Http(error.to_string()))?;
                let Message::Binary(bytes) = message else {
                    continue;
                };
                let mut frame = decode_frame(&bytes)?;
                service = frame.service;
                match frame.method {
                    0 if frame.header("type") == "ping" => {
                        writer
                            .send(Message::Binary(encode_frame(&Frame::pong(service)).into()))
                            .await
                            .map_err(|error| FeishuError::Http(error.to_string()))?;
                    }
                    1 if frame.header("type") == "event" => {
                        let Some(payload) = complete_event_payload(&mut fragments, &frame) else {
                            continue;
                        };
                        events
                            .send(payload)
                            .await
                            .map_err(|_| FeishuError::Http("event consumer stopped".to_owned()))?;
                        frame.payload = br#"{"code":200}"#.to_vec();
                        writer
                            .send(Message::Binary(encode_frame(&frame).into()))
                            .await
                            .map_err(|error| FeishuError::Http(error.to_string()))?;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trips_required_fields_headers_and_payload() {
        let frame = Frame {
            seq_id: 7,
            log_id: 9,
            service: 42,
            method: 1,
            headers: vec![Header {
                key: "type".to_owned(),
                value: "event".to_owned(),
            }],
            payload_encoding: "json".to_owned(),
            payload_type: "event".to_owned(),
            payload: b"{\"hello\":true}".to_vec(),
            log_id_new: "trace".to_owned(),
        };
        assert_eq!(decode_frame(&encode_frame(&frame)).unwrap(), frame);
    }

    #[test]
    fn ping_and_pong_frames_use_control_method() {
        assert_eq!(Frame::ping(5).method, 0);
        assert_eq!(Frame::ping(5).header("type"), "ping");
        assert_eq!(Frame::pong(5).header("type"), "pong");
    }

    #[test]
    fn fragmented_events_are_emitted_only_after_every_part_arrives() {
        let mut fragments = HashMap::new();
        let part = |sequence: &str, payload: &[u8]| Frame {
            method: 1,
            headers: vec![
                Header {
                    key: "message_id".to_owned(),
                    value: "message-1".to_owned(),
                },
                Header {
                    key: "sum".to_owned(),
                    value: "2".to_owned(),
                },
                Header {
                    key: "seq".to_owned(),
                    value: sequence.to_owned(),
                },
            ],
            payload: payload.to_vec(),
            ..Frame::default()
        };
        assert_eq!(
            complete_event_payload(&mut fragments, &part("0", b"hello ")),
            None
        );
        assert_eq!(
            complete_event_payload(&mut fragments, &part("1", b"world")),
            Some(b"hello world".to_vec())
        );
    }

    #[tokio::test]
    async fn endpoint_bootstrap_decodes_url_and_timing_config() {
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/callback/ws/endpoint"))
            .and(body_json(serde_json::json!({
                "AppID": "cli_test",
                "AppSecret": "secret",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "code": 0,
                "msg": "ok",
                "data": {
                    "URL": "wss://example.invalid/ws",
                    "ClientConfig": {
                        "ReconnectInterval": 7,
                        "PingInterval": 30
                    }
                }
            })))
            .mount(&server)
            .await;
        let (url, config) =
            endpoint_at(&reqwest::Client::new(), &server.uri(), "cli_test", "secret")
                .await
                .unwrap();
        assert_eq!(url, "wss://example.invalid/ws");
        assert_eq!(config.reconnect_interval, 7);
        assert_eq!(config.ping_interval, 30);
    }

    #[tokio::test]
    async fn websocket_transport_emits_event_and_acknowledges_data_frame() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let ping = socket.next().await.unwrap().unwrap();
            let Message::Binary(ping) = ping else {
                panic!("expected binary ping");
            };
            assert_eq!(decode_frame(&ping).unwrap().header("type"), "ping");
            let event = Frame {
                seq_id: 11,
                log_id: 12,
                service: 3,
                method: 1,
                headers: vec![
                    Header {
                        key: "type".to_owned(),
                        value: "event".to_owned(),
                    },
                    Header {
                        key: "sum".to_owned(),
                        value: "1".to_owned(),
                    },
                ],
                payload: b"{\"event\":true}".to_vec(),
                ..Frame::default()
            };
            socket
                .send(Message::Binary(encode_frame(&event).into()))
                .await
                .unwrap();
            let acknowledgement = socket.next().await.unwrap().unwrap();
            let Message::Binary(acknowledgement) = acknowledgement else {
                panic!("expected binary acknowledgement");
            };
            let acknowledgement = decode_frame(&acknowledgement).unwrap();
            assert_eq!(acknowledgement.seq_id, 11);
            assert_eq!(acknowledgement.payload, br#"{"code":200}"#);
            socket.close(None).await.unwrap();
        });
        let (events, mut receiver) = mpsc::channel(4);
        let sender = events.clone();
        let url = format!("ws://{address}");
        let client =
            tokio::spawn(async move { connect_once(&url, ClientConfig::default(), &sender).await });
        let event = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event, b"{\"event\":true}");
        server.await.unwrap();
        let _ = client.await.unwrap();
    }
}

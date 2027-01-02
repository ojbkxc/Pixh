//! Text-only Anthropic Messages protocol. No network, credential storage, or
//! dispatch authority. The shared bounded SSE framer supplies named events.
//! Direct complete-event acceptance remains a pure protocol-level API.
//! Only a validated terminal message and EOF are a successful response.
//! See https://platform.claude.com/docs/en/build-with-claude/streaming

use crate::{
    DecodeError, MAX_EVENT_BYTES, State,
    registry::ModelId,
    sse::{Framer, NameMode},
};
use serde_json::{Value, json};

pub const API_VERSION: &str = "2023-06-01";
/// Native transport must use a new, separately approved API-key header
/// policy. Never reuse a Bearer credential automatically across protocols.
pub const KEY_HEADER: &str = "x-api-key";
pub const VERSION_HEADER: &str = "anthropic-version";
const MAX_BLOCKS: u64 = 64;
const MAX_EVENTS: usize = 65_536;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_MESSAGES: usize = 1024;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_TOKENS: u32 = 131_072;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Closed,
    Limit,
    InvalidJson,
    InvalidEvent,
    Unsupported,
    Provider,
    Refused,
    Truncated,
    Incomplete,
    TrailingData,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

impl From<DecodeError> for Error {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::LineTooLong | DecodeError::EventTooLong => Self::Limit,
            DecodeError::TrailingData => Self::TrailingData,
            DecodeError::Closed => Self::Closed,
            _ => Self::InvalidEvent,
        }
    }
}

/// Incremental production-independent protocol parser. No HTTP request or
/// provider credential authority exists in this module.
pub struct StreamingDecoder {
    framer: Framer,
    protocol: Decoder,
}

impl Default for StreamingDecoder {
    fn default() -> Self {
        Self {
            framer: Framer::new(NameMode::Required),
            protocol: Decoder::new(),
        }
    }
}
impl std::fmt::Debug for StreamingDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicStreamingDecoder")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl StreamingDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn state(&self) -> State {
        self.protocol.state()
    }
    pub fn verified_usage(&self) -> Option<Usage> {
        self.protocol.verified_usage()
    }
    pub fn cancel(&mut self) {
        self.protocol.cancel();
        if self.protocol.state() == State::Cancelled {
            self.framer.clear();
        }
    }
    pub fn eof(&mut self) -> Result<(), Error> {
        let result = self.protocol.eof();
        if result.is_err() {
            self.framer.clear();
        }
        result
    }
    pub fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(Event)) -> Result<(), Error> {
        if matches!(self.protocol.state(), State::Cancelled | State::Failed) {
            return Err(Error::Closed);
        }
        let result = self.framer.feed(
            bytes,
            self.protocol.state() == State::Completed,
            |name, data| {
                if let Some(event) = self
                    .protocol
                    .accept(name.ok_or(Error::InvalidEvent)?, data)?
                {
                    emit(event);
                }
                Ok(self.protocol.state() == State::Completed)
            },
        );
        if result.is_err() {
            self.protocol.state = State::Failed;
            self.protocol.eof_verified = false;
            self.framer.clear();
        }
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

pub struct Message<'a> {
    pub role: Role,
    pub text: &'a str,
}

/// Text-only conversation beginning and ending in a user turn.
/// The Messages API combines adjacent same-role turns server-side. Keep
/// the exact durable rows separate, including prior denied/failed user
/// messages, so binding/digests authorize the unchanged input bytes.
/// The body intentionally has no URL, API key, arbitrary headers, tools or
/// implicit system prompt. The caller must authorize its exact bytes.
pub fn request_body(
    model: &ModelId,
    messages: &[Message<'_>],
    max_tokens: u32,
) -> Result<Value, Error> {
    if !(1..=MAX_TOKENS).contains(&max_tokens)
        || messages.is_empty()
        || messages.len() > MAX_MESSAGES
        || messages.first().is_none_or(|m| m.role != Role::User)
        || messages.last().is_none_or(|m| m.role != Role::User)
    {
        return Err(Error::InvalidEvent);
    }
    let mut total = 0usize;
    let mut rows = Vec::with_capacity(messages.len());
    for message in messages {
        if message.text.trim().is_empty() || message.text.contains('\0') {
            return Err(Error::InvalidEvent);
        }
        total = total.checked_add(message.text.len()).ok_or(Error::Limit)?;
        if total > MAX_REQUEST_BYTES {
            return Err(Error::Limit);
        }
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        rows.push(json!({"role": role, "content": message.text}));
    }
    let body = json!({
        "model": model.as_str(),
        "max_tokens": max_tokens,
        "messages": rows,
        "stream": true,
    });
    // Escaping may expand text, so also bound the actual serialized body.
    if serde_json::to_vec(&body)
        .map_err(|_| Error::InvalidEvent)?
        .len()
        > MAX_REQUEST_BYTES
    {
        return Err(Error::Limit);
    }
    Ok(body)
}

/// Validate a raw low-level transport call against the same text-only
/// canonical request builder. Exact bytes reject duplicate/unknown members,
/// tools, arbitrary instructions, NULs and noncanonical serialization.
pub(crate) fn validate_request_bytes(bytes: &[u8]) -> Result<(), Error> {
    if bytes.is_empty() || bytes.len() > MAX_REQUEST_BYTES {
        return Err(Error::Limit);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Error::InvalidJson)?;
    let object = value
        .as_object()
        .filter(|o| o.len() == 4)
        .ok_or(Error::InvalidEvent)?;
    let model = ModelId::new(
        object
            .get("model")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidEvent)?,
    )
    .map_err(|_| Error::InvalidEvent)?;
    let max_tokens = object
        .get("max_tokens")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::InvalidEvent)?;
    if object.get("stream").and_then(Value::as_bool) != Some(true) {
        return Err(Error::InvalidEvent);
    }
    let rows = object
        .get("messages")
        .and_then(Value::as_array)
        .filter(|m| m.len() <= MAX_MESSAGES)
        .ok_or(Error::InvalidEvent)?;
    let mut messages = Vec::with_capacity(rows.len());
    for row in rows {
        let row = row
            .as_object()
            .filter(|o| o.len() == 2)
            .ok_or(Error::InvalidEvent)?;
        let role = match row.get("role").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => return Err(Error::InvalidEvent),
        };
        let text = row
            .get("content")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidEvent)?;
        messages.push(Message { role, text });
    }
    let rebuilt = request_body(&model, &messages, max_tokens)?;
    if serde_json::to_vec(&rebuilt).map_err(|_| Error::InvalidEvent)? != bytes {
        return Err(Error::InvalidEvent);
    }
    Ok(())
}

/// Raw upstream usage fields, not a computed bill or total input count.
/// Anthropic cache-read/cache-creation input counters are separate and not
/// represented here. Never map input_tokens to an OpenAI total or invent
/// absent token counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(PartialEq, Eq)]
pub enum Event {
    Text(String),
    Terminal(Usage),
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => f.debug_struct("Text").field("bytes", &text.len()).finish(),
            Self::Terminal(usage) => f.debug_tuple("Terminal").field(usage).finish(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    Thinking,
    RedactedThinking,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Finish {
    EndTurn,
    Length,
    Refusal,
    Unsupported,
}

pub struct Decoder {
    state: State,
    started: bool,
    block: Option<Block>,
    next_index: u64,
    finish: Option<Finish>,
    delta_started: bool,
    usage: Option<Usage>,
    text_bytes: usize,
    nonblank: bool,
    events: usize,
    eof_verified: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            state: State::Active,
            started: false,
            block: None,
            next_index: 0,
            finish: None,
            delta_started: false,
            usage: None,
            text_bytes: 0,
            nonblank: false,
            events: 0,
            eof_verified: false,
        }
    }
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicDecoder")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Local cancellation alone says nothing about remote completion.
    pub fn cancel(&mut self) {
        if self.state == State::Active || (self.state == State::Completed && !self.eof_verified) {
            self.state = State::Cancelled;
        }
    }

    /// A complete event only. Raw streaming callers use StreamingDecoder.
    /// Text may be provisional; never persist a reply until eof() succeeds.
    pub fn accept(&mut self, name: &str, data: &[u8]) -> Result<Option<Event>, Error> {
        match self.state {
            State::Failed | State::Cancelled => return Err(Error::Closed),
            State::Completed => {
                self.state = State::Failed;
                self.eof_verified = false;
                return Err(Error::TrailingData);
            }
            State::Active => {}
        }
        let result = self.accept_inner(name, data);
        if result.is_err() {
            self.state = State::Failed;
        }
        result
    }

    pub fn eof(&mut self) -> Result<(), Error> {
        match self.state {
            State::Completed => {
                self.eof_verified = true;
                Ok(())
            }
            State::Active => {
                self.state = State::Failed;
                Err(Error::Incomplete)
            }
            State::Failed | State::Cancelled => Err(Error::Closed),
        }
    }

    pub fn verified_usage(&self) -> Option<Usage> {
        if self.state == State::Completed && self.eof_verified {
            self.usage
        } else {
            None
        }
    }

    fn text(&mut self, text: &str) -> Result<Option<Event>, Error> {
        if text.contains('\0') {
            return Err(Error::InvalidEvent);
        }
        self.text_bytes = self
            .text_bytes
            .checked_add(text.len())
            .ok_or(Error::Limit)?;
        if self.text_bytes > MAX_TEXT_BYTES {
            return Err(Error::Limit);
        }
        self.nonblank |= !text.trim().is_empty();
        Ok((!text.is_empty()).then(|| Event::Text(text.to_owned())))
    }

    fn check_index(&self, value: &Value) -> Result<(), Error> {
        if value.get("index").and_then(Value::as_u64) != Some(self.next_index) {
            return Err(Error::InvalidEvent);
        }
        Ok(())
    }

    fn accept_inner(&mut self, name: &str, data: &[u8]) -> Result<Option<Event>, Error> {
        if data.len() > MAX_EVENT_BYTES || self.events == MAX_EVENTS || name.len() > 64 {
            return Err(Error::Limit);
        }
        self.events += 1;
        let value: Value = serde_json::from_slice(data).map_err(|_| Error::InvalidJson)?;
        if value.get("type").and_then(Value::as_str) != Some(name) {
            return Err(Error::InvalidEvent);
        }
        // Never expose rejection text, provider metadata, or error payload.
        if name == "error" {
            return Err(Error::Provider);
        }
        if name == "ping" {
            return Ok(None);
        }
        match name {
            "message_start" if !self.started => {
                let message = value.get("message").ok_or(Error::InvalidEvent)?;
                if message.get("type").and_then(Value::as_str) != Some("message")
                    || message.get("role").and_then(Value::as_str) != Some("assistant")
                    || !message
                        .get("content")
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty)
                    || !message.get("stop_reason").is_some_and(Value::is_null)
                    || message.get("stop_sequence").is_some_and(|v| !v.is_null())
                    || message.get("stop_details").is_some_and(|v| !v.is_null())
                    || message
                        .get("model")
                        .and_then(Value::as_str)
                        .is_none_or(|m| ModelId::new(m).is_err())
                {
                    return Err(Error::InvalidEvent);
                }
                let usage = message.get("usage").ok_or(Error::InvalidEvent)?;
                self.usage = Some(Usage {
                    input_tokens: counter(usage, "input_tokens")?,
                    output_tokens: counter(usage, "output_tokens")?,
                });
                self.started = true;
                Ok(None)
            }
            "content_block_start"
                if self.started
                    && self.block.is_none()
                    && self.finish.is_none()
                    && !self.delta_started =>
            {
                self.check_index(&value)?;
                if self.next_index >= MAX_BLOCKS {
                    return Err(Error::Limit);
                }
                let block = value.get("content_block").ok_or(Error::InvalidEvent)?;
                let (kind, event) = match kind(block)? {
                    "text" => (Block::Text, self.text(string(block, "text")?)?),
                    "thinking" => {
                        let _ = string(block, "thinking")?;
                        (Block::Thinking, None)
                    }
                    "redacted_thinking" => {
                        let _ = string(block, "data")?;
                        (Block::RedactedThinking, None)
                    }
                    // A tool or unimplemented output is not a text reply.
                    _ => return Err(Error::Unsupported),
                };
                self.block = Some(kind);
                Ok(event)
            }
            "content_block_delta"
                if self.started && self.block.is_some() && self.finish.is_none() =>
            {
                self.check_index(&value)?;
                if value
                    .get("replayed")
                    .is_some_and(|v| v.as_bool() != Some(false))
                {
                    return Err(Error::Unsupported);
                }
                let delta = value.get("delta").ok_or(Error::InvalidEvent)?;
                match (self.block, kind(delta)?) {
                    (Some(Block::Text), "text_delta") => self.text(string(delta, "text")?),
                    (Some(Block::Thinking), "thinking_delta") => {
                        let _ = string(delta, "thinking")?;
                        Ok(None)
                    }
                    (Some(Block::Thinking), "signature_delta") => {
                        let _ = string(delta, "signature")?;
                        Ok(None)
                    }
                    _ => Err(Error::Unsupported),
                }
            }
            "content_block_stop"
                if self.started && self.block.is_some() && self.finish.is_none() =>
            {
                self.check_index(&value)?;
                // Resumable/incomplete content was not authorized. It cannot
                // silently become a completed answer.
                if value
                    .get("incomplete")
                    .is_some_and(|v| v.as_bool() != Some(false))
                {
                    return Err(Error::Incomplete);
                }
                self.block = None;
                self.next_index += 1;
                Ok(None)
            }
            "message_delta" if self.started && self.block.is_none() && self.finish.is_none() => {
                let delta = value.get("delta").ok_or(Error::InvalidEvent)?;
                let reason = delta.get("stop_reason").ok_or(Error::InvalidEvent)?;
                let mut finish = if reason.is_null() {
                    None
                } else {
                    Some(match reason.as_str().ok_or(Error::InvalidEvent)? {
                        "end_turn" => Finish::EndTurn,
                        "max_tokens" | "model_context_window_exceeded" => Finish::Length,
                        "refusal" => Finish::Refusal,
                        _ => Finish::Unsupported,
                    })
                };
                if delta.get("stop_sequence").is_some_and(|v| !v.is_null()) {
                    return Err(Error::Unsupported);
                }
                // Messages refusals may carry private stop details. Never
                // expose them or treat a conflicting refusal marker as success.
                if let Some(details) = delta.get("stop_details").filter(|v| !v.is_null()) {
                    match details.get("type").and_then(Value::as_str) {
                        Some("refusal") => finish = Some(Finish::Refusal),
                        Some("max_tokens") if finish == Some(Finish::Length) => {}
                        _ => return Err(Error::Unsupported),
                    }
                }
                let usage = value.get("usage").ok_or(Error::InvalidEvent)?;
                let previous = self.usage.ok_or(Error::InvalidEvent)?;
                let output_tokens = counter(usage, "output_tokens")?;
                if output_tokens < previous.output_tokens {
                    return Err(Error::InvalidEvent);
                }
                if usage.get("input_tokens").is_some()
                    && counter(usage, "input_tokens")? != previous.input_tokens
                {
                    return Err(Error::InvalidEvent);
                }
                self.usage = Some(Usage {
                    output_tokens,
                    ..previous
                });
                self.finish = finish;
                self.delta_started = true;
                Ok(None)
            }
            "message_stop" if self.started && self.block.is_none() => {
                match self.finish {
                    Some(Finish::EndTurn) if self.nonblank && self.next_index > 0 => {}
                    Some(Finish::Length) => return Err(Error::Truncated),
                    Some(Finish::Refusal) => return Err(Error::Refused),
                    Some(Finish::Unsupported) => return Err(Error::Unsupported),
                    _ => return Err(Error::Incomplete),
                }
                let usage = self.usage.ok_or(Error::Incomplete)?;
                self.state = State::Completed;
                Ok(Some(Event::Terminal(usage)))
            }
            "message_start"
            | "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta"
            | "message_stop" => Err(Error::InvalidEvent),
            _ => Err(Error::Unsupported),
        }
    }
}

fn kind(value: &Value) -> Result<&str, Error> {
    string(value, "type")
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, Error> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(Error::InvalidEvent)
}
fn counter(value: &Value, key: &str) -> Result<u64, Error> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(Error::InvalidEvent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(d: &mut Decoder, name: &str, mut data: Value) -> Result<Option<Event>, Error> {
        data["type"] = json!(name);
        d.accept(name, &serde_json::to_vec(&data).unwrap())
    }
    fn start(d: &mut Decoder) {
        send(d, "message_start", json!({"message":{"type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"model":"fixture-model","usage":{"input_tokens":3,"output_tokens":0}}})).unwrap();
    }
    fn text(d: &mut Decoder, index: u64, text: &str) {
        assert_eq!(
            send(
                d,
                "content_block_start",
                json!({"index":index,"content_block":{"type":"text","text":""}})
            ),
            Ok(None)
        );
        assert_eq!(
            send(
                d,
                "content_block_delta",
                json!({"index":index,"delta":{"type":"text_delta","text":text}})
            ),
            Ok(Some(Event::Text(text.into())))
        );
        send(d, "content_block_stop", json!({"index":index})).unwrap();
    }
    fn finish(d: &mut Decoder, reason: &str) {
        send(d,"message_delta",json!({"delta":{"stop_reason":reason,"stop_sequence":null},"usage":{"output_tokens":7}})).unwrap();
    }
    #[test]
    fn request_shape_no_credentials() {
        let m = ModelId::new("fixture-model").unwrap();
        let rows = [
            Message {
                role: Role::User,
                text: "first",
            },
            Message {
                role: Role::Assistant,
                text: "reply",
            },
            Message {
                role: Role::User,
                text: "next",
            },
        ];
        let b = request_body(&m, &rows, 512).unwrap();
        assert_eq!(
            b,
            json!({"model":"fixture-model","max_tokens":512,"stream":true,"messages":[{"role":"user","content":"first"},{"role":"assistant","content":"reply"},{"role":"user","content":"next"}]})
        );
        assert_eq!(request_body(&m, &rows[..2], 512), Err(Error::InvalidEvent));
        assert_eq!(request_body(&m, &rows, 0), Err(Error::InvalidEvent));
        assert_eq!(KEY_HEADER, "x-api-key");
    }
    #[test]
    fn adjacent_same_role_rows_remain_exact_without_synthetic_turns() {
        let m = ModelId::new("fixture-model").unwrap();
        let rows = [
            Message {
                role: Role::User,
                text: "prior saved",
            },
            Message {
                role: Role::User,
                text: "next saved",
            },
            Message {
                role: Role::Assistant,
                text: "confirmed reply",
            },
            Message {
                role: Role::Assistant,
                text: "second confirmed reply",
            },
            Message {
                role: Role::User,
                text: "new question",
            },
        ];
        let body = request_body(&m, &rows, 128).unwrap();
        assert_eq!(
            body["messages"],
            json!([
                {"role":"user","content":"prior saved"},
                {"role":"user","content":"next saved"},
                {"role":"assistant","content":"confirmed reply"},
                {"role":"assistant","content":"second confirmed reply"},
                {"role":"user","content":"new question"}
            ])
        );
        assert_eq!(
            validate_request_bytes(&serde_json::to_vec(&body).unwrap()),
            Ok(())
        );
        assert_eq!(request_body(&m, &rows[2..], 128), Err(Error::InvalidEvent));
        assert_eq!(request_body(&m, &rows[..4], 128), Err(Error::InvalidEvent));
        assert_eq!(
            request_body(&m, &rows[..2], 128).unwrap()["messages"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn exact_raw_text_only_request_rejects_hidden_tools_and_noncanonical_members() {
        let m = ModelId::new("fixture-model").unwrap();
        let turns = [Message {
            role: Role::User,
            text: "fixture",
        }];
        let request = request_body(&m, &turns, 32).unwrap();
        let bytes = serde_json::to_vec(&request).unwrap();
        assert_eq!(validate_request_bytes(&bytes), Ok(()));
        let mut hidden = request.clone();
        hidden["tools"] = json!([]);
        assert!(validate_request_bytes(&serde_json::to_vec(&hidden).unwrap()).is_err());
        let raw = br#"{"max_tokens":32,"messages":[{"content":"fixture","role":"user","role":"assistant"}],"model":"fixture-model","stream":true}"#;
        assert!(validate_request_bytes(raw).is_err());
        let nul = [Message {
            role: Role::User,
            text: "a\0b",
        }];
        assert_eq!(request_body(&m, &nul, 32), Err(Error::InvalidEvent));
    }

    #[test]
    fn refuses_inconsistent_refusal_partial_blocks_replay_and_nul() {
        let mut d = Decoder::new();
        start(&mut d);
        text(&mut d, 0, "partial");
        send(&mut d,"message_delta",json!({"delta":{"stop_reason":"end_turn","stop_details":{"type":"refusal","explanation":"private"}},"usage":{"output_tokens":7}})).unwrap();
        assert_eq!(send(&mut d, "message_stop", json!({})), Err(Error::Refused));
        assert_eq!(d.verified_usage(), None);

        for (kind, payload, error) in [
            (
                "content_block_stop",
                json!({"index":0,"incomplete":true}),
                Error::Incomplete,
            ),
            (
                "content_block_delta",
                json!({"index":0,"replayed":true,"delta":{"type":"text_delta","text":"replayed"}}),
                Error::Unsupported,
            ),
            (
                "content_block_delta",
                json!({"index":0,"delta":{"type":"text_delta","text":"bad\0text"}}),
                Error::InvalidEvent,
            ),
        ] {
            let mut d = Decoder::new();
            start(&mut d);
            send(
                &mut d,
                "content_block_start",
                json!({"index":0,"content_block":{"type":"text","text":""}}),
            )
            .unwrap();
            assert_eq!(send(&mut d, kind, payload), Err(error));
            assert_eq!(d.verified_usage(), None);
        }
        let mut d = Decoder::new();
        start(&mut d);
        text(&mut d, 0, "ok");
        send(
            &mut d,
            "message_delta",
            json!({"delta":{"stop_reason":null},"usage":{"output_tokens":5}}),
        )
        .unwrap();
        assert_eq!(
            send(
                &mut d,
                "content_block_start",
                json!({"index":1,"content_block":{"type":"text","text":"late"}})
            ),
            Err(Error::InvalidEvent)
        );
    }

    #[test]
    fn unicode_and_multiple_blocks_requires_terminal_and_eof() {
        let mut d = Decoder::new();
        start(&mut d);
        send(&mut d, "ping", json!({})).unwrap();
        text(&mut d, 0, "你好 ");
        text(&mut d, 1, "🌍");
        finish(&mut d, "end_turn");
        assert_eq!(d.verified_usage(), None);
        assert_eq!(
            send(&mut d, "message_stop", json!({})),
            Ok(Some(Event::Terminal(Usage {
                input_tokens: 3,
                output_tokens: 7
            })))
        );
        assert_eq!(d.verified_usage(), None);
        d.eof().unwrap();
        assert_eq!(
            d.verified_usage(),
            Some(Usage {
                input_tokens: 3,
                output_tokens: 7
            })
        );
        assert_eq!(send(&mut d, "ping", json!({})), Err(Error::TrailingData));
        assert_eq!(d.verified_usage(), None);
    }
    #[test]
    fn thinking_discarded_and_no_hidden_only_success() {
        let mut d = Decoder::new();
        start(&mut d);
        assert_eq!(
            send(
                &mut d,
                "content_block_start",
                json!({"index":0,"content_block":{"type":"thinking","thinking":"hidden"}})
            ),
            Ok(None)
        );
        assert_eq!(
            send(
                &mut d,
                "content_block_delta",
                json!({"index":0,"delta":{"type":"thinking_delta","thinking":"secret trace"}})
            ),
            Ok(None)
        );
        assert_eq!(
            send(
                &mut d,
                "content_block_delta",
                json!({"index":0,"delta":{"type":"signature_delta","signature":"signature"}})
            ),
            Ok(None)
        );
        send(&mut d, "content_block_stop", json!({"index":0})).unwrap();
        finish(&mut d, "end_turn");
        assert_eq!(
            send(&mut d, "message_stop", json!({})),
            Err(Error::Incomplete)
        );
        assert_eq!(d.state(), State::Failed);
        assert!(!format!("{d:?}").contains("secret"));
    }
    #[test]
    fn refusal_truncation_tool_and_unknown_stops_not_success() {
        for (reason, expected) in [
            ("refusal", Error::Refused),
            ("max_tokens", Error::Truncated),
            ("tool_use", Error::Unsupported),
            ("pause_turn", Error::Unsupported),
            ("unknown", Error::Unsupported),
        ] {
            let mut d = Decoder::new();
            start(&mut d);
            text(&mut d, 0, "partial");
            finish(&mut d, reason);
            assert_eq!(send(&mut d, "message_stop", json!({})), Err(expected));
            assert_eq!(d.verified_usage(), None);
        }
    }
    #[test]
    fn eof_cancel_and_provider_error_are_terminal_non_success() {
        let mut d = Decoder::new();
        start(&mut d);
        text(&mut d, 0, "partial");
        finish(&mut d, "end_turn");
        assert_eq!(d.eof(), Err(Error::Incomplete));
        assert_eq!(d.verified_usage(), None);
        let mut d = Decoder::new();
        start(&mut d);
        d.cancel();
        assert_eq!(send(&mut d, "message_stop", json!({})), Err(Error::Closed));
        assert_eq!(d.state(), State::Cancelled);
        let mut d = Decoder::new();
        let e = send(
            &mut d,
            "error",
            json!({"error":{"message":"private credential or reasoning"}}),
        )
        .unwrap_err();
        assert_eq!(e, Error::Provider);
        assert!(!format!("{e:?}").contains("private"));
    }
    #[test]
    fn malformed_order_and_usage_refused() {
        let mut d = Decoder::new();
        start(&mut d);
        assert_eq!(
            send(
                &mut d,
                "content_block_start",
                json!({"index":1,"content_block":{"type":"text","text":""}})
            ),
            Err(Error::InvalidEvent)
        );
        let mut d = Decoder::new();
        start(&mut d);
        text(&mut d, 0, "ok");
        send(
            &mut d,
            "message_delta",
            json!({"delta":{"stop_reason":null},"usage":{"output_tokens":7}}),
        )
        .unwrap();
        assert_eq!(
            send(
                &mut d,
                "message_delta",
                json!({"delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":6}})
            ),
            Err(Error::InvalidEvent)
        );
        let mut d = Decoder::new();
        assert_eq!(
            d.accept("ping", br#"{"type":"message_stop"}"#),
            Err(Error::InvalidEvent)
        );
        let mut d = Decoder::new();
        assert_eq!(d.accept("ping", b"{"), Err(Error::InvalidJson));
    }
    #[test]
    fn redacted_thinking_then_valid_text_and_cumulative_usage() {
        let mut d = Decoder::new();
        start(&mut d);
        assert_eq!(
            send(
                &mut d,
                "content_block_start",
                json!({"index":0,"content_block":{"type":"redacted_thinking","data":"private blob"}})
            ),
            Ok(None)
        );
        send(&mut d, "content_block_stop", json!({"index":0})).unwrap();
        text(&mut d, 1, "only visible");
        send(
            &mut d,
            "message_delta",
            json!({"delta":{"stop_reason":null},"usage":{"output_tokens":5}}),
        )
        .unwrap();
        finish(&mut d, "end_turn");
        send(&mut d, "message_stop", json!({})).unwrap();
        d.eof().unwrap();
        assert_eq!(
            d.verified_usage(),
            Some(Usage {
                input_tokens: 3,
                output_tokens: 7
            })
        );
        assert_eq!(
            format!("{:?}", Event::Text("private body".into())),
            "Text { bytes: 12 }"
        );
    }

    #[test]
    fn cancel_between_terminal_and_eof_and_blank_reply_refused() {
        let mut d = Decoder::new();
        start(&mut d);
        text(&mut d, 0, "provisional");
        finish(&mut d, "end_turn");
        send(&mut d, "message_stop", json!({})).unwrap();
        d.cancel();
        assert_eq!(d.eof(), Err(Error::Closed));
        assert_eq!(d.verified_usage(), None);
        let mut d = Decoder::new();
        start(&mut d);
        text(&mut d, 0, "   ");
        finish(&mut d, "end_turn");
        assert_eq!(
            send(&mut d, "message_stop", json!({})),
            Err(Error::Incomplete)
        );
    }

    fn named_wire_fixture() -> Vec<u8> {
        let mut wire = b"\xef\xbb\xbf: comment\r\n\r\n".to_vec();
        let frames = [
            (
                "message_start",
                json!({"message":{"type":"message","role":"assistant","content":[],"stop_reason":null,"stop_sequence":null,"model":"fixture-model","usage":{"input_tokens":3,"output_tokens":0}}}),
            ),
            (
                "content_block_start",
                json!({"index":0,"content_block":{"type":"text","text":""}}),
            ),
            (
                "content_block_delta",
                json!({"index":0,"delta":{"type":"text_delta","text":"你好🌍"}}),
            ),
            ("content_block_stop", json!({"index":0})),
            (
                "message_delta",
                json!({"delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":7}}),
            ),
            ("message_stop", json!({})),
        ];
        for (name, mut data) in frames {
            data["type"] = json!(name);
            wire.extend_from_slice(format!("event: {name}\r\n").as_bytes());
            // Multi-line data joins with LF, including JSON whitespace.
            for line in serde_json::to_string_pretty(&data).unwrap().lines() {
                wire.extend_from_slice(format!("data: {line}\r\n").as_bytes());
            }
            wire.extend_from_slice(b"\r\n");
        }
        wire
    }

    #[test]
    fn named_stream_all_byte_splits_and_utf8_are_identical() {
        let wire = named_wire_fixture();
        for split in 0..=wire.len() {
            let mut d = StreamingDecoder::new();
            let mut events = Vec::new();
            d.feed(&wire[..split], |e| events.push(e)).unwrap();
            d.feed(&wire[split..], |e| events.push(e)).unwrap();
            assert_eq!(d.verified_usage(), None);
            d.eof().unwrap();
            assert_eq!(
                events,
                vec![
                    Event::Text("你好🌍".into()),
                    Event::Terminal(Usage {
                        input_tokens: 3,
                        output_tokens: 7
                    })
                ]
            );
            assert_eq!(
                d.verified_usage(),
                Some(Usage {
                    input_tokens: 3,
                    output_tokens: 7
                })
            );
        }
        let mut d = StreamingDecoder::new();
        let mut events = Vec::new();
        for byte in wire {
            d.feed(&[byte], |e| events.push(e)).unwrap();
        }
        d.eof().unwrap();
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn named_stream_rejects_missing_duplicate_mismatch_and_partial_frames() {
        for wire in [
            b"data: {\"type\":\"ping\"}\n\n".as_slice(),
            b"event: ping\nevent: ping\ndata: {\"type\":\"ping\"}\n\n",
            b"event: ping\ndata: {\"type\":\"message_stop\"}\n\n",
            b"event: ping\n\n",
            b"event: \xff\ndata: {}\n\n",
        ] {
            let mut d = StreamingDecoder::new();
            assert_eq!(
                d.feed(wire, |_| panic!("unexpected emission")),
                Err(Error::InvalidEvent)
            );
            assert_eq!(d.state(), State::Failed);
        }
        let mut d = StreamingDecoder::new();
        d.feed(b"event: ping\ndata: {\"type\":\"ping\"}", |_| {
            panic!("partial frame")
        })
        .unwrap();
        assert_eq!(d.eof(), Err(Error::Incomplete));
        assert!(d.framer.buffers_empty());
    }

    #[test]
    fn named_stream_bounds_cancellation_and_trailing_records() {
        let mut d = StreamingDecoder::new();
        assert_eq!(
            d.feed(&vec![b'x'; crate::MAX_LINE_BYTES + 1], |_| panic!()),
            Err(Error::Limit)
        );
        let mut d = StreamingDecoder::new();
        let mut large = b"event: ping\n".to_vec();
        for _ in 0..5 {
            large.extend_from_slice(b"data: ");
            large.extend(std::iter::repeat_n(b'x', crate::MAX_LINE_BYTES - 6));
            large.push(b'\n');
        }
        assert_eq!(d.feed(&large, |_| panic!()), Err(Error::Limit));
        let mut d = StreamingDecoder::new();
        d.feed(b"event: ping\ndata: {", |_| panic!()).unwrap();
        d.cancel();
        assert!(d.framer.buffers_empty());
        assert_eq!(d.eof(), Err(Error::Closed));
        assert_eq!(d.feed(b"}\n\n", |_| panic!()), Err(Error::Closed));
        let mut d = StreamingDecoder::new();
        let mut wire = named_wire_fixture();
        wire.extend_from_slice(b"event: ping\ndata: {\"type\":\"ping\"}\n\n");
        let mut events = Vec::new();
        assert_eq!(d.feed(&wire, |e| events.push(e)), Err(Error::TrailingData));
        assert_eq!(events.len(), 2);
        assert_eq!(d.verified_usage(), None);
        assert_eq!(d.eof(), Err(Error::Closed));
    }

    #[test]
    fn unknown_blocks_and_overlong_events_refused() {
        let mut d = Decoder::new();
        start(&mut d);
        assert_eq!(
            send(
                &mut d,
                "content_block_start",
                json!({"index":0,"content_block":{"type":"tool_use","input":{"secret":"kept private"}}})
            ),
            Err(Error::Unsupported)
        );
        let mut d = Decoder::new();
        assert_eq!(
            d.accept("ping", &vec![b'x'; MAX_EVENT_BYTES + 1]),
            Err(Error::Limit)
        );
    }
}

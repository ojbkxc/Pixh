//! Explicit opt-in parsing of one OpenAI-compatible project-read tool request.
//! No registry or native dispatch API uses this decoder yet. Parsing bytes
//! does not prove provider origin, human approval, grant ownership or a
//! durable run. Never execute a local operation from this type alone.
use super::{DecodeError, Decoder, State, dispatch, dispatch_value};
use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use std::{cell::Cell, fmt};

pub const MAX_TOOL_RESPONSE_BYTES: usize = 512 * 1024;
pub const MAX_TOOL_EVENTS: usize = 128;
pub const MAX_TOOL_ARGUMENT_BYTES: usize = 8192;
pub const MAX_TOOL_PATH_BYTES: usize = 2048;
pub const MAX_TOOL_PATH_COMPONENTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Framing(DecodeError),
    InvalidJson,
    DuplicateJsonMember,
    InvalidChoice,
    InvalidDelta,
    InvalidTool,
    DuplicateIdentity,
    InvalidArguments,
    Bound,
    UnexpectedFinish,
    Incomplete,
    Closed,
}
impl From<DecodeError> for Error {
    fn from(value: DecodeError) -> Self {
        Self::Framing(value)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ListDirectory,
    ReadText,
}
impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::ListDirectory => "pixh_project_list",
            Self::ReadText => "pixh_project_read_text",
        }
    }
    fn parse(name: &str) -> Result<Self, Error> {
        match name {
            "pixh_project_list" => Ok(Self::ListDirectory),
            "pixh_project_read_text" => Ok(Self::ReadText),
            _ => Err(Error::InvalidTool),
        }
    }
}

/// Result of parsing a supplied stream only. Not a CompletionEvidence,
/// provider-origin receipt, IPC token, or permission to touch the filesystem.
/// The full untrusted tool request is not Debug, Clone or Serialize.
pub struct ParsedCall {
    id: String,
    tool: Tool,
    components: Vec<String>,
    request_sha256: [u8; 32],
}
impl ParsedCall {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn tool(&self) -> Tool {
        self.tool
    }
    pub fn components(&self) -> &[String] {
        &self.components
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
}

// serde_json::Value's usual object parser can collapse duplicate members.
// The opt-in path builds a Value with a strict recursive visitor FIRST.
// The flag reports the duplicate class without inspecting/logging raw errors.
#[derive(Clone, Copy)]
struct Strict<'a>(&'a Cell<bool>);
impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        de.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value without duplicate object members")
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(Number::from(v)))
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(Number::from(v)))
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("nonfinite number"))
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(item) = seq.next_element_seed(self)? {
            out.push(item);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                self.0.set(true);
                return Err(A::Error::custom("duplicate member"));
            }
            out.insert(key, map.next_value_seed(self)?);
        }
        Ok(Value::Object(out))
    }
}
fn strict_json(data: &[u8]) -> Result<Value, Error> {
    let duplicate = Cell::new(false);
    let mut de = serde_json::Deserializer::from_slice(data);
    let value = Strict(&duplicate).deserialize(&mut de).map_err(|_| {
        if duplicate.get() {
            Error::DuplicateJsonMember
        } else {
            Error::InvalidJson
        }
    })?;
    de.end().map_err(|_| Error::InvalidJson)?;
    Ok(value)
}

fn optional_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, Error> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        _ => Err(Error::InvalidDelta),
    }
}
fn only_keys(object: &Map<String, Value>, allowed: &[&str]) -> bool {
    object.keys().all(|key| allowed.contains(&key.as_str()))
}
fn opaque_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

// Structural relative-path admission only, NOT proof of a selected grant,
// filesystem safety or a content classification. The actual ProjectGrant
// must separately validate all components and contained handle identities.
fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value.trim() == value
        && !value.starts_with('.')
        && !value.ends_with(['.', ' '])
        && !value.chars().any(|ch| {
            ch.is_control()
                || matches!(ch,
            '/'|'\\'|':'|'*'|'?'|'<'|'>'|'|'|'"'|
            '\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
        })
}
fn parse_components(tool: Tool, args: &str) -> Result<Vec<String>, Error> {
    let value = strict_json(args.as_bytes()).map_err(|e| match e {
        Error::DuplicateJsonMember => e,
        _ => Error::InvalidArguments,
    })?;
    let object = value.as_object().ok_or(Error::InvalidArguments)?;
    if object.len() != 1 {
        return Err(Error::InvalidArguments);
    }
    let values = object
        .get("components")
        .and_then(Value::as_array)
        .ok_or(Error::InvalidArguments)?;
    if values.len() > MAX_TOOL_PATH_COMPONENTS || (values.is_empty() && tool == Tool::ReadText) {
        return Err(Error::InvalidArguments);
    }
    let mut total = 0usize;
    let mut components = Vec::with_capacity(values.len());
    for v in values {
        let component = v
            .as_str()
            .filter(|v| valid_component(v))
            .ok_or(Error::InvalidArguments)?;
        total = total
            .checked_add(component.len() + usize::from(!components.is_empty()))
            .ok_or(Error::Bound)?;
        if total > MAX_TOOL_PATH_BYTES {
            return Err(Error::Bound);
        }
        components.push(component.to_owned());
    }
    Ok(components)
}

#[derive(Default)]
struct Collector {
    id: Option<String>,
    kind_seen: bool,
    tool: Option<Tool>,
    arguments: String,
    arguments_seen: bool,
    role_seen: bool,
    events: usize,
    finished: bool,
    validated: Option<Vec<String>>,
}
impl Collector {
    fn accept(&mut self, value: &Value) -> Result<(), Error> {
        self.events = self.events.checked_add(1).ok_or(Error::Bound)?;
        if self.events > MAX_TOOL_EVENTS {
            return Err(Error::Bound);
        }
        let object = value.as_object().ok_or(Error::InvalidChoice)?;
        let choices = object
            .get("choices")
            .and_then(Value::as_array)
            .ok_or(Error::InvalidChoice)?;
        if choices.is_empty() {
            // Existing shared decoder validates singleton usage accounting.
            // No extra assistant choice is admitted by this profile.
            return Ok(());
        }
        if choices.len() != 1 || self.finished {
            return Err(Error::InvalidChoice);
        }
        let choice = choices[0].as_object().ok_or(Error::InvalidChoice)?;
        if choice.get("index").and_then(Value::as_u64) != Some(0) {
            return Err(Error::InvalidChoice);
        }
        let delta = choice
            .get("delta")
            .and_then(Value::as_object)
            .ok_or(Error::InvalidDelta)?;
        if !only_keys(
            delta,
            &[
                "role",
                "content",
                "tool_calls",
                "refusal",
                "reasoning_content",
                "reasoning",
                "audio",
                "function_call",
            ],
        ) {
            return Err(Error::InvalidDelta);
        }
        if let Some(role) = optional_string(delta, "role")? {
            if role != "assistant" || self.role_seen {
                return Err(Error::InvalidDelta);
            }
            self.role_seen = true;
        }
        // Empty content is a common wire placeholder. Any real content or
        // refusal is not this deliberately single-tool-only profile.
        if optional_string(delta, "content")?.is_some_and(|x| !x.is_empty())
            || optional_string(delta, "refusal")?.is_some_and(|x| !x.is_empty())
            || ["audio", "function_call"]
                .iter()
                .any(|key| delta.get(*key).is_some_and(|v| !v.is_null()))
        {
            return Err(Error::InvalidDelta);
        }
        if let Some(calls) = delta.get("tool_calls").filter(|v| !v.is_null()) {
            let calls = calls.as_array().ok_or(Error::InvalidTool)?;
            if calls.len() != 1 {
                return Err(Error::InvalidTool);
            }
            self.accept_call(&calls[0])?;
        }
        if let Some(reason) = optional_string(choice, "finish_reason")? {
            if reason != "tool_calls" {
                return Err(Error::UnexpectedFinish);
            }
            // Finish is not yet evidence: require complete fields, valid
            // complete arguments, explicit [DONE], and then actual caller EOF.
            self.validated = Some(self.validate_complete()?);
            self.finished = true;
        }
        Ok(())
    }
    fn accept_call(&mut self, value: &Value) -> Result<(), Error> {
        let call = value.as_object().ok_or(Error::InvalidTool)?;
        if !only_keys(call, &["index", "id", "type", "function"])
            || call.get("index").and_then(Value::as_u64) != Some(0)
        {
            return Err(Error::InvalidTool);
        }
        let mut contributed = false;
        if let Some(id) = optional_string(call, "id")? {
            if self.id.is_some() {
                return Err(Error::DuplicateIdentity);
            }
            if !opaque_id(id) {
                return Err(Error::InvalidTool);
            }
            self.id = Some(id.to_owned());
            contributed = true;
        }
        if let Some(kind) = optional_string(call, "type")? {
            if self.kind_seen {
                return Err(Error::DuplicateIdentity);
            }
            if kind != "function" {
                return Err(Error::InvalidTool);
            }
            self.kind_seen = true;
            contributed = true;
        }
        if let Some(function) = call.get("function").filter(|v| !v.is_null()) {
            let function = function.as_object().ok_or(Error::InvalidTool)?;
            if !only_keys(function, &["name", "arguments"]) {
                return Err(Error::InvalidTool);
            }
            if let Some(name) = optional_string(function, "name")? {
                if self.tool.is_some() {
                    return Err(Error::DuplicateIdentity);
                }
                self.tool = Some(Tool::parse(name)?);
                contributed = true;
            }
            if let Some(fragment) = optional_string(function, "arguments")? {
                if fragment.len() > MAX_TOOL_ARGUMENT_BYTES.saturating_sub(self.arguments.len()) {
                    return Err(Error::Bound);
                }
                if fragment.contains('\0') {
                    return Err(Error::InvalidArguments);
                }
                self.arguments.push_str(fragment);
                self.arguments_seen = true;
                contributed = true;
            }
        }
        if !contributed {
            return Err(Error::InvalidTool);
        }
        Ok(())
    }
    fn validate_complete(&self) -> Result<Vec<String>, Error> {
        if self.id.is_none() || !self.kind_seen || !self.arguments_seen {
            return Err(Error::Incomplete);
        }
        parse_components(self.tool.ok_or(Error::Incomplete)?, &self.arguments)
    }
    fn finish(self) -> Result<ParsedCall, Error> {
        if !self.finished {
            return Err(Error::Incomplete);
        }
        let components = self.validated.ok_or(Error::Incomplete)?;
        let id = self.id.ok_or(Error::Incomplete)?;
        let tool = self.tool.ok_or(Error::Incomplete)?;
        // Bound exact assembled wire fields (including argument whitespace),
        // domain-separated from model/request/approval digests. No raw body
        // is exposed in logs or serialized by this parser.
        let mut digest = Sha256::new();
        digest.update(b"PIXH/project-tool-call-wire/v1\0");
        for part in [
            id.as_bytes(),
            b"function".as_slice(),
            tool.name().as_bytes(),
            self.arguments.as_bytes(),
        ] {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part);
        }
        Ok(ParsedCall {
            id,
            tool,
            components,
            request_sha256: digest.finalize().into(),
        })
    }
}

/// Uses the existing SSE framer and common OpenAI response validation.
/// Does not modify the default Decoder or emit raw partial tool bytes.
/// A caller must feed every transport byte and only call finish after EOF.
/// Future real registry execution must bind the private parsed result to its
/// authenticated prepared request/registry and clean HTTP completion.
pub struct ProjectToolDecoder {
    common: Decoder,
    collector: Collector,
    bytes: usize,
}
impl Default for ProjectToolDecoder {
    fn default() -> Self {
        Self {
            common: Decoder::new(),
            collector: Collector::default(),
            bytes: 0,
        }
    }
}
impl ProjectToolDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if matches!(self.common.state, State::Cancelled | State::Failed) {
            return Err(Error::Closed);
        }
        let Some(total) = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_TOOL_RESPONSE_BYTES)
        else {
            self.fail();
            return Err(Error::Bound);
        };
        self.bytes = total;
        let Decoder {
            state,
            framer,
            choices,
            usage_seen,
            response_id,
            model,
        } = &mut self.common;
        let collector = &mut self.collector;
        let result = framer.feed(bytes, *state == State::Completed, |_, data| {
            let mut ignore = |_| {};
            if data == b"[DONE]" {
                if !collector.finished {
                    return Err(Error::Incomplete);
                }
                return dispatch(
                    data,
                    state,
                    choices,
                    usage_seen,
                    response_id,
                    model,
                    &mut ignore,
                )
                .map_err(Error::from);
            }
            let value = strict_json(data)?;
            collector.accept(&value)?;
            dispatch_value(&value, choices, usage_seen, response_id, model, &mut ignore)
                .map_err(Error::from)
        });
        if result.is_err() {
            self.fail();
        }
        result
    }
    fn fail(&mut self) {
        self.common.state = State::Failed;
        self.common.framer.clear();
        self.collector = Collector::default();
    }
    pub fn cancel(&mut self) {
        if self.common.state == State::Active || self.common.state == State::Completed {
            self.common.state = State::Cancelled;
            self.common.framer.clear();
            self.collector = Collector::default();
        }
    }
    pub(crate) fn check_eof(&mut self) -> Result<(), Error> {
        if self.common.state != State::Completed {
            let error = if self.common.state == State::Active {
                Error::Incomplete
            } else {
                Error::Closed
            };
            self.fail();
            return Err(error);
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<ParsedCall, Error> {
        self.check_eof()?;
        self.collector.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{
        Cancellation, Delivery, Endpoint, FailureKind,
        tests::{headers, normal_transport, read_request, serve},
    };
    use serde_json::json;
    use std::{io::Write, net::TcpListener};

    fn delta(value: Value) -> Value {
        json!({"id":"fixture-response","model":"fixture","choices":[{"index":0,"delta":value}]})
    }
    fn first(name: &str, id: &str, args: &str) -> Value {
        delta(
            json!({"role":"assistant","content":"","tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":args}}]}),
        )
    }
    fn arguments(part: &str) -> Value {
        delta(json!({"tool_calls":[{"index":0,"function":{"arguments":part}}]}))
    }
    fn finish(reason: &str) -> Value {
        json!({"choices":[{"index":0,"delta":{},"finish_reason":reason}]})
    }
    fn wire(records: &[Value], done: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for record in records {
            out.extend_from_slice(format!("data: {record}\r\n\r\n").as_bytes());
        }
        if done {
            out.extend_from_slice(b"data: [DONE]\n\n");
        }
        out
    }
    fn valid() -> Vec<u8> {
        wire(
            &[
                first(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\"docs\",",
                ),
                arguments("\"说明.md\"]}"),
                finish("tool_calls"),
                json!({"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}}),
            ],
            true,
        )
    }
    fn decode(bytes: &[u8]) -> Result<ParsedCall, Error> {
        let mut decoder = ProjectToolDecoder::new();
        decoder.feed(bytes)?;
        decoder.finish()
    }
    fn refused(bytes: &[u8], expected: Error) {
        assert_eq!(decode(bytes).err(), Some(expected));
    }

    #[test]
    fn every_byte_partition_preserves_exact_tool_request_and_hash() {
        let wire = valid();
        let expected = decode(&wire).unwrap();
        assert_eq!(expected.id(), "call_1");
        assert_eq!(expected.tool(), Tool::ReadText);
        assert_eq!(expected.components(), ["docs", "说明.md"]);
        for split in 0..=wire.len() {
            let mut decoder = ProjectToolDecoder::new();
            decoder.feed(&wire[..split]).unwrap();
            decoder.feed(&wire[split..]).unwrap();
            let call = decoder.finish().unwrap();
            assert_eq!(call.id(), expected.id());
            assert_eq!(call.tool(), expected.tool());
            assert_eq!(call.components(), expected.components());
            assert_eq!(call.request_sha256(), expected.request_sha256());
        }
        let list = decode(&wire_for(
            "pixh_project_list",
            "call_list",
            "{\"components\":[]}",
        ))
        .unwrap();
        assert_eq!(list.tool(), Tool::ListDirectory);
        assert!(list.components().is_empty());
        let changed = decode(&wire_for(
            "pixh_project_read_text",
            "call_1",
            "{ \"components\": [\"docs\",\"说明.md\"] }",
        ))
        .unwrap();
        assert_eq!(changed.components(), expected.components());
        assert_ne!(changed.request_sha256(), expected.request_sha256());
    }
    fn wire_for(name: &str, id: &str, args: &str) -> Vec<u8> {
        wire(&[first(name, id, args), finish("tool_calls")], true)
    }

    #[test]
    fn rejects_non_tool_mixed_duplicate_malformed_unbounded_and_incomplete() {
        let happy = first(
            "pixh_project_read_text",
            "call_1",
            "{\"components\":[\"one.txt\"]}",
        );
        let invalid = [
            (
                wire_for("shell", "call_1", "{\"components\":[\"one.txt\"]}"),
                Error::InvalidTool,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call 1",
                    "{\"components\":[\"one.txt\"]}",
                ),
                Error::InvalidTool,
            ),
            (
                wire_for("pixh_project_read_text", "call_1", "{\"components\":[]}"),
                Error::InvalidArguments,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\"../escape\"]}",
                ),
                Error::InvalidArguments,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\"/tmp\"]}",
                ),
                Error::InvalidArguments,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\"C:evil\"]}",
                ),
                Error::InvalidArguments,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\".env\"]}",
                ),
                Error::InvalidArguments,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\"file\"],\"command\":\"read\"}",
                ),
                Error::InvalidArguments,
            ),
            (
                wire_for(
                    "pixh_project_read_text",
                    "call_1",
                    "{\"components\":[\"file\"],\"components\":[\"other\"]}",
                ),
                Error::DuplicateJsonMember,
            ),
            (
                wire_for("pixh_project_read_text", "call_1", "{\"components\":["),
                Error::InvalidArguments,
            ),
            (
                wire(
                    &[
                        happy.clone(),
                        delta(
                            json!({"tool_calls":[{"index":0,"id":"call_1","function":{"arguments":""}}]}),
                        ),
                        finish("tool_calls"),
                    ],
                    true,
                ),
                Error::DuplicateIdentity,
            ),
            (
                wire(
                    &[
                        happy.clone(),
                        delta(
                            json!({"tool_calls":[{"index":0,"function":{"name":"pixh_project_read_text","arguments":""}}]}),
                        ),
                        finish("tool_calls"),
                    ],
                    true,
                ),
                Error::DuplicateIdentity,
            ),
            (
                wire(
                    &[
                        happy.clone(),
                        delta(json!({"content":"not a tool-only request"})),
                        finish("tool_calls"),
                    ],
                    true,
                ),
                Error::InvalidDelta,
            ),
            (
                wire(
                    &[
                        happy.clone(),
                        delta(json!({"refusal":"declined"})),
                        finish("tool_calls"),
                    ],
                    true,
                ),
                Error::InvalidDelta,
            ),
            (
                wire(
                    &[delta(json!({"tool_calls":[{"index":0},{"index":1}]}))],
                    true,
                ),
                Error::InvalidTool,
            ),
            (
                wire(
                    &[delta(
                        json!({"tool_calls":[{"index":1,"id":"call_1","type":"function","function":{"name":"pixh_project_read_text","arguments":"{}"}}]}),
                    )],
                    true,
                ),
                Error::InvalidTool,
            ),
            (
                wire(&[json!({"choices":[{"index":1,"delta":{}}]})], true),
                Error::InvalidChoice,
            ),
            (
                wire(&[happy.clone(), finish("stop")], true),
                Error::UnexpectedFinish,
            ),
            (
                wire(&[happy.clone(), finish("length")], true),
                Error::UnexpectedFinish,
            ),
            (
                wire(&[happy.clone(), finish("tool_calls")], false),
                Error::Incomplete,
            ),
            (wire(std::slice::from_ref(&happy), true), Error::Incomplete),
            (
                wire(
                    &[
                        delta(
                            json!({"tool_calls":[{"index":0,"function":{"arguments":"{\"components\":[]}"}}]}),
                        ),
                        finish("tool_calls"),
                    ],
                    true,
                ),
                Error::Incomplete,
            ),
            (
                wire(
                    &[
                        happy.clone(),
                        arguments(&"x".repeat(MAX_TOOL_ARGUMENT_BYTES)),
                        finish("tool_calls"),
                    ],
                    true,
                ),
                Error::Bound,
            ),
        ];
        for (bytes, error) in invalid {
            refused(&bytes, error);
        }
        refused(b"data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"id\":\"b\"}]}}]}\n\n",Error::DuplicateJsonMember);
        refused(b"data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{}\",\"arguments\":\"{ }\"}}]}}]}\n\n",Error::DuplicateJsonMember);
        let mut trailing = valid();
        trailing.extend_from_slice(b"not whitespace");
        refused(&trailing, Error::Framing(DecodeError::TrailingData));
        refused(&vec![b' '; MAX_TOOL_RESPONSE_BYTES + 1], Error::Bound);
        let many = vec![delta(json!({})); MAX_TOOL_EVENTS + 1];
        refused(&wire(&many, false), Error::Bound);
    }

    #[test]
    fn cancellation_and_failed_feed_never_publish_a_partial_call() {
        let wire = valid();
        let mut decoder = ProjectToolDecoder::new();
        decoder.feed(&wire[..wire.len() / 2]).unwrap();
        decoder.cancel();
        assert_eq!(decoder.feed(&wire[wire.len() / 2..]), Err(Error::Closed));
        assert_eq!(decoder.finish().err(), Some(Error::Closed));
        let mut decoder = ProjectToolDecoder::new();
        decoder.feed(&wire).unwrap();
        decoder.cancel();
        assert_eq!(decoder.finish().err(), Some(Error::Closed));
        let mut decoder = ProjectToolDecoder::new();
        assert_eq!(decoder.feed(b"data: broken\n\n"), Err(Error::InvalidJson));
        assert_eq!(decoder.feed(&wire), Err(Error::Closed));
        assert_eq!(decoder.finish().err(), Some(Error::Closed));
    }

    #[test]
    fn ordinary_decoder_keeps_index_only_and_no_tool_arguments() {
        let mut decoder = Decoder::new();
        let mut events = Vec::new();
        decoder.feed(&valid(), |event| events.push(event)).unwrap();
        decoder.eof().unwrap();
        assert!(
            events
                .iter()
                .any(|event| matches!(event,super::super::Event::Delta(delta)
            if delta.tools.as_slice()==[super::super::ToolCallDelta{index:0}]))
        );
        assert!(events.iter().any(|event| matches!(
            event,
            super::super::Event::Finish {
                reason: super::super::FinishReason::ToolCalls,
                ..
            }
        )));
        // Actual legacy registry::execute still refuses these existing index-
        // only events; this feature adds no default content or dispatch path.
    }

    #[tokio::test]
    async fn actual_anonymous_loopback_one_post_and_clean_tool_response() {
        let body = valid();
        let (endpoint, server) = serve(move |mut socket| {
            let (header, request) = read_request(&mut socket);
            assert!(header.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(!header.to_ascii_lowercase().contains("authorization:"));
            assert_eq!(request["model"], "fixture");
            assert_eq!(request["parallel_tool_calls"], false);
            assert_eq!(request["tools"][0]["function"]["name"], "pixh_project_list");
            assert_eq!(
                request["tools"][1]["function"]["name"],
                "pixh_project_read_text"
            );
            assert_eq!(
                request["messages"][0]["content"],
                "Fixed synthetic project tool request"
            );
            headers(&mut socket, "text/event-stream", body.len());
            for chunk in body.chunks(3) {
                socket.write_all(chunk).unwrap();
            }
        });
        let actual = normal_transport()
            .stream_project_tool_fixture(&endpoint, &Cancellation::new())
            .await
            .unwrap();
        assert_eq!(actual.tool(), Tool::ReadText);
        assert_eq!(actual.components(), ["docs", "说明.md"]);
        assert_eq!(
            actual.request_sha256(),
            decode(&valid()).unwrap().request_sha256()
        );
        server.join().unwrap();
    }

    #[tokio::test]
    async fn actual_loopback_rejects_missing_done_and_incomplete_http_body() {
        let without_done = wire(
            &[
                first("pixh_project_list", "call_2", "{\"components\":[]}"),
                finish("tool_calls"),
            ],
            false,
        );
        let (endpoint, server) = serve(move |mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", without_done.len());
            socket.write_all(&without_done).unwrap();
        });
        let error = normal_transport()
            .stream_project_tool_fixture(&endpoint, &Cancellation::new())
            .await
            .err()
            .unwrap();
        assert_eq!(
            error.kind,
            FailureKind::ProjectToolDecode(Error::Incomplete)
        );
        assert_eq!(error.delivery, Delivery::MayHaveReachedProvider);
        server.join().unwrap();

        let body = valid();
        let (endpoint, server) = serve(move |mut socket| {
            let _ = read_request(&mut socket);
            headers(&mut socket, "text/event-stream", body.len() + 8);
            socket.write_all(&body).unwrap();
        });
        let error = normal_transport()
            .stream_project_tool_fixture(&endpoint, &Cancellation::new())
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind, FailureKind::Transport);
        assert_eq!(error.delivery, Delivery::MayHaveReachedProvider);
        server.join().unwrap();
    }

    #[tokio::test]
    async fn actual_pre_cancelled_fixture_never_posts() {
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        listen.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::loopback_http(&format!(
            "http://{}/v1/chat/completions",
            listen.local_addr().unwrap()
        ))
        .unwrap();
        let cancellation = Cancellation::new();
        cancellation.cancel();
        let error = normal_transport()
            .stream_project_tool_fixture(&endpoint, &cancellation)
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind, FailureKind::Cancelled);
        assert_eq!(error.delivery, Delivery::NotAttempted);
        assert!(
            matches!(listen.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock)
        );
    }
}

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
    InvalidRequest,
    InvalidOutput,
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
    arguments: String,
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

    /// Exact bounded original function.arguments string for an authenticated
    /// owner to bind and later construct an exact continuation. This is
    /// untrusted provider content, not an approval or safe-to-disclose fact.
    pub fn raw_arguments(&self) -> &str {
        &self.arguments
    }

    /// Pure structural replay validator. This cannot prove provider origin,
    /// grant ownership or native approval; no network or tool effect.
    pub fn from_complete_fields(id: String, name: &str, arguments: String) -> Result<Self, Error> {
        if !opaque_id(&id) {
            return Err(Error::InvalidTool);
        }
        if arguments.len() > MAX_TOOL_ARGUMENT_BYTES {
            return Err(Error::Bound);
        }
        let tool = Tool::parse(name)?;
        let components = parse_components(tool, &arguments)?;
        Ok(Self::from_validated(id, tool, arguments, components))
    }

    fn from_validated(id: String, tool: Tool, arguments: String, components: Vec<String>) -> Self {
        // Identical domain-separated exact assembled field digest for
        // streaming and complete replay; arguments whitespace is retained.
        let mut digest = Sha256::new();
        digest.update(b"PIXH/project-tool-call-wire/v1\0");
        for part in [
            id.as_bytes(),
            b"function".as_slice(),
            tool.name().as_bytes(),
            arguments.as_bytes(),
        ] {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part);
        }
        Self {
            id,
            tool,
            components,
            arguments,
            request_sha256: digest.finalize().into(),
        }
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
pub fn valid_relative_component(value: &str) -> bool {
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
            .filter(|v| valid_relative_component(v))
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
        Ok(ParsedCall::from_validated(
            id,
            tool,
            self.arguments,
            components,
        ))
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

/// Bound of a single encoded tool result that may later be reviewed for
/// provider disclosure. Actual origin and tool-specific body validation
/// belong to the native broker, not this pure wire constructor.
pub const MAX_PROJECT_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

// Typed immutable request bytes only; not PreparedExecution and no registry,
// credential, endpoint, transport or native approval. Keep raw values out of
// Debug/Serialize. A future actual registry must consume a move-only native
// consent challenge and bind these exact bytes before dispatch.
pub struct InitialProjectRequest {
    request: Value,
    request_sha256: [u8; 32],
    context_sha256: [u8; 32],
    message_count: usize,
    content_bytes: usize,
}
impl InitialProjectRequest {
    /// Existing approved native text context shape plus exactly two fixed
    /// tools. No caller-supplied tool definitions, tool choice or extra keys.
    pub fn prepare(text_request: Value, context_sha256: [u8; 32]) -> Result<Self, Error> {
        use crate::registry::{ModelId, execution::consent_content_scope};
        let (message_count, content_bytes) =
            consent_content_scope(&text_request).map_err(|_| Error::InvalidRequest)?;
        let model = text_request
            .get("model")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidRequest)?;
        ModelId::new(model).map_err(|_| Error::InvalidRequest)?;
        if text_request.get("stream").and_then(Value::as_bool) != Some(true)
            || text_request.get("n").and_then(Value::as_u64) != Some(1)
            || context_sha256 == [0; 32]
            || message_count > 1022
        {
            return Err(Error::InvalidRequest);
        }
        let mut request = text_request;
        let object = request.as_object_mut().ok_or(Error::InvalidRequest)?;
        object.insert("tools".into(), fixed_tools());
        object.insert("parallel_tool_calls".into(), Value::Bool(false));
        object.insert("tool_choice".into(), Value::String("auto".into()));
        let request_sha256 = wire_request_sha256(&request)?;
        Ok(Self {
            request,
            request_sha256,
            context_sha256,
            message_count,
            content_bytes,
        })
    }
    pub fn request(&self) -> &Value {
        &self.request
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.context_sha256
    }
    pub fn message_count(&self) -> usize {
        self.message_count
    }
    pub fn content_bytes(&self) -> usize {
        self.content_bytes
    }
}

fn fixed_tools() -> Value {
    Value::Array([Tool::ListDirectory,Tool::ReadText].into_iter().map(|tool|{
        let schema=serde_json::json!({"type":"object","properties":{
            "components":{"type":"array","items":{"type":"string","maxLength":255},
                "minItems":usize::from(tool==Tool::ReadText),"maxItems":MAX_TOOL_PATH_COMPONENTS}
        },"required":["components"],"additionalProperties":false});
        serde_json::json!({"type":"function","function":{"name":tool.name(),"parameters":schema}})
    }).collect())
}
fn wire_request_sha256(request: &Value) -> Result<[u8; 32], Error> {
    let bytes = crate::transport::request_bytes(request).map_err(|_| Error::Bound)?;
    Ok(Sha256::digest(bytes).into())
}

pub struct ContinuationPreparation {
    request: Value,
    initial_request_sha256: [u8; 32],
    call_sha256: [u8; 32],
    output_sha256: [u8; 32],
    request_sha256: [u8; 32],
    context_sha256: [u8; 32],
}
/// Deterministic historical context binding only. A matching digest does
/// not prove the exact continuation wire bytes, actual IO or native consent.
pub fn continuation_context_digest(
    initial_context_sha256: [u8; 32],
    initial_request_sha256: [u8; 32],
    call_sha256: [u8; 32],
    output_sha256: [u8; 32],
) -> [u8; 32] {
    let mut context = Sha256::new();
    context.update(b"PIXH/project-tool-continuation-context/v1\0");
    context.update(initial_context_sha256);
    context.update(initial_request_sha256);
    context.update(call_sha256);
    context.update(output_sha256);
    context.finalize().into()
}

impl ContinuationPreparation {
    /// Pure wire construction from exact previous text/context and actual
    /// parsed call shape. The output digest must match exact bounded canonical
    /// JSON bytes; this does not prove output provenance or consent. No
    /// request is executed and the caller cannot configure another tool round.
    pub fn prepare(
        initial: &InitialProjectRequest,
        call: &ParsedCall,
        output: &[u8],
        expected_output_sha256: [u8; 32],
    ) -> Result<Self, Error> {
        if output.is_empty()
            || output.len() > MAX_PROJECT_TOOL_OUTPUT_BYTES
            || expected_output_sha256 == [0; 32]
            || <[u8; 32]>::from(Sha256::digest(output)) != expected_output_sha256
        {
            return Err(Error::InvalidOutput);
        }
        // Do not add lossy or non-canonical content to the continuation.
        // The broker separately validates exact tool-specific output shape.
        let parsed = strict_json(output).map_err(|_| Error::InvalidOutput)?;
        if !parsed.is_object()
            || serde_json::to_vec(&parsed).map_err(|_| Error::InvalidOutput)? != output
        {
            return Err(Error::InvalidOutput);
        }
        let body = std::str::from_utf8(output).map_err(|_| Error::InvalidOutput)?;
        let total = initial
            .content_bytes
            .checked_add(call.raw_arguments().len())
            .and_then(|n| n.checked_add(body.len()))
            .ok_or(Error::Bound)?;
        if total > 1024 * 1024 {
            return Err(Error::Bound);
        }
        let mut request = initial.request.clone();
        let object = request.as_object_mut().ok_or(Error::InvalidRequest)?;
        let messages = object
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .ok_or(Error::InvalidRequest)?;
        messages.push(serde_json::json!({"role":"assistant","content":null,"tool_calls":[{
            "id":call.id(),"type":"function","function":{"name":call.tool().name(),"arguments":call.raw_arguments()}
        }]}));
        messages.push(serde_json::json!({"role":"tool","tool_call_id":call.id(),"content":body}));
        // Preserve the exact advertised definitions for protocol compatibility,
        // but explicitly prohibit another call; a future text collector must
        // still reject any tool response, even if the provider ignores this.
        object.insert("tool_choice".into(), Value::String("none".into()));
        let request_sha256 = wire_request_sha256(&request)?;
        let context_sha256 = continuation_context_digest(
            initial.context_sha256,
            initial.request_sha256,
            call.request_sha256(),
            expected_output_sha256,
        );
        Ok(Self {
            request,
            initial_request_sha256: initial.request_sha256,
            call_sha256: call.request_sha256(),
            output_sha256: expected_output_sha256,
            request_sha256,
            context_sha256,
        })
    }
    pub fn request(&self) -> &Value {
        &self.request
    }
    pub fn initial_request_sha256(&self) -> [u8; 32] {
        self.initial_request_sha256
    }
    pub fn call_sha256(&self) -> [u8; 32] {
        self.call_sha256
    }
    pub fn output_sha256(&self) -> [u8; 32] {
        self.output_sha256
    }
    pub fn request_sha256(&self) -> [u8; 32] {
        self.request_sha256
    }
    pub fn context_sha256(&self) -> [u8; 32] {
        self.context_sha256
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn continuation_context_digest_retains_exact_domain_and_each_historical_input() {
        let expected = [
            0xbc, 0x53, 0x43, 0xab, 0x95, 0xfe, 0x78, 0x45, 0x93, 0x8a, 0x3e, 0xb3, 0x04, 0xa5,
            0xe7, 0x68, 0xa2, 0x0b, 0x84, 0x01, 0x20, 0x82, 0x10, 0xfb, 0xcf, 0x97, 0x68, 0x90,
            0x84, 0x29, 0x90, 0x95,
        ];
        assert_eq!(
            super::continuation_context_digest([1; 32], [2; 32], [3; 32], [4; 32]),
            expected
        );
        for changed in 0..4 {
            let mut parts = [[1; 32], [2; 32], [3; 32], [4; 32]];
            parts[changed][0] ^= 1;
            assert_ne!(
                super::continuation_context_digest(parts[0], parts[1], parts[2], parts[3]),
                expected
            );
        }
    }

    #[test]
    fn pure_project_initial_and_exact_continuation_preserve_original_wire_fields() {
        use serde_json::json;
        let text = json!({"model":"fixture","stream":true,"n":1,"messages":[
            {"role":"user","content":"fixed synthetic task"}
        ]});
        let initial = InitialProjectRequest::prepare(text.clone(), [9; 32]).unwrap();
        assert_eq!(initial.message_count(), 1);
        assert_eq!(initial.content_bytes(), 20);
        assert_eq!(initial.request()["messages"], text["messages"]);
        assert_eq!(initial.request()["tool_choice"], "auto");
        assert_eq!(initial.request()["parallel_tool_calls"], false);
        assert_eq!(initial.request()["tools"].as_array().unwrap().len(), 2);
        assert_eq!(
            initial.request()["tools"][0]["function"]["name"],
            Tool::ListDirectory.name()
        );
        assert_eq!(
            initial.request()["tools"][1]["function"]["name"],
            Tool::ReadText.name()
        );
        assert_eq!(
            initial.request_sha256(),
            wire_request_sha256(initial.request()).unwrap()
        );
        let raw = "{ \"components\": [\"docs\", \"example.txt\"] }";
        let call = ParsedCall::from_complete_fields(
            "call_fixture".into(),
            Tool::ReadText.name(),
            raw.into(),
        )
        .unwrap();
        assert_eq!(call.raw_arguments(), raw);
        assert_eq!(call.components(), ["docs", "example.txt"]);
        let framed = wire_for(Tool::ReadText.name(), "call_fixture", raw);
        let response = decode(&framed).unwrap();
        assert_eq!(response.raw_arguments(), raw);
        assert_eq!(response.request_sha256(), call.request_sha256());

        let output = serde_json::to_vec(&json!({"kind":"text","bytes":5,"text":"hello"})).unwrap();
        let output_sha = Sha256::digest(&output).into();
        let continuation =
            ContinuationPreparation::prepare(&initial, &response, &output, output_sha).unwrap();
        let messages = continuation.request()["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0], text["messages"][0]);
        assert_eq!(
            messages[1],
            json!({"role":"assistant","content":null,"tool_calls":[{
                "id":"call_fixture","type":"function","function":{"name":Tool::ReadText.name(),"arguments":raw}
            }]})
        );
        assert_eq!(
            messages[2],
            json!({"role":"tool","tool_call_id":"call_fixture","content":std::str::from_utf8(&output).unwrap()})
        );
        assert_eq!(continuation.request()["tool_choice"], "none");
        assert_eq!(continuation.request()["tools"], initial.request()["tools"]);
        assert_eq!(
            continuation.initial_request_sha256(),
            initial.request_sha256()
        );
        assert_eq!(continuation.call_sha256(), response.request_sha256());
        assert_eq!(continuation.output_sha256(), output_sha);
        assert_eq!(
            continuation.request_sha256(),
            wire_request_sha256(continuation.request()).unwrap()
        );
        assert_ne!(continuation.request_sha256(), initial.request_sha256());
        assert_ne!(continuation.context_sha256(), initial.context_sha256());
    }

    #[test]
    fn pure_project_preparation_refuses_extra_fields_bad_scope_and_unbound_output() {
        use serde_json::json;
        let text = json!({"model":"fixture","stream":true,"n":1,"messages":[{"role":"user","content":"fixed"}]});
        for (key, value) in [
            ("tools", json!([])),
            ("tool_choice", json!("auto")),
            ("functions", json!(null)),
            ("stream", json!(false)),
            ("n", json!(2)),
            ("model", json!("")),
            (
                "messages",
                json!([{"role":"assistant","content":"wrong final role"}]),
            ),
        ] {
            let mut bad = text.clone();
            bad[key] = value;
            assert!(InitialProjectRequest::prepare(bad, [1; 32]).is_err());
        }
        assert!(InitialProjectRequest::prepare(text.clone(), [0; 32]).is_err());
        let initial = InitialProjectRequest::prepare(text, [1; 32]).unwrap();
        assert!(
            ParsedCall::from_complete_fields("call".into(), "shell", "{\"components\":[]}".into())
                .is_err()
        );
        assert!(
            ParsedCall::from_complete_fields("call".into(), Tool::ReadText.name(), "{}".into())
                .is_err()
        );
        assert!(
            ParsedCall::from_complete_fields(
                "call".into(),
                Tool::ListDirectory.name(),
                "x".repeat(MAX_TOOL_ARGUMENT_BYTES + 1)
            )
            .is_err()
        );
        let call = ParsedCall::from_complete_fields(
            "call".into(),
            Tool::ListDirectory.name(),
            "{\"components\":[]}".into(),
        )
        .unwrap();
        let output =
            serde_json::to_vec(&json!({"kind":"directory","entries":[],"excluded":0})).unwrap();
        assert!(ContinuationPreparation::prepare(&initial, &call, &output, [2; 32]).is_err());
        for bad in [
            b"[]".as_slice(),
            b"{ \"kind\": \"directory\" }",
            b"{\"kind\":\"directory\",\"kind\":\"text\"}",
        ] {
            let digest = Sha256::digest(bad).into();
            assert!(ContinuationPreparation::prepare(&initial, &call, bad, digest).is_err());
        }
        let large = vec![b'x'; MAX_PROJECT_TOOL_OUTPUT_BYTES + 1];
        assert!(
            ContinuationPreparation::prepare(
                &initial,
                &call,
                &large,
                Sha256::digest(&large).into()
            )
            .is_err()
        );
    }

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

//! Incremental, bounded OpenAI-compatible Chat Completions SSE decoder.
//! Transport, authentication and retries belong to a separate adapter. A
//! callback observes an event once; an error never invites replay.
use serde_json::Value;
use std::collections::BTreeMap;

pub const MAX_LINE_BYTES: usize = 64 * 1024;
pub const MAX_EVENT_BYTES: usize = 256 * 1024;
pub const MAX_CHOICES: usize = 64;
pub const MAX_TOOL_CALLS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Active,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Closed,
    LineTooLong,
    EventTooLong,
    InvalidUtf8,
    InvalidJson,
    InvalidChunk,
    ProviderError,
    UnsupportedDelta,
    DuplicateFinish,
    DuplicateUsage,
    Incomplete,
    TrailingData,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for DecodeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallDelta {
    // Only an index is needed to refuse unsupported tools; never expose arguments.
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub index: u32,
    pub role: Option<String>,
    pub content: Option<String>,
    /// A nonblank structured refusal was observed; raw text is discarded.
    pub refusal: bool,
    /// Recognized reasoning metadata was observed; raw text is discarded.
    pub reasoning: bool,
    pub tools: Vec<ToolCallDelta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    Length,
    ContentFilter,
    ToolCalls,
    FunctionCall,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Delta(Delta),
    Finish { index: u32, reason: FinishReason },
    Usage(Usage),
    Done,
}

pub struct Decoder {
    state: State,
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    first_line: bool,
    skip_lf: bool,
    choices: BTreeMap<u32, bool>,
    usage_seen: bool,
    response_id: Option<String>,
    model: Option<String>,
}

// Raw SSE buffers may contain reasoning, refusals or provider metadata.
impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            state: State::Active,
            line: Vec::new(),
            data: Vec::new(),
            has_data: false,
            first_line: true,
            skip_lf: false,
            choices: BTreeMap::new(),
            usage_seen: false,
            response_id: None,
            model: None,
        }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Cancellation is local and terminal. The transport still owns request
    /// abort and resource cleanup; this method cannot retract emitted events.
    pub fn cancel(&mut self) {
        if self.state == State::Active {
            self.state = State::Cancelled;
            self.clear_buffers();
        }
    }

    /// Feed any byte partition. Earlier successfully decoded events remain
    /// delivered if a later record fails in the same input buffer.
    pub fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(Event)) -> Result<(), DecodeError> {
        if matches!(self.state, State::Failed | State::Cancelled) {
            return Err(DecodeError::Closed);
        }
        let result = self.feed_inner(bytes, &mut emit);
        if result.is_err() {
            self.state = State::Failed;
            self.clear_buffers();
        }
        result
    }

    /// EOF is successful only after a real terminal marker. A finish reason
    /// alone or a partially received event is not stream completion.
    pub fn eof(&mut self) -> Result<(), DecodeError> {
        match self.state {
            State::Completed => Ok(()),
            State::Active => {
                self.state = State::Failed;
                self.clear_buffers();
                Err(DecodeError::Incomplete)
            }
            State::Cancelled | State::Failed => Err(DecodeError::Closed),
        }
    }

    fn clear_buffers(&mut self) {
        self.line.clear();
        self.data.clear();
        self.has_data = false;
    }

    fn feed_inner(
        &mut self,
        bytes: &[u8],
        emit: &mut impl FnMut(Event),
    ) -> Result<(), DecodeError> {
        for &byte in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if self.state == State::Completed {
                if !matches!(byte, b'\r' | b'\n' | b' ' | b'\t') {
                    return Err(DecodeError::TrailingData);
                }
                continue;
            }
            match byte {
                b'\r' | b'\n' => {
                    self.skip_lf = byte == b'\r';
                    self.line_complete(emit)?;
                }
                _ => {
                    if self.line.len() == MAX_LINE_BYTES {
                        return Err(DecodeError::LineTooLong);
                    }
                    self.line.push(byte);
                }
            }
        }
        Ok(())
    }

    fn line_complete(&mut self, emit: &mut impl FnMut(Event)) -> Result<(), DecodeError> {
        let mut line = self.line.as_slice();
        if self.first_line {
            self.first_line = false;
            if line.starts_with(&[0xef, 0xbb, 0xbf]) {
                line = &line[3..];
            }
        }
        // Check every complete line, including comments/ignored fields.
        std::str::from_utf8(line).map_err(|_| DecodeError::InvalidUtf8)?;
        if line.is_empty() {
            if self.has_data {
                self.dispatch(emit)?;
                self.data.clear();
                self.has_data = false;
            }
        } else if line == b"data" || line.starts_with(b"data:") {
            let mut value = if line == b"data" { &[][..] } else { &line[5..] };
            if value.first() == Some(&b' ') {
                value = &value[1..];
            }
            let extra = usize::from(self.has_data);
            if self.data.len() + extra + value.len() > MAX_EVENT_BYTES {
                return Err(DecodeError::EventTooLong);
            }
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
        }
        self.line.clear();
        Ok(())
    }

    fn dispatch(&mut self, emit: &mut impl FnMut(Event)) -> Result<(), DecodeError> {
        if self.data == b"[DONE]" {
            if self.choices.is_empty() || self.choices.values().any(|done| !done) {
                return Err(DecodeError::Incomplete);
            }
            self.state = State::Completed;
            emit(Event::Done);
            return Ok(());
        }

        let value: Value =
            serde_json::from_slice(&self.data).map_err(|_| DecodeError::InvalidJson)?;
        let object = value.as_object().ok_or(DecodeError::InvalidChunk)?;
        if object.get("error").is_some_and(|v| !v.is_null()) {
            return Err(DecodeError::ProviderError);
        }
        // Some compatible endpoints omit metadata on usage or delta records.
        // When present it must identify one response for the entire stream.
        let response_id = optional_str(&value, "id")?;
        let model = optional_str(&value, "model")?;
        for (prior, current) in [
            (self.response_id.as_deref(), response_id),
            (self.model.as_deref(), model),
        ] {
            if let Some(label) = current
                && (label.trim().is_empty() || prior.is_some_and(|p| p != label))
            {
                return Err(DecodeError::InvalidChunk);
            }
        }
        let choices = object
            .get("choices")
            .and_then(Value::as_array)
            .ok_or(DecodeError::InvalidChunk)?;
        if choices.len() > MAX_CHOICES {
            return Err(DecodeError::InvalidChunk);
        }
        // Stage bounded choice updates on the stack. The common one-choice
        // token record needs neither a cloned stream map nor a duplicate-set
        // allocation. Commit only after validation of the complete record.
        let mut updates = [(0, false); MAX_CHOICES];
        let mut total_choices = self.choices.len();
        let mut events = Vec::new();
        for (slot, choice) in choices.iter().enumerate() {
            let index = index_at(choice)?;
            if updates[..slot].iter().any(|&(seen, _)| seen == index) {
                return Err(DecodeError::InvalidChunk);
            }
            match self.choices.get(&index) {
                Some(true) => return Err(DecodeError::DuplicateFinish),
                Some(false) => {}
                None => {
                    total_choices += 1;
                    if total_choices > MAX_CHOICES {
                        return Err(DecodeError::InvalidChunk);
                    }
                }
            }
            updates[slot] = (index, false);
            let delta = parse_delta(index, choice.get("delta").ok_or(DecodeError::InvalidChunk)?)?;
            if delta.role.is_some()
                || delta.content.is_some()
                || delta.refusal
                || delta.reasoning
                || !delta.tools.is_empty()
            {
                events.push(Event::Delta(delta));
            }
            if let Some(reason) = optional_str(choice, "finish_reason")? {
                let reason = match reason {
                    "" => return Err(DecodeError::InvalidChunk),
                    "stop" => FinishReason::Stop,
                    "length" => FinishReason::Length,
                    "content_filter" => FinishReason::ContentFilter,
                    "tool_calls" => FinishReason::ToolCalls,
                    "function_call" => FinishReason::FunctionCall,
                    _ => FinishReason::Other,
                };
                updates[slot].1 = true;
                events.push(Event::Finish { index, reason });
            }
        }
        let mut usage_seen = self.usage_seen;
        if let Some(usage) = object.get("usage").filter(|v| !v.is_null()) {
            if usage_seen {
                return Err(DecodeError::DuplicateUsage);
            }
            let counts = Usage {
                prompt_tokens: count_at(usage, "prompt_tokens")?,
                completion_tokens: count_at(usage, "completion_tokens")?,
                total_tokens: count_at(usage, "total_tokens")?,
            };
            // Do not publish a finish or any other event from a record with
            // inconsistent accounting, including totals that would wrap.
            if counts.prompt_tokens.checked_add(counts.completion_tokens)
                != Some(counts.total_tokens)
            {
                return Err(DecodeError::InvalidChunk);
            }
            usage_seen = true;
            events.push(Event::Usage(counts));
        }
        if choices.is_empty() && events.is_empty() {
            return Err(DecodeError::InvalidChunk);
        }
        for &(index, finished) in &updates[..choices.len()] {
            self.choices.insert(index, finished);
        }
        if self.response_id.is_none() {
            self.response_id = response_id.map(str::to_owned);
        }
        if self.model.is_none() {
            self.model = model.map(str::to_owned);
        }
        self.usage_seen = usage_seen;
        for event in events {
            emit(event);
        }
        Ok(())
    }
}

fn index_at(value: &Value) -> Result<u32, DecodeError> {
    u32::try_from(count_at(value, "index")?).map_err(|_| DecodeError::InvalidChunk)
}

fn count_at(value: &Value, field: &str) -> Result<u64, DecodeError> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .ok_or(DecodeError::InvalidChunk)
}

fn optional_str<'a>(value: &'a Value, field: &str) -> Result<Option<&'a str>, DecodeError> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        _ => Err(DecodeError::InvalidChunk),
    }
}

fn optional_string(value: &Value, field: &str) -> Result<Option<String>, DecodeError> {
    Ok(optional_str(value, field)?.map(str::to_owned))
}

fn parse_delta(index: u32, value: &Value) -> Result<Delta, DecodeError> {
    let object = value.as_object().ok_or(DecodeError::InvalidChunk)?;
    // Refuse known unsupported non-null payload fields rather than silently
    // treating an audio or legacy function response as text-only success.
    for field in ["audio", "function_call"] {
        if object.get(field).is_some_and(|v| !v.is_null()) {
            return Err(DecodeError::UnsupportedDelta);
        }
    }
    let mut tools = Vec::new();
    if let Some(calls) = object.get("tool_calls").filter(|v| !v.is_null()) {
        let calls = calls.as_array().ok_or(DecodeError::InvalidChunk)?;
        if calls.len() > MAX_TOOL_CALLS {
            return Err(DecodeError::InvalidChunk);
        }
        let mut indexes = std::collections::BTreeSet::new();
        for tool in calls {
            let index = index_at(tool)?;
            if !indexes.insert(index) {
                return Err(DecodeError::InvalidChunk);
            }
            let function = tool.get("function").unwrap_or(&Value::Null);
            if !function.is_null() && !function.is_object() {
                return Err(DecodeError::InvalidChunk);
            }
            // Validate known field types without retaining identifiers or arguments.
            optional_str(tool, "id")?;
            optional_str(tool, "type")?;
            optional_str(function, "name")?;
            optional_str(function, "arguments")?;
            tools.push(ToolCallDelta { index });
        }
    }
    // Both known aliases are validated even when the other is present.
    let reasoning_content = optional_str(value, "reasoning_content")?;
    let reasoning = optional_str(value, "reasoning")?;
    Ok(Delta {
        index,
        role: optional_string(value, "role")?,
        content: optional_string(value, "content")?,
        refusal: optional_str(value, "refusal")?.is_some_and(|s| !s.trim().is_empty()),
        reasoning: reasoning_content.is_some() || reasoning.is_some(),
        tools,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAM: &str = concat!(
        "\u{feff}: connected\r\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"你好🙂\"},\"finish_reason\":null}]}\r\n\r\n",
        "data: {\"choices\":[{\"index\":0,\n",
        "data: \"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call\",\"type\":\"function\",\"function\":{\"name\":\"read\",\"arguments\":\"{\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\r\r",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n",
        "data: [DONE]\r\n\r\n"
    );

    fn all_chunks(parts: impl IntoIterator<Item = impl AsRef<[u8]>>) -> (Decoder, Vec<Event>) {
        let mut d = Decoder::new();
        let mut events = Vec::new();
        for part in parts {
            d.feed(part.as_ref(), |event| events.push(event)).unwrap();
        }
        (d, events)
    }

    #[test]
    fn every_byte_boundary_produces_identical_typed_lifecycle() {
        let bytes = STREAM.as_bytes();
        let (mut d, expected) = all_chunks([bytes]);
        assert_eq!(d.eof(), Ok(()));
        assert_eq!(d.state(), State::Completed);
        assert_eq!(expected.len(), 5);
        assert!(
            matches!(&expected[0], Event::Delta(delta) if delta.content.as_deref()==Some("你好🙂") && delta.role.as_deref()==Some("assistant"))
        );
        assert!(
            matches!(&expected[1], Event::Delta(delta) if delta.tools.as_slice() == [ToolCallDelta { index: 0 }])
        );
        assert_eq!(
            expected[2],
            Event::Finish {
                index: 0,
                reason: FinishReason::ToolCalls
            }
        );
        assert_eq!(
            expected[3],
            Event::Usage(Usage {
                prompt_tokens: 3,
                completion_tokens: 2,
                total_tokens: 5
            })
        );
        assert_eq!(expected[4], Event::Done);
        for split in 0..=bytes.len() {
            let (mut d, actual) = all_chunks([&bytes[..split], &bytes[split..]]);
            assert_eq!(actual, expected, "split {split}");
            assert_eq!(d.eof(), Ok(()));
        }
        let (mut d, actual) = all_chunks(bytes.chunks(1));
        assert_eq!(actual, expected);
        assert_eq!(d.eof(), Ok(()));
    }

    #[test]
    fn optional_metadata_is_validated_and_never_returned_raw() {
        let bytes = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_content\":\"private reason\",\"content\":\"你好\"}}],\"usage\":null}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"another private reason\",\"refusal\":\"private refusal\"},\"finish_reason\":\"private finish\"}]}\n\n",
            "data: [DONE]\n\n"
        ).as_bytes();
        let (mut d, events) = all_chunks(bytes.chunks(1));
        assert_eq!(d.eof(), Ok(()));
        assert!(
            matches!(&events[0], Event::Delta(delta) if delta.reasoning && !delta.refusal && delta.content.as_deref() == Some("你好"))
        );
        assert!(
            matches!(&events[1], Event::Delta(delta) if delta.reasoning && delta.refusal && delta.content.is_none())
        );
        assert_eq!(
            events[2],
            Event::Finish {
                index: 0,
                reason: FinishReason::Other
            }
        );
        assert!(!format!("{events:?}").contains("private "));
        let mut partial = Decoder::new();
        partial.feed(b"data: private unfinished", |_| {}).unwrap();
        assert!(!format!("{partial:?}").contains("private"));
        for record in [
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":7}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"valid","reasoning":{}}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"refusal":[]}}]}"#,
        ] {
            let mut d = Decoder::new();
            assert_eq!(
                d.feed(format!("data: {record}\n\n").as_bytes(), |_| panic!(
                    "invalid metadata emitted"
                )),
                Err(DecodeError::InvalidChunk)
            );
        }
    }

    #[test]
    fn eof_and_done_require_complete_choices() {
        let mut d = Decoder::new();
        assert_eq!(d.eof(), Err(DecodeError::Incomplete));
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"data: [DONE]\n\n", |_| {}),
            Err(DecodeError::Incomplete)
        );
        let mut d = Decoder::new();
        d.feed(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            |_| {},
        )
        .unwrap();
        assert_eq!(d.eof(), Err(DecodeError::Incomplete));
        let mut d = Decoder::new();
        d.feed(b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n", |_| {}).unwrap();
        assert_eq!(d.eof(), Err(DecodeError::Incomplete));
    }

    #[test]
    fn multiple_choices_each_must_finish_and_no_replay() {
        let mut d = Decoder::new();
        let mut events = Vec::new();
        d.feed(b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"},{\"index\":1,\"delta\":{\"content\":\"b\"}}]}\n\n", |e| events.push(e)).unwrap();
        assert_eq!(
            d.feed(b"data: [DONE]\n\n", |_| panic!("premature terminal")),
            Err(DecodeError::Incomplete)
        );
        assert_eq!(events.len(), 2);
        assert_eq!(
            d.feed(STREAM.as_bytes(), |_| panic!("replayed")),
            Err(DecodeError::Closed)
        );
    }

    #[test]
    fn cancellation_is_terminal_without_false_completion() {
        let mut d = Decoder::new();
        let mut events = Vec::new();
        d.feed(
            b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"first\"}}]}\n\ndata: {",
            |e| events.push(e),
        )
        .unwrap();
        d.cancel();
        d.cancel();
        assert_eq!(events.len(), 1);
        assert_eq!(d.state(), State::Cancelled);
        assert_eq!(
            d.feed(STREAM.as_bytes(), |_| panic!("post cancel")),
            Err(DecodeError::Closed)
        );
        assert_eq!(d.eof(), Err(DecodeError::Closed));
        assert!(d.data.is_empty() && d.line.is_empty());
    }

    #[test]
    fn malformed_or_provider_error_never_emits_partial_record() {
        for (record, expected) in [
            ("data: not-json\n\n", DecodeError::InvalidJson),
            (
                "data: {\"error\":{\"message\":\"secret\"}}\n\n",
                DecodeError::ProviderError,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"valid\"}},{\"index\":1,\"delta\":{\"audio\":{}}}]}\n\n",
                DecodeError::UnsupportedDelta,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":4}}]}\n\n",
                DecodeError::InvalidChunk,
            ),
        ] {
            let mut d = Decoder::new();
            assert_eq!(
                d.feed(record.as_bytes(), |_| panic!("partial event")),
                Err(expected)
            );
            assert_eq!(d.state(), State::Failed);
        }
        let mut d = Decoder::new();
        assert_eq!(d.feed(b":\xff\n", |_| {}), Err(DecodeError::InvalidUtf8));
    }

    #[test]
    fn reject_mixed_completion_id_or_model_before_emitting_a_finish() {
        for changed in [
            serde_json::json!({"id":"different"}),
            serde_json::json!({"model":"other"}),
            serde_json::json!({"id":42}),
            serde_json::json!({"model":" "}),
        ] {
            let mut decoder = Decoder::new();
            let mut events = Vec::new();
            decoder.feed(
                b"data: {\"id\":\"private-id\",\"model\":\"private-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"start\"}}]}\n\n",
                |event| events.push(event),
            ).unwrap();
            assert!(!format!("{decoder:?}").contains("private"));
            let mut chunk = changed;
            chunk["choices"] =
                serde_json::json!([{"index":0,"delta":{"content":"wrong"},"finish_reason":"stop"}]);
            let frame = format!("data: {chunk}\n\ndata: [DONE]\n\n");
            assert_eq!(
                decoder.feed(frame.as_bytes(), |event| events.push(event)),
                Err(DecodeError::InvalidChunk)
            );
            assert!(matches!(events.as_slice(), [Event::Delta(_)]));
            assert_eq!(decoder.state(), State::Failed);
        }
    }

    #[test]
    fn optional_completion_identity_survives_metadata_free_records() {
        let frame = concat!(
            "data: {\"id\":\"r\",\"choices\":[{\"index\":0,\"delta\":{}}]}\n\n",
            "data: {\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: {\"id\":\"r\",\"model\":\"m\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );
        let (decoder, events) = all_chunks(frame.as_bytes().chunks(3));
        assert_eq!(decoder.state(), State::Completed);
        assert!(matches!(events.last(), Some(Event::Done)));
    }

    #[test]
    fn inconsistent_or_overflowing_usage_rejects_the_entire_record() {
        for (prompt, completion, total) in [(4, 5, 8), (u64::MAX, 1, 0)] {
            let chunk = serde_json::json!({
                "choices": [{"index":0,"delta":{"content":"uncommitted"},"finish_reason":"stop"}],
                "usage":{"prompt_tokens":prompt,"completion_tokens":completion,"total_tokens":total}
            });
            let mut decoder = Decoder::new();
            let frame = format!("data: {chunk}\n\n");
            assert_eq!(
                decoder.feed(frame.as_bytes(), |_| panic!("leaked partial record")),
                Err(DecodeError::InvalidChunk)
            );
            assert!(decoder.choices.is_empty());
            assert!(!decoder.usage_seen);
            assert_eq!(decoder.state(), State::Failed);
        }
    }

    #[test]
    fn choice_updates_commit_only_after_complete_record_validation() {
        // The record stages both an existing choice finish and a new choice;
        // neither is committed when a later choice or usage field is invalid.
        for (record, expected) in [
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"},{\"index\":1,\"delta\":{}},{\"index\":1,\"delta\":{}}]}\n\n",
                DecodeError::InvalidChunk,
            ),
            (
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"},{\"index\":1,\"delta\":{}}],\"usage\":{}}\n\n",
                DecodeError::InvalidChunk,
            ),
        ] {
            let mut d = Decoder::new();
            d.feed(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{}}]}\n\n",
                |_| {},
            )
            .unwrap();
            assert_eq!(
                d.feed(record.as_bytes(), |_| panic!("partial event")),
                Err(expected)
            );
            assert_eq!(d.choices, BTreeMap::from([(0, false)]));
            assert!(!d.usage_seen);
        }
    }

    #[test]
    fn staged_choice_limit_counts_existing_and_new_distinct_indexes() {
        let mut d = Decoder::new();
        // Sparse IDs including zero and u32::MAX remain valid and must not
        // alias the unused stack slots or count existing indexes twice.
        let choices: Vec<_> = (0..MAX_CHOICES - 1)
            .map(|index| serde_json::json!({"index": index, "delta": {}}))
            .collect();
        let record = format!("data: {}\n\n", serde_json::json!({"choices": choices}));
        d.feed(record.as_bytes(), |_| {}).unwrap();
        let record = format!(
            "data: {}\n\n",
            serde_json::json!({"choices": [
                {"index": 0, "delta": {}},
                {"index": u32::MAX, "delta": {}}
            ]})
        );
        d.feed(record.as_bytes(), |_| {}).unwrap();
        assert_eq!(d.choices.len(), MAX_CHOICES);
        let existing = d.choices.clone();
        assert_eq!(
            d.feed(
                b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"},{\"index\":100,\"delta\":{}}]}\n\n",
                |_| panic!("partial event")
            ),
            Err(DecodeError::InvalidChunk)
        );
        assert_eq!(d.choices, existing);
    }

    #[test]
    fn oversized_lines_and_multiline_records_are_bounded() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(&vec![b'x'; MAX_LINE_BYTES + 1], |_| {}),
            Err(DecodeError::LineTooLong)
        );
        let mut d = Decoder::new();
        let mut line = b"data: ".to_vec();
        line.resize(MAX_LINE_BYTES, b'x');
        line.push(b'\n');
        for _ in 0..4 {
            d.feed(&line, |_| {}).unwrap();
        }
        assert_eq!(d.feed(&line, |_| {}), Err(DecodeError::EventTooLong));
        assert!(d.data.is_empty());
    }

    #[test]
    fn duplicate_finish_usage_and_trailing_bytes_fail_closed() {
        let mut d = Decoder::new();
        let finish =
            b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
        d.feed(finish, |_| {}).unwrap();
        assert_eq!(d.feed(finish, |_| {}), Err(DecodeError::DuplicateFinish));
        let mut d = Decoder::new();
        let usage = b"data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n";
        d.feed(usage, |_| {}).unwrap();
        assert_eq!(d.feed(usage, |_| {}), Err(DecodeError::DuplicateUsage));
        let (mut d, _) = all_chunks([STREAM.as_bytes()]);
        assert_eq!(
            d.feed(b"data: unexpected", |_| {}),
            Err(DecodeError::TrailingData)
        );
        assert_eq!(d.eof(), Err(DecodeError::Closed));
    }
}

mod custody;
mod endpoint_admission;
pub mod profile;
pub mod registry;
pub mod transport;

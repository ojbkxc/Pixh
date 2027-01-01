//! Shared bounded SSE byte framing. The protocol callback alone decides
//! whether a complete record is terminal. Ignored-name mode preserves the
//! OpenAI decoder's original data-only grammar.

use crate::{DecodeError, MAX_EVENT_BYTES, MAX_LINE_BYTES};

#[derive(Clone, Copy)]
pub(crate) enum NameMode {
    Ignore,
    Required,
}

pub(crate) struct Framer {
    mode: NameMode,
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    name: Option<String>,
    first_line: bool,
    skip_lf: bool,
}

impl Framer {
    pub(crate) fn new(mode: NameMode) -> Self {
        Self {
            mode,
            line: Vec::new(),
            data: Vec::new(),
            has_data: false,
            name: None,
            first_line: true,
            skip_lf: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.line.clear();
        self.data.clear();
        self.has_data = false;
        self.name = None;
    }

    #[cfg(test)]
    pub(crate) fn buffers_empty(&self) -> bool {
        self.line.is_empty() && self.data.is_empty() && self.name.is_none() && !self.has_data
    }

    /// The callback receives borrowed complete data and optional explicit
    /// event name. No retry, buffering of callback output, or hidden replay.
    pub(crate) fn feed<E: From<DecodeError>>(
        &mut self,
        bytes: &[u8],
        mut completed: bool,
        mut dispatch: impl FnMut(Option<&str>, &[u8]) -> Result<bool, E>,
    ) -> Result<(), E> {
        for &byte in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if completed {
                if !matches!(byte, b'\r' | b'\n' | b' ' | b'\t') {
                    return Err(DecodeError::TrailingData.into());
                }
                continue;
            }
            match byte {
                b'\r' | b'\n' => {
                    self.skip_lf = byte == b'\r';
                    completed = self.line_complete(&mut dispatch)?;
                }
                _ => {
                    if self.line.len() == MAX_LINE_BYTES {
                        return Err(DecodeError::LineTooLong.into());
                    }
                    self.line.push(byte);
                }
            }
        }
        Ok(())
    }

    fn line_complete<E: From<DecodeError>>(
        &mut self,
        dispatch: &mut impl FnMut(Option<&str>, &[u8]) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let mut completed = false;
        let mut line = self.line.as_slice();
        if self.first_line {
            self.first_line = false;
            if line.starts_with(&[0xef, 0xbb, 0xbf]) {
                line = &line[3..];
            }
        }
        // Even ignored fields and comments must be valid UTF-8.
        std::str::from_utf8(line).map_err(|_| DecodeError::InvalidUtf8)?;
        if line.is_empty() {
            if self.has_data {
                if matches!(self.mode, NameMode::Required) && self.name.is_none() {
                    return Err(DecodeError::InvalidChunk.into());
                }
                completed = dispatch(self.name.as_deref(), &self.data)?;
                self.data.clear();
                self.has_data = false;
            } else if matches!(self.mode, NameMode::Required) && self.name.is_some() {
                // No data record is not an actual named protocol event.
                return Err(DecodeError::InvalidChunk.into());
            }
            self.name = None;
        } else if let Some(value) = field(line, b"data") {
            let extra = usize::from(self.has_data);
            if self.data.len() + extra + value.len() > MAX_EVENT_BYTES {
                return Err(DecodeError::EventTooLong.into());
            }
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
        } else if matches!(self.mode, NameMode::Required)
            && let Some(value) = field(line, b"event")
        {
            // The named provider grammar requires an explicit, single
            // simple event type. Unknown types are handled by its decoder.
            if self.name.is_some()
                || value.is_empty()
                || value.len() > 64
                || !value
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
            {
                return Err(DecodeError::InvalidChunk.into());
            }
            self.name = Some(
                std::str::from_utf8(value)
                    .map_err(|_| DecodeError::InvalidUtf8)?
                    .to_owned(),
            );
        }
        self.line.clear();
        Ok(completed)
    }
}

fn field<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let rest = line.strip_prefix(key)?;
    if rest.is_empty() {
        return Some(&[]);
    }
    let value = rest.strip_prefix(b":")?;
    Some(value.strip_prefix(b" ").unwrap_or(value))
}

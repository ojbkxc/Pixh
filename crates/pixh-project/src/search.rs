//! Bounded, handle-relative project text search types and line matching.
//! Path traversal and filesystem access remain confined to the platform
//! implementation (`linux.rs`); excluded entry names and raw host paths are
//! never included in search results.
use super::Error;

pub const MAX_SEARCH_QUERY_BYTES: usize = 256;
pub const MAX_SEARCH_MATCHES: usize = 100;
pub const MAX_SEARCH_FILES: usize = 512;
pub const MAX_SEARCH_DEPTH: usize = 8;
pub const MAX_EXCERPT_BYTES: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    pub pattern: String,
    pub case_sensitive: bool,
    pub max_matches: usize,
    pub max_depth: usize,
}

impl SearchQuery {
    /// Validate query bounds and reject empty patterns or control characters.
    pub fn validate(&self) -> Result<(), Error> {
        if self.pattern.is_empty()
            || self.pattern.chars().any(char::is_control)
            || self.max_matches == 0
        {
            return Err(Error::InvalidPath);
        }
        if self.pattern.len() > MAX_SEARCH_QUERY_BYTES
            || self.max_matches > MAX_SEARCH_MATCHES
            || self.max_depth > MAX_SEARCH_DEPTH
        {
            return Err(Error::TooLarge);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    /// Validated relative path components from the grant root.
    pub components: Vec<String>,
    /// 1-based line number.
    pub line: u32,
    /// 1-based UTF-8 character column.
    pub column: u32,
    /// Bounded UTF-8 excerpt from the matching line (at most `MAX_EXCERPT_BYTES`).
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchReport {
    pub matches: Vec<SearchMatch>,
    pub files_scanned: usize,
    pub truncated: bool,
    /// Count of skipped entries (symlinks, cross-device mounts, invalid or
    /// credential names, non-regular files, oversized files, binary/non-UTF-8).
    /// Names of excluded entries are never exposed.
    pub excluded: usize,
}

/// Find non-overlapping matches of `query.pattern` within `text`.
/// Sets `*truncated = true` and returns early once `query.max_matches` would
/// be exceeded.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn find_matches_in_text(
    components: &[String],
    text: &str,
    query: &SearchQuery,
    matches: &mut Vec<SearchMatch>,
    truncated: &mut bool,
) {
    let needle_lower = if query.case_sensitive {
        None
    } else {
        Some(query.pattern.to_lowercase())
    };
    let ascii_insensitive = !query.case_sensitive && query.pattern.is_ascii();

    for (line_idx, line) in text.lines().enumerate() {
        let line_no = u32::try_from(line_idx.saturating_add(1)).unwrap_or(u32::MAX);
        // One extra hit is enough to establish truncation. Never allocate
        // offsets for every hit in an attacker-sized valid text line.
        let limit = query
            .max_matches
            .saturating_sub(matches.len())
            .saturating_add(1);
        let hits = if query.case_sensitive {
            find_exact_offsets(line, &query.pattern, limit)
        } else if ascii_insensitive {
            find_ascii_insensitive_offsets(line, query.pattern.as_bytes(), limit)
        } else {
            let lower = needle_lower.as_deref().unwrap_or("");
            find_unicode_insensitive_offsets(line, lower, limit)
        };

        for (byte_start, char_col) in hits {
            if matches.len() >= query.max_matches {
                *truncated = true;
                return;
            }
            matches.push(SearchMatch {
                components: components.to_vec(),
                line: line_no,
                column: u32::try_from(char_col).unwrap_or(u32::MAX),
                excerpt: bounded_excerpt(line, byte_start, MAX_EXCERPT_BYTES),
            });
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn find_exact_offsets(line: &str, needle: &str, limit: usize) -> Vec<(usize, usize)> {
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut offsets = Vec::new();
    let mut previous_start = 0;
    let mut column = 1usize;
    for (start, _) in line.match_indices(needle).take(limit) {
        // Count only the newly traversed UTF-8 characters, never the
        // entire prefix again for each hit.
        column = column.saturating_add(line[previous_start..start].chars().count());
        offsets.push((start, column));
        previous_start = start;
    }
    offsets
}

#[cfg(any(target_os = "linux", test))]
fn find_ascii_insensitive_offsets(
    line: &str,
    needle_ascii: &[u8],
    limit: usize,
) -> Vec<(usize, usize)> {
    let hay = line.as_bytes();
    if needle_ascii.is_empty() || needle_ascii.len() > hay.len() || limit == 0 {
        return Vec::new();
    }
    let mut offsets = Vec::new();
    let mut i = 0;
    let mut previous_start = 0;
    let mut column = 1usize;
    while offsets.len() < limit && i + needle_ascii.len() <= hay.len() {
        if hay[i..i + needle_ascii.len()].eq_ignore_ascii_case(needle_ascii) {
            if line.is_char_boundary(i) {
                column = column.saturating_add(line[previous_start..i].chars().count());
                offsets.push((i, column));
                previous_start = i;
            }
            i += needle_ascii.len();
        } else {
            i += 1;
        }
    }
    offsets
}

#[cfg(any(target_os = "linux", test))]
fn find_unicode_insensitive_offsets(
    line: &str,
    needle_lower: &str,
    limit: usize,
) -> Vec<(usize, usize)> {
    if needle_lower.is_empty() || limit == 0 {
        return Vec::new();
    }
    // Map each byte position in `lowered` back to the original (byte_start, char_col).
    let mut lowered = String::with_capacity(line.len());
    let mut map: Vec<(usize, usize)> = Vec::with_capacity(line.len());
    for (char_idx, (byte_start, ch)) in line.char_indices().enumerate() {
        let col = char_idx.saturating_add(1);
        for lower_ch in ch.to_lowercase() {
            let mut buf = [0u8; 4];
            let encoded = lower_ch.encode_utf8(&mut buf);
            lowered.push_str(encoded);
            for _ in 0..encoded.len() {
                map.push((byte_start, col));
            }
        }
    }
    let mut offsets = Vec::new();
    let mut cursor = 0;
    while offsets.len() < limit {
        let Some(rel) = lowered[cursor..].find(needle_lower) else {
            break;
        };
        let start = cursor + rel;
        if let Some(&(orig_byte, orig_col)) = map.get(start) {
            offsets.push((orig_byte, orig_col));
        }
        cursor = start + needle_lower.len();
    }
    offsets
}

/// Extract a UTF-8 valid excerpt of at most `max_bytes` bytes containing
/// `match_byte_start`.
#[cfg(any(target_os = "linux", test))]
fn bounded_excerpt(line: &str, match_byte_start: usize, max_bytes: usize) -> String {
    if line.len() <= max_bytes {
        return line.to_owned();
    }
    let half = max_bytes / 2;
    let anchor = match_byte_start.min(line.len());
    let mut start = anchor.saturating_sub(half);
    if start + max_bytes > line.len() {
        start = line.len().saturating_sub(max_bytes);
    }
    while start < line.len() && !line.is_char_boundary(start) {
        start += 1;
    }
    let mut end = start.saturating_add(max_bytes).min(line.len());
    while end > start && !line.is_char_boundary(end) {
        end -= 1;
    }
    line[start..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pathological_single_line_hits_are_capped_before_collection() {
        // Valid maximum-size text with a million potential hits. Only two
        // offsets are retained to distinguish one result from truncation.
        let line = "a".repeat(crate::MAX_TEXT_BYTES);
        assert_eq!(find_exact_offsets(&line, "a", 2), vec![(0, 1), (1, 2)]);
        assert_eq!(
            find_ascii_insensitive_offsets(&line, b"A", 2),
            vec![(0, 1), (1, 2)]
        );
        let mut hits = Vec::new();
        let mut truncated = false;
        find_matches_in_text(
            &["safe.txt".into()],
            &line,
            &SearchQuery {
                pattern: "a".into(),
                case_sensitive: true,
                max_matches: 1,
                max_depth: 0,
            },
            &mut hits,
            &mut truncated,
        );
        assert_eq!(hits.len(), 1);
        assert!(truncated);
    }

    #[test]
    fn bounded_offsets_preserve_utf8_columns_and_exact_cap() {
        assert_eq!(find_exact_offsets("你a好a", "a", 2), vec![(3, 2), (7, 4)]);
        assert_eq!(
            find_ascii_insensitive_offsets("你a好A", b"a", 2),
            vec![(3, 2), (7, 4)]
        );
        assert_eq!(
            find_unicode_insensitive_offsets("甲Ä乙ä", "ä", 2),
            vec![(3, 2), (8, 4)]
        );
        let mut hits = Vec::new();
        let mut truncated = false;
        find_matches_in_text(
            &[],
            "a\na",
            &SearchQuery {
                pattern: "a".into(),
                case_sensitive: true,
                max_matches: 2,
                max_depth: 0,
            },
            &mut hits,
            &mut truncated,
        );
        assert_eq!(hits.len(), 2);
        assert!(!truncated);
    }
    #[test]
    fn search_preserves_columns_and_only_flags_an_extra_match() {
        let path = [String::from("notes.txt")];
        for (pattern, case_sensitive) in [("É", true), ("é", false), ("x", false)] {
            let query = SearchQuery {
                pattern: pattern.to_owned(),
                case_sensitive,
                max_matches: 2,
                max_depth: 1,
            };
            let mut rows = Vec::new();
            let mut truncated = false;
            let hit = if pattern == "x" { "X" } else { "É" };
            let text = format!("header\n中{hit}🌱{hit}");
            find_matches_in_text(&path, &text, &query, &mut rows, &mut truncated);
            assert!(!truncated);
            assert_eq!(rows.len(), 2);
            assert_eq!((rows[0].line, rows[0].column, rows[1].column), (2, 2, 4));
            assert_eq!(rows[1].components, path);
            find_matches_in_text(&path, hit, &query, &mut rows, &mut truncated);
            assert!(truncated);
            assert_eq!(rows.len(), 2);
        }
    }

    #[test]
    fn dense_lines_stop_collecting_offsets_at_the_requested_limit() {
        let line = "a".repeat(100_000);
        assert_eq!(find_exact_offsets(&line, "a", 3).len(), 3);
        assert_eq!(find_ascii_insensitive_offsets(&line, b"A", 3).len(), 3);
        assert_eq!(find_unicode_insensitive_offsets("ÉÉÉÉ", "é", 3).len(), 3);
        assert!(find_exact_offsets(&line, "", 3).is_empty());
    }
}

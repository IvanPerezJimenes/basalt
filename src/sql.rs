/// One SQL statement found in a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// Trimmed statement text, without the trailing semicolon.
    pub text: String,
    /// Byte offset of `text` inside the original script.
    pub start: usize,
    /// Byte offset just past the trimmed `text`.
    pub end: usize,
}

/// Split a SQL script into individual statements.
///
/// Handles single/double/backtick quotes, `--` and `/* */` comments, and
/// PostgreSQL dollar-quoted strings (`$$ ... $$`, `$tag$ ... $tag$`).
/// Comment-only fragments are discarded.
pub fn split_statements(sql: &str) -> Vec<Statement> {
    let bytes = sql.as_bytes();
    let len = sql.len();
    let mut i = 0usize;
    let mut start = 0usize;
    let mut has_code = false;
    let mut out = Vec::new();

    #[derive(Clone, PartialEq, Eq)]
    enum State {
        Normal,
        Single,
        Double,
        Backtick,
        LineComment,
        BlockComment,
        Dollar(Vec<u8>),
    }

    let mut state = State::Normal;

    macro_rules! push_text {
        ($end:expr) => {{
            let raw = &sql[start..$end];
            let offset = strip_leading_comments(raw);
            let text = raw[offset..].trim();
            if has_code && !text.is_empty() {
                let skip = raw[offset..].len() - raw[offset..].trim_start().len();
                let begin = offset + skip;
                out.push(Statement {
                    text: text.to_string(),
                    start: start + begin,
                    end: start + begin + text.len(),
                });
            }
        }};
    }

    while i < len {
        let c = bytes[i];
        match state.clone() {
            State::Normal => {
                if c == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    state = State::LineComment;
                    i += 2;
                    continue;
                }
                if c == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    state = State::BlockComment;
                    i += 2;
                    continue;
                }
                if c == b'\'' {
                    has_code = true;
                    state = State::Single;
                    i += 1;
                    continue;
                }
                if c == b'"' {
                    has_code = true;
                    state = State::Double;
                    i += 1;
                    continue;
                }
                if c == b'`' {
                    has_code = true;
                    state = State::Backtick;
                    i += 1;
                    continue;
                }
                if c == b'$' {
                    if let Some(tag) = dollar_tag(bytes, i) {
                        has_code = true;
                        i += tag.len();
                        state = State::Dollar(tag);
                        continue;
                    }
                }
                if c == b';' {
                    push_text!(i);
                    i += 1;
                    start = i;
                    has_code = false;
                    continue;
                }
                if !c.is_ascii_whitespace() {
                    has_code = true;
                }
                i += 1;
            }
            State::Single => {
                if c == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        state = State::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            State::Double => {
                if c == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        state = State::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            State::Backtick => {
                if c == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                    } else {
                        state = State::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            State::LineComment => {
                if c == b'\n' {
                    state = State::Normal;
                }
                i += 1;
            }
            State::BlockComment => {
                if c == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    state = State::Normal;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            State::Dollar(tag) => {
                if bytes[i..].starts_with(&tag) {
                    i += tag.len();
                    state = State::Normal;
                } else {
                    i += 1;
                }
            }
        }
    }
    push_text!(len);
    out
}

/// Skip whitespace and leading `--` / `/* */` comments.
fn strip_leading_comments(raw: &str) -> usize {
    let mut offset = 0;
    loop {
        let rest = &raw[offset..];
        let ws = rest.len() - rest.trim_start().len();
        offset += ws;
        let rest = &raw[offset..];
        if let Some(body) = rest.strip_prefix("--") {
            match body.find('\n') {
                Some(n) => offset += 2 + n + 1,
                None => return raw.len(),
            }
        } else if let Some(body) = rest.strip_prefix("/*") {
            match body.find("*/") {
                Some(n) => offset += 2 + n + 2,
                None => return raw.len(),
            }
        } else {
            return offset;
        }
    }
}

fn dollar_tag(bytes: &[u8], i: usize) -> Option<Vec<u8>> {    // `$$` or `$tag$` where tag is letters, digits or underscores.
    let mut j = i + 1;
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'$' {
        Some(bytes[i..=j].to_vec())
    } else {
        None
    }
}

/// Pick the statement around a byte offset (e.g. the editor cursor).
pub fn statement_at(sql: &str, cursor: usize) -> Option<String> {
    let statements = split_statements(sql);
    if statements.is_empty() {
        return None;
    }
    for st in &statements {
        if cursor >= st.start && cursor <= st.end {
            return Some(st.text.clone());
        }
    }
    // Cursor in the whitespace between statements: use the previous one.
    let mut chosen = statements.first();
    for st in &statements {
        if st.start <= cursor {
            chosen = Some(st);
        }
    }
    chosen.map(|st| st.text.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_simple_statements() {
        let parts = split_statements("SELECT 1; SELECT 2;\n");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "SELECT 1");
        assert_eq!(parts[1].text, "SELECT 2");
    }

    #[test]
    fn ignores_semicolons_inside_strings_and_comments() {
        let sql = "SELECT 'a;b' AS x; -- comentario; no\nSELECT 2; /* ; */";
        let parts = split_statements(sql);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].text.contains("'a;b'"));
        assert_eq!(parts[1].text, "SELECT 2");
    }

    #[test]
    fn handles_quoted_identifiers_and_escapes() {
        let sql = "SELECT \"a;b\", 'it''s; ok' FROM t;";
        let parts = split_statements(sql);
        assert_eq!(parts.len(), 1);
        assert!(parts[0].text.contains("\"a;b\""));
    }

    #[test]
    fn handles_dollar_quoted_bodies() {
        let sql = "CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $body$ LANGUAGE sql;\nSELECT 2;";
        let parts = split_statements(sql);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].text.contains("SELECT 1;"));
        assert_eq!(parts[1].text, "SELECT 2");
    }

    #[test]
    fn skips_comment_only_fragments() {
        let parts = split_statements("-- solo comentario\n;\nSELECT 1;");
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].text, "SELECT 1");
    }

    #[test]
    fn selects_the_statement_under_the_cursor() {
        let sql = "SELECT 1;\nSELECT 2;";
        let second = sql.find("SELECT 2").unwrap();
        assert_eq!(statement_at(sql, second + 3).as_deref(), Some("SELECT 2"));
        assert_eq!(statement_at(sql, 2).as_deref(), Some("SELECT 1"));
    }
}

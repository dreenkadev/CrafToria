use std::collections::BTreeMap;

/// Line-aware YAML value produced by the strict `SKILL.md` frontmatter parser (`C1`).
#[derive(Debug, Clone, PartialEq)]
pub enum YamlValue {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    Sequence(Vec<YamlNode>),
    Mapping(BTreeMap<String, YamlNode>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct YamlNode {
    pub line: usize,
    pub value: YamlValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for FrontmatterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Split a `SKILL.md` UTF-8 document into `(frontmatter_mapping, markdown_body)`
/// with 1-based line numbers preserved for structured validation diagnostics (`C1`).
pub fn split_and_parse_frontmatter(
    raw_input: &str,
) -> Result<(BTreeMap<String, YamlNode>, String), FrontmatterError> {
    let input = raw_input.strip_prefix('\u{FEFF}').unwrap_or(raw_input);
    if input.contains('\0') {
        return Err(FrontmatterError {
            line: 1,
            message: "SKILL.md cannot contain NUL bytes".to_string(),
        });
    }

    let lines: Vec<&str> = input
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let Some(first) = lines.first() else {
        return Err(FrontmatterError {
            line: 1,
            message: "SKILL.md is empty; expected YAML frontmatter delimited by '---'".to_string(),
        });
    };

    if first.trim() != "---" {
        return Err(FrontmatterError {
            line: 1,
            message: "SKILL.md must begin with '---' YAML frontmatter delimiter on line 1"
                .to_string(),
        });
    }

    let mut close_idx: Option<usize> = None;
    for (idx, line) in lines.iter().enumerate().skip(1) {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            close_idx = Some(idx);
            break;
        }
    }

    let Some(close_idx) = close_idx else {
        return Err(FrontmatterError {
            line: 1,
            message: "unclosed YAML frontmatter: missing closing '---' delimiter".to_string(),
        });
    };

    let fm_lines: Vec<(usize, &str)> = lines[1..close_idx]
        .iter()
        .enumerate()
        .map(|(offset, text)| (offset + 2, *text))
        .collect();

    let body = lines[close_idx + 1..].join("\n");
    let mapping = parse_yaml_mapping_lines(&fm_lines)?;
    Ok((mapping, body))
}

#[derive(Debug, Clone)]
struct SrcLine<'a> {
    line_no: usize,
    indent: usize,
    content: &'a str,
}

fn parse_yaml_mapping_lines(
    raw_lines: &[(usize, &str)],
) -> Result<BTreeMap<String, YamlNode>, FrontmatterError> {
    let mut prepared = Vec::new();
    for &(line_no, raw) in raw_lines {
        if raw.trim().is_empty() {
            continue;
        }
        let leading_ws: String = raw
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if leading_ws.contains('\t') {
            return Err(FrontmatterError {
                line: line_no,
                message: "tabs are not allowed for indentation in YAML frontmatter".to_string(),
            });
        }
        let indent = leading_ws.len();
        let rest = &raw[indent..];
        let cleaned = strip_inline_comment(rest);
        if cleaned.trim().is_empty() {
            continue;
        }
        prepared.push(SrcLine {
            line_no,
            indent,
            content: cleaned.trim_end(),
        });
    }

    if prepared.is_empty() {
        return Ok(BTreeMap::new());
    }

    let base_indent = prepared[0].indent;
    if base_indent != 0 {
        return Err(FrontmatterError {
            line: prepared[0].line_no,
            message: "top-level YAML frontmatter keys must not be indented".to_string(),
        });
    }

    let mut pos = 0usize;
    let map = parse_mapping(&prepared, &mut pos, base_indent)?;
    if pos < prepared.len() {
        return Err(FrontmatterError {
            line: prepared[pos].line_no,
            message: "unexpected trailing content or indentation mismatch in frontmatter"
                .to_string(),
        });
    }
    Ok(map)
}

fn parse_mapping(
    lines: &[SrcLine<'_>],
    pos: &mut usize,
    expected_indent: usize,
) -> Result<BTreeMap<String, YamlNode>, FrontmatterError> {
    let mut map = BTreeMap::new();

    while *pos < lines.len() {
        let cur = &lines[*pos];
        if cur.indent < expected_indent {
            break;
        }
        if cur.indent > expected_indent {
            return Err(FrontmatterError {
                line: cur.line_no,
                message: format!(
                    "unexpected indentation {} (expected {})",
                    cur.indent, expected_indent
                ),
            });
        }
        if cur.content == "-" || cur.content.starts_with("- ") {
            break;
        }

        let (key, after_colon) = split_key_value(cur.content, cur.line_no)?;
        if map.contains_key(&key) {
            return Err(FrontmatterError {
                line: cur.line_no,
                message: format!("duplicate key '{key}' in YAML frontmatter"),
            });
        }

        let key_line = cur.line_no;
        *pos += 1;

        let val_node = if let Some(rest) = after_colon {
            let trimmed = rest.trim();
            if trimmed == "|" || trimmed == ">" || trimmed == "|-" || trimmed == ">-" {
                let fold = trimmed.starts_with('>');
                let strip_trailing = trimmed.ends_with('-');
                let text = parse_block_scalar(lines, pos, expected_indent, fold, strip_trailing)?;
                YamlNode {
                    line: key_line,
                    value: YamlValue::String(text),
                }
            } else {
                YamlNode {
                    line: key_line,
                    value: parse_inline_value(trimmed, key_line)?,
                }
            }
        } else if *pos < lines.len() && lines[*pos].indent > expected_indent {
            let child_indent = lines[*pos].indent;
            if lines[*pos].content == "-" || lines[*pos].content.starts_with("- ") {
                let seq = parse_sequence(lines, pos, child_indent)?;
                YamlNode {
                    line: key_line,
                    value: YamlValue::Sequence(seq),
                }
            } else {
                let sub = parse_mapping(lines, pos, child_indent)?;
                YamlNode {
                    line: key_line,
                    value: YamlValue::Mapping(sub),
                }
            }
        } else if *pos < lines.len()
            && lines[*pos].indent == expected_indent
            && (lines[*pos].content == "-" || lines[*pos].content.starts_with("- "))
        {
            // YAML allows sequence items at the same indentation as the mapping key.
            let seq = parse_sequence(lines, pos, expected_indent)?;
            YamlNode {
                line: key_line,
                value: YamlValue::Sequence(seq),
            }
        } else {
            YamlNode {
                line: key_line,
                value: YamlValue::Null,
            }
        };

        map.insert(key, val_node);
    }

    Ok(map)
}

fn parse_sequence(
    lines: &[SrcLine<'_>],
    pos: &mut usize,
    seq_indent: usize,
) -> Result<Vec<YamlNode>, FrontmatterError> {
    let mut items = Vec::new();

    while *pos < lines.len() {
        let cur = &lines[*pos];
        if cur.indent < seq_indent {
            break;
        }
        if cur.indent > seq_indent {
            return Err(FrontmatterError {
                line: cur.line_no,
                message: format!(
                    "unexpected sequence indentation {} (expected {})",
                    cur.indent, seq_indent
                ),
            });
        }
        if !(cur.content == "-" || cur.content.starts_with("- ")) {
            break;
        }

        let item_line = cur.line_no;
        let after_dash = cur.content.strip_prefix('-').unwrap_or("").trim();
        *pos += 1;

        if after_dash.is_empty() {
            if *pos < lines.len() && lines[*pos].indent > seq_indent {
                let child_indent = lines[*pos].indent;
                if lines[*pos].content == "-" || lines[*pos].content.starts_with("- ") {
                    let sub_seq = parse_sequence(lines, pos, child_indent)?;
                    items.push(YamlNode {
                        line: item_line,
                        value: YamlValue::Sequence(sub_seq),
                    });
                } else {
                    let sub_map = parse_mapping(lines, pos, child_indent)?;
                    items.push(YamlNode {
                        line: item_line,
                        value: YamlValue::Mapping(sub_map),
                    });
                }
            } else {
                items.push(YamlNode {
                    line: item_line,
                    value: YamlValue::Null,
                });
            }
        } else if looks_like_mapping_entry(after_dash) {
            let (first_key, first_rest) = split_key_value(after_dash, item_line)?;
            let mut item_map = BTreeMap::new();
            let first_val = if let Some(r) = first_rest {
                YamlNode {
                    line: item_line,
                    value: parse_inline_value(r.trim(), item_line)?,
                }
            } else {
                YamlNode {
                    line: item_line,
                    value: YamlValue::Null,
                }
            };
            item_map.insert(first_key, first_val);

            if *pos < lines.len() && lines[*pos].indent > seq_indent {
                let child_indent = lines[*pos].indent;
                let extra = parse_mapping(lines, pos, child_indent)?;
                for (k, v) in extra {
                    if item_map.contains_key(&k) {
                        return Err(FrontmatterError {
                            line: v.line,
                            message: format!("duplicate key '{k}' in sequence mapping item"),
                        });
                    }
                    item_map.insert(k, v);
                }
            }
            items.push(YamlNode {
                line: item_line,
                value: YamlValue::Mapping(item_map),
            });
        } else {
            items.push(YamlNode {
                line: item_line,
                value: parse_inline_value(after_dash, item_line)?,
            });
        }
    }

    Ok(items)
}

fn parse_block_scalar(
    lines: &[SrcLine<'_>],
    pos: &mut usize,
    parent_indent: usize,
    fold: bool,
    strip_trailing: bool,
) -> Result<String, FrontmatterError> {
    let mut parts: Vec<String> = Vec::new();
    let mut block_indent: Option<usize> = None;

    while *pos < lines.len() {
        let cur = &lines[*pos];
        if cur.indent <= parent_indent {
            break;
        }
        let base = *block_indent.get_or_insert(cur.indent);
        let extra_spaces = cur.indent.saturating_sub(base);
        let mut s = " ".repeat(extra_spaces);
        s.push_str(cur.content);
        parts.push(s);
        *pos += 1;
    }

    if parts.is_empty() {
        return Err(FrontmatterError {
            line: if *pos < lines.len() {
                lines[*pos].line_no
            } else {
                1
            },
            message: "block scalar '|' or '>' has no indented body lines".to_string(),
        });
    }

    let mut joined = if fold {
        parts.join(" ")
    } else {
        parts.join("\n")
    };
    if strip_trailing {
        joined = joined.trim_end().to_string();
    }
    Ok(joined)
}

fn split_key_value(line: &str, line_no: usize) -> Result<(String, Option<&str>), FrontmatterError> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut colon_idx = None;

    for (idx, ch) in line.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if in_double {
            match ch {
                '\\' => escape = true,
                '"' => in_double = false,
                _ => {}
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            ':' => {
                let next = line[idx + 1..].chars().next();
                if next.is_none() || next.is_some_and(|c| c == ' ') {
                    colon_idx = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }

    if in_single || in_double {
        return Err(FrontmatterError {
            line: line_no,
            message: "unclosed quote in YAML key".to_string(),
        });
    }

    let Some(idx) = colon_idx else {
        return Err(FrontmatterError {
            line: line_no,
            message: format!("expected 'key: value' mapping entry, found '{line}'"),
        });
    };

    let raw_key = line[..idx].trim();
    if raw_key.is_empty() {
        return Err(FrontmatterError {
            line: line_no,
            message: "YAML mapping key cannot be empty".to_string(),
        });
    }
    let key = unquote_scalar(raw_key, line_no)?;
    if key.is_empty() {
        return Err(FrontmatterError {
            line: line_no,
            message: "YAML mapping key cannot be empty".to_string(),
        });
    }

    let rest = line[idx + 1..].trim();
    if rest.is_empty() {
        Ok((key, None))
    } else {
        Ok((key, Some(rest)))
    }
}

fn looks_like_mapping_entry(s: &str) -> bool {
    split_key_value(s, 0).is_ok()
}

fn parse_inline_value(raw: &str, line_no: usize) -> Result<YamlValue, FrontmatterError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(YamlValue::Null);
    }

    if let Some(first) = trimmed.chars().next()
        && matches!(first, '&' | '*' | '!')
    {
        return Err(FrontmatterError {
            line: line_no,
            message: format!(
                "YAML anchors, aliases, and custom tags ('{first}') are not permitted"
            ),
        });
    }

    if trimmed.starts_with('[') {
        return parse_flow_sequence(trimmed, line_no);
    }

    if trimmed.starts_with('{') {
        return parse_flow_mapping(trimmed, line_no);
    }

    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        return Ok(YamlValue::String(unquote_scalar(trimmed, line_no)?));
    }

    match trimmed {
        "null" | "Null" | "NULL" | "~" => Ok(YamlValue::Null),
        "true" | "True" | "TRUE" => Ok(YamlValue::Bool(true)),
        "false" | "False" | "FALSE" => Ok(YamlValue::Bool(false)),
        _ => {
            if let Ok(i) = trimmed.parse::<i64>() {
                Ok(YamlValue::Integer(i))
            } else if let Ok(f) = trimmed.parse::<f64>()
                && f.is_finite()
            {
                Ok(YamlValue::Float(f))
            } else {
                Ok(YamlValue::String(trimmed.to_string()))
            }
        }
    }
}

fn parse_flow_sequence(raw: &str, line_no: usize) -> Result<YamlValue, FrontmatterError> {
    if !raw.ends_with(']') {
        return Err(FrontmatterError {
            line: line_no,
            message: "unclosed inline YAML list '['".to_string(),
        });
    }
    let inner = raw[1..raw.len() - 1].trim();
    if inner.is_empty() {
        return Ok(YamlValue::Sequence(Vec::new()));
    }
    let parts = split_flow_items(inner, line_no)?;
    let mut items = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() {
            return Err(FrontmatterError {
                line: line_no,
                message: "empty element in inline YAML list".to_string(),
            });
        }
        items.push(YamlNode {
            line: line_no,
            value: parse_inline_value(&part, line_no)?,
        });
    }
    Ok(YamlValue::Sequence(items))
}

fn parse_flow_mapping(raw: &str, line_no: usize) -> Result<YamlValue, FrontmatterError> {
    if !raw.ends_with('}') {
        return Err(FrontmatterError {
            line: line_no,
            message: "unclosed inline YAML map '{'".to_string(),
        });
    }
    let inner = raw[1..raw.len() - 1].trim();
    if inner.is_empty() {
        return Ok(YamlValue::Mapping(BTreeMap::new()));
    }
    let parts = split_flow_items(inner, line_no)?;
    let mut map = BTreeMap::new();
    for part in parts {
        let (k, rest) = split_key_value(&part, line_no)?;
        if map.contains_key(&k) {
            return Err(FrontmatterError {
                line: line_no,
                message: format!("duplicate key '{k}' in inline YAML map"),
            });
        }
        let val = match rest {
            Some(r) => parse_inline_value(r, line_no)?,
            None => YamlValue::Null,
        };
        map.insert(
            k,
            YamlNode {
                line: line_no,
                value: val,
            },
        );
    }
    Ok(YamlValue::Mapping(map))
}

fn split_flow_items(inner: &str, line_no: usize) -> Result<Vec<String>, FrontmatterError> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut depth_bracket = 0usize;
    let mut depth_brace = 0usize;

    for ch in inner.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if in_double {
            current.push(ch);
            if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_double = true;
                current.push(ch);
            }
            '\'' => {
                in_single = true;
                current.push(ch);
            }
            '[' => {
                depth_bracket += 1;
                current.push(ch);
            }
            ']' => {
                if depth_bracket == 0 {
                    return Err(FrontmatterError {
                        line: line_no,
                        message: "unexpected ']' in YAML list".to_string(),
                    });
                }
                depth_bracket -= 1;
                current.push(ch);
            }
            '{' => {
                depth_brace += 1;
                current.push(ch);
            }
            '}' => {
                if depth_brace == 0 {
                    return Err(FrontmatterError {
                        line: line_no,
                        message: "unexpected '}' in YAML map".to_string(),
                    });
                }
                depth_brace -= 1;
                current.push(ch);
            }
            ',' if depth_bracket == 0 && depth_brace == 0 => {
                items.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }

    if in_single || in_double || depth_bracket != 0 || depth_brace != 0 {
        return Err(FrontmatterError {
            line: line_no,
            message: "unclosed delimiter or quote in inline YAML expression".to_string(),
        });
    }

    items.push(current.trim().to_string());
    Ok(items)
}

fn unquote_scalar(raw: &str, line_no: usize) -> Result<String, FrontmatterError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        if trimmed.len() < 2 || !trimmed.ends_with('"') {
            return Err(FrontmatterError {
                line: line_no,
                message: "unclosed double-quoted string".to_string(),
            });
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => {
                        return Err(FrontmatterError {
                            line: line_no,
                            message: "trailing backslash in double-quoted string".to_string(),
                        });
                    }
                }
            } else {
                out.push(ch);
            }
        }
        Ok(out)
    } else if trimmed.starts_with('\'') {
        if trimmed.len() < 2 || !trimmed.ends_with('\'') {
            return Err(FrontmatterError {
                line: line_no,
                message: "unclosed single-quoted string".to_string(),
            });
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        Ok(inner.replace("''", "'"))
    } else {
        Ok(trimmed.to_string())
    }
}

fn strip_inline_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    let mut prev_ws = true;

    for (idx, ch) in line.char_indices() {
        if escape {
            escape = false;
            prev_ws = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_double = false;
            }
            prev_ws = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            prev_ws = false;
            continue;
        }
        match ch {
            '"' => {
                in_double = true;
                prev_ws = false;
            }
            '\'' => {
                in_single = true;
                prev_ws = false;
            }
            '#' if prev_ws => {
                return &line[..idx];
            }
            c => prev_ws = c.is_whitespace(),
        }
    }
    line
}

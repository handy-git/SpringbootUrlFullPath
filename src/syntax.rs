use openidea_plugin::{Position, Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Ident,
    String,
    Number,
    Symbol,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Token {
    pub fn is_symbol(&self, symbol: &str) -> bool {
        self.kind == TokenKind::Symbol && self.text == symbol
    }
}

#[derive(Clone, Debug)]
pub struct AnnotationAttribute {
    pub name: String,
    pub strings: Vec<String>,
    pub tokens: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub start_token: usize,
    pub end_token: usize,
    pub attributes: Vec<AnnotationAttribute>,
}

impl Annotation {
    pub fn short_name(&self) -> &str {
        self.name.rsplit('.').next().unwrap_or(&self.name)
    }

    pub fn attribute_strings(&self, name: &str) -> Option<Vec<String>> {
        let attribute = self.attributes.iter().find(|attribute| attribute.name == name)?;
        Some(attribute.strings.clone())
    }

    pub fn code_lens_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for name in ["path", "value"] {
            if let Some(values) = self.attribute_strings(name) {
                paths.extend(values);
            }
        }
        paths.retain(|path| !path.is_empty());
        deduplicate(&mut paths);
        paths
    }

    pub fn primary_paths(&self) -> Vec<String> {
        let mut paths = self
            .attribute_strings("value")
            .filter(|values| !values.is_empty())
            .or_else(|| self.attribute_strings("path").filter(|values| !values.is_empty()))
            .unwrap_or_default();
        paths.retain(|path| !path.is_empty());
        deduplicate(&mut paths);
        paths
    }

    pub fn is_request_body(&self) -> bool {
        self.short_name() == "RequestBody"
    }
}

pub fn lex(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < text.len() {
        let ch = char_at(text, index);
        if ch.is_whitespace() {
            index += ch.len_utf8();
            continue;
        }
        if text[index..].starts_with("//") {
            index = skip_line_comment(text, index);
            continue;
        }
        if text[index..].starts_with("/*") {
            index = skip_block_comment(text, index);
            continue;
        }
        if text[index..].starts_with("\"\"\"") {
            let (end, value) = read_string(text, index, true);
            tokens.push(Token { kind: TokenKind::String, start: index, end, text: value });
            index = end;
            continue;
        }
        if ch == '"' {
            let (end, value) = read_string(text, index, false);
            tokens.push(Token { kind: TokenKind::String, start: index, end, text: value });
            index = end;
            continue;
        }
        if ch == '\'' {
            index = skip_char_literal(text, index);
            continue;
        }
        if ch == '`' {
            let (end, close) = text[index + 1..]
                .find('`')
                .map_or((text.len(), text.len()), |offset| {
                    let close = index + offset + 1;
                    (close + 1, close)
                });
            let value = text[index + 1..close].to_owned();
            tokens.push(Token { kind: TokenKind::Ident, start: index, end, text: value });
            index = end;
            continue;
        }
        if is_ident_start(ch) {
            let start = index;
            index += ch.len_utf8();
            while index < text.len() {
                let current = char_at(text, index);
                if !is_ident_continue(current) {
                    break;
                }
                index += current.len_utf8();
            }
            tokens.push(Token {
                kind: TokenKind::Ident,
                start,
                end: index,
                text: text[start..index].to_owned(),
            });
            continue;
        }
        if ch.is_ascii_digit() {
            let start = index;
            index += ch.len_utf8();
            while index < text.len() {
                let current = char_at(text, index);
                if !(current.is_ascii_alphanumeric() || matches!(current, '_' | '.')) {
                    break;
                }
                index += current.len_utf8();
            }
            tokens.push(Token {
                kind: TokenKind::Number,
                start,
                end: index,
                text: text[start..index].to_owned(),
            });
            continue;
        }
        let mut symbol = ch.to_string();
        for candidate in ["...", "::", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "?.", "?:", "+=", "-=", "*=", "/=", "%=", "++", "--"] {
            if text[index..].starts_with(candidate) {
                symbol = candidate.to_owned();
                break;
            }
        }
        let end = index + symbol.len();
        tokens.push(Token { kind: TokenKind::Symbol, start: index, end, text: symbol });
        index = end;
    }
    tokens
}

pub fn parse_annotations(tokens: &[Token]) -> Vec<Annotation> {
    let mut annotations = Vec::new();
    let mut index = 0;
    while index + 1 < tokens.len() {
        if !tokens[index].is_symbol("@") || tokens[index + 1].kind != TokenKind::Ident {
            index += 1;
            continue;
        }
        if tokens[index + 1].text == "interface" {
            index += 1;
            continue;
        }
        let mut cursor = index + 1;
        if cursor + 2 < tokens.len()
            && tokens[cursor + 1].is_symbol(":")
            && tokens[cursor + 2].kind == TokenKind::Ident
        {
            cursor += 2;
        }
        let mut name = tokens[cursor].text.clone();
        while cursor + 2 < tokens.len()
            && tokens[cursor + 1].is_symbol(".")
            && tokens[cursor + 2].kind == TokenKind::Ident
        {
            name.push('.');
            name.push_str(&tokens[cursor + 2].text);
            cursor += 2;
        }
        let mut end_token = cursor;
        let mut attributes = Vec::new();
        if cursor + 1 < tokens.len() && tokens[cursor + 1].is_symbol("(")
            && let Some(close) = find_matching(tokens, cursor + 1, &[], "(", ")")
        {
            attributes = parse_annotation_attributes(tokens, cursor + 2, close);
            end_token = close;
        }
        annotations.push(Annotation {
            name,
            start: tokens[index].start,
            end: tokens[end_token].end,
            start_token: index,
            end_token,
            attributes,
        });
        index = end_token + 1;
    }
    annotations
}

pub fn annotation_coverage(tokens: &[Token], annotations: &[Annotation]) -> (Vec<bool>, Vec<Option<usize>>) {
    let mut covered = vec![false; tokens.len()];
    let mut annotation_at = vec![None; tokens.len()];
    for (annotation_index, annotation) in annotations.iter().enumerate() {
        annotation_at[annotation.start_token] = Some(annotation_index);
        for token_index in annotation.start_token..=annotation.end_token {
            covered[token_index] = true;
        }
    }
    (covered, annotation_at)
}

pub fn find_matching(
    tokens: &[Token],
    open_index: usize,
    covered: &[bool],
    open: &str,
    close: &str,
) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open_index) {
        if covered.get(index).copied().unwrap_or(false) {
            continue;
        }
        if token.is_symbol(open) {
            depth += 1;
        } else if token.is_symbol(close) {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

pub fn split_top_level_ranges(
    tokens: &[Token],
    start: usize,
    end: usize,
    covered: &[bool],
) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut segment_start = start;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut angle = 0usize;
    if start >= end {
        return ranges;
    }
    for index in start..end {
        if covered.get(index).copied().unwrap_or(false) {
            continue;
        }
        let token = &tokens[index];
        match token.text.as_str() {
            "(" if token.kind == TokenKind::Symbol => paren += 1,
            ")" if token.kind == TokenKind::Symbol => paren = paren.saturating_sub(1),
            "[" if token.kind == TokenKind::Symbol => bracket += 1,
            "]" if token.kind == TokenKind::Symbol => bracket = bracket.saturating_sub(1),
            "{" if token.kind == TokenKind::Symbol => brace += 1,
            "}" if token.kind == TokenKind::Symbol => brace = brace.saturating_sub(1),
            "<" if token.kind == TokenKind::Symbol => angle += 1,
            ">" if token.kind == TokenKind::Symbol => angle = angle.saturating_sub(1),
            "," if token.kind == TokenKind::Symbol && paren == 0 && bracket == 0 && brace == 0 && angle == 0 => {
                ranges.push((segment_start, index));
                segment_start = index + 1;
            }
            _ => {}
        }
    }
    ranges.push((segment_start, end));
    ranges
}

pub fn render_tokens(tokens: &[Token], indices: &[usize]) -> String {
    let mut rendered = String::new();
    for index in indices {
        let token = &tokens[*index];
        if token.is_symbol("?") {
            continue;
        }
        if token.is_symbol("...") {
            rendered.push_str("[]");
            continue;
        }
        if token.kind == TokenKind::Ident || token.kind == TokenKind::Number {
            rendered.push_str(&token.text);
        } else if token.kind == TokenKind::Symbol
            && matches!(token.text.as_str(), "." | "<" | ">" | "[" | "]" | "," | "?" | "&")
        {
            rendered.push_str(&token.text);
        }
    }
    rendered
}

pub fn type_base_name(type_name: &str) -> String {
    let without_generics = type_name.split('<').next().unwrap_or(type_name);
    without_generics
        .trim()
        .trim_end_matches("[]")
        .trim_end_matches('?')
        .rsplit('.')
        .next()
        .unwrap_or(without_generics)
        .to_owned()
}

pub fn position_at(text: &str, byte: usize) -> Position {
    openidea_plugin::text::position(text, byte)
}

pub fn range_for_bytes(text: &str, start: usize, end: usize) -> Range {
    let start = start.min(text.len());
    let end = end.min(text.len()).max(start);
    Range::new(position_at(text, start), position_at(text, end))
}

pub fn full_line_range(text: &str, line: u32) -> Option<Range> {
    let mut line_start = 0usize;
    for _ in 0..line {
        line_start += text[line_start..].find('\n')? + 1;
    }
    let line_end = text[line_start..].find('\n').map_or(text.len(), |offset| line_start + offset);
    let character = text[line_start..line_end].chars().map(|ch| ch.len_utf16() as u32).sum();
    Some(Range::new(Position::new(line, 0), Position::new(line, character)))
}

pub fn deduplicate(values: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

fn parse_annotation_attributes(tokens: &[Token], start: usize, end: usize) -> Vec<AnnotationAttribute> {
    let empty = vec![false; tokens.len()];
    split_top_level_ranges(tokens, start, end, &empty)
        .into_iter()
        .filter_map(|(segment_start, segment_end)| {
            if segment_start >= segment_end {
                return None;
            }
            let mut value_start = segment_start;
            let mut name = "value".to_owned();
            if segment_end - segment_start >= 2
                && tokens[segment_start].kind == TokenKind::Ident
                && tokens[segment_start + 1].is_symbol("=")
            {
                name = tokens[segment_start].text.clone();
                value_start = segment_start + 2;
            }
            let strings = (value_start..segment_end)
                .filter_map(|index| {
                    let token = &tokens[index];
                    (token.kind == TokenKind::String).then(|| token.text.clone())
                })
                .collect();
            let tokens = (value_start..segment_end)
                .filter(|index| !empty[*index])
                .map(|index| tokens[index].text.clone())
                .collect();
            Some(AnnotationAttribute { name, strings, tokens })
        })
        .collect()
}

fn char_at(text: &str, index: usize) -> char {
    text[index..].chars().next().unwrap_or('\0')
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    is_ident_start(ch) || ch.is_alphanumeric()
}

fn skip_line_comment(text: &str, start: usize) -> usize {
    text[start..].find('\n').map_or(text.len(), |offset| start + offset + 1)
}

fn skip_block_comment(text: &str, start: usize) -> usize {
    text[start + 2..].find("*/").map_or(text.len(), |offset| start + 2 + offset + 2)
}

fn skip_char_literal(text: &str, start: usize) -> usize {
    let mut index = start + 1;
    while index < text.len() {
        let ch = char_at(text, index);
        index += ch.len_utf8();
        if ch == '\\' && index < text.len() {
            index += char_at(text, index).len_utf8();
        } else if ch == '\'' {
            break;
        }
    }
    index
}

fn read_string(text: &str, start: usize, triple: bool) -> (usize, String) {
    if triple {
        let content_start = start + 3;
        let Some(offset) = text[content_start..].find("\"\"\"") else {
            return (text.len(), text[content_start..].to_owned());
        };
        let content_end = content_start + offset;
        return (content_end + 3, text[content_start..content_end].to_owned());
    }
    let mut value = String::new();
    let mut index = start + 1;
    while index < text.len() {
        let ch = char_at(text, index);
        if ch == '"' {
            return (index + 1, value);
        }
        if ch != '\\' {
            value.push(ch);
            index += ch.len_utf8();
            continue;
        }
        index += 1;
        if index >= text.len() {
            break;
        }
        let escaped = char_at(text, index);
        index += escaped.len_utf8();
        match escaped {
            'n' => value.push('\n'),
            'r' => value.push('\r'),
            't' => value.push('\t'),
            'b' => value.push('\u{8}'),
            'f' => value.push('\u{c}'),
            '"' => value.push('"'),
            '\\' => value.push('\\'),
            'u' => {
                if let Some(code) = text
                    .get(index..)
                    .and_then(|rest| rest.get(..4))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    && let Some(character) = char::from_u32(code)
                {
                    value.push(character);
                    index += 4;
                } else {
                    value.push('u');
                }
            }
            other => value.push(other),
        }
    }
    (text.len(), value)
}

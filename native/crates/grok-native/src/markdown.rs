//! Port of `renderer/markdown.js`.
//! The renderer draws these blocks directly. Nothing is turned into HTML.

use regex::Regex;
use std::sync::LazyLock;

// The same path alphabet as the renderer, including Windows separators and combining marks.
static PROSE_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"(?:[A-Za-z]:[\\/][\p{L}\p{N}\p{M}_.%-]+(?:[\\/][\p{L}\p{N}\p{M}_.%-]+)*|(?:\.{1,2})?[\\/][\p{L}\p{N}\p{M}_.%-]+(?:[\\/][\p{L}\p{N}\p{M}_.%-]+)*|[\p{L}\p{N}\p{M}_.%-]+(?:[\\/][\p{L}\p{N}\p{M}_.%-]+)+)\.[A-Za-z0-9]{1,10}"
).unwrap());
static LITERAL_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"^(?:[A-Za-z]:)?[\\/]?[\p{L}\p{N}\p{M}_ .()%-]+(?:[\\/][\p{L}\p{N}\p{M}_ .()%-]+)*\.[A-Za-z0-9]{1,10}$"
).unwrap());
static ROOTED_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"^(?:[A-Za-z]:[\\/]|[\\/]|\.{1,2}[\\/])[\p{L}\p{N}\p{M}_ .()-]+(?:[\\/][\p{L}\p{N}\p{M}_ .()-]+)*[\\/]?$"
).unwrap());
static LINE_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?::\d+(?::\d+)?|#[Ll]\d+(?:-[Ll]?\d+)?)$").unwrap());
static BARE_DOMAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"(?i)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}(?::[0-9]{1,5})?(?:[/?#][a-z0-9%._~:/?#\[\]@!$&'()+,;=-]*)?"
).unwrap());

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget { File(String), Url(std::sync::Arc<str>) }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub target: Option<LinkTarget>,
}
impl Span {
    pub fn plain(text: String) -> Self { Self { text, ..Self::default() } }
    pub fn file(path: String) -> Self { Self { target: Some(LinkTarget::File(path.clone())), ..Self::plain(path) } }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fence {
    pub lang: String,
    pub path: String,
    pub start: String,
    pub end: String,
    pub code: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListRow { pub depth: usize, pub number: Option<usize>, pub spans: Vec<Span> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading { level: u8, spans: Vec<Span> },
    List(Vec<ListRow>),
    Quote(Vec<Block>),
    Rule,
    Fence(Fence),
    Table { header: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>> },
}

enum SourceLine {
    Text(String),
    Fence(usize),
}

pub fn parse(text: &str) -> Vec<Block> { parse_depth(text, 0) }

#[derive(Default)]
pub(crate) struct FenceState(Option<(u8, usize)>);

impl FenceState {
    pub(crate) fn is_open(&self) -> bool { self.0.is_some() }

    pub(crate) fn advance(&mut self, line: &str) {
        let marker = line.trim_start_matches(' ');
        if line.len() - marker.len() > 3 { return; }
        let Some(&symbol @ (b'`' | b'~')) = marker.as_bytes().first() else { return; };
        let length = marker.bytes().take_while(|&byte| byte == symbol).count();
        if let Some((opening, minimum)) = self.0 {
            if symbol == opening && length >= minimum && marker[length..].trim().is_empty() {
                self.0 = None;
            }
        } else if length >= 3 && (symbol == b'~' || !marker[length..].contains('`')) {
            self.0 = Some((symbol, length));
        }
    }
}

pub(crate) fn compact_blank_lines(text: &str) -> String {
    let mut fence = FenceState::default();
    let mut lines = Vec::new();
    let mut blanks = 0;
    let mut previous_indented = false;
    for line in text.lines() {
        if !fence.is_open() && line.trim().is_empty() {
            blanks += 1;
            continue;
        }
        let unindented = line.trim_start_matches(' ');
        let indented = line.len() - unindented.len() >= 4 || unindented.starts_with('\t');
        if !lines.is_empty() {
            let gap = if previous_indented && indented { blanks } else { blanks.min(1) };
            lines.extend(std::iter::repeat_n("", gap));
        }
        lines.push(line);
        fence.advance(line);
        previous_indented = indented;
        blanks = 0;
    }
    lines.join("\n")
}

/// Blank lines outside fenced code separate independent top-level blocks.
pub fn closed_prefix_end(text: &str) -> usize {
    let mut fenced = false;
    let mut offset = 0;
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        if !line.ends_with('\n') { break; }
        offset += line.len();
        if is_fence_marker(line) { fenced = !fenced; }
        if !fenced && line.trim().is_empty() { end = offset; }
    }
    end
}

fn parse_depth(text: &str, depth: usize) -> Vec<Block> {
    if depth >= 32 { return vec![Block::Paragraph(inline(text))]; }
    let raw = text.replace("\r\n", "\n");
    if raw.is_empty() {
        return Vec::new();
    }
    let (lines, fences) = extract_fences(&raw);
    let mut blocks = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        match &lines[index] {
            SourceLine::Fence(fence_index) => {
                flush_paragraph(&mut paragraph, &mut blocks);
                if let Some(fence) = fences.get(*fence_index) {
                    blocks.push(Block::Fence(fence.clone()));
                }
                index += 1;
            }
            SourceLine::Text(line) if line.trim().is_empty() => {
                flush_paragraph(&mut paragraph, &mut blocks);
                index += 1;
            }
            SourceLine::Text(line) if line.trim_start().strip_prefix('|')
                .is_some_and(|rest| rest.char_indices().any(|(i, ch)| i > 0 && ch == '|')) => {
                let mut table_lines = Vec::new();
                while index < lines.len() {
                    match &lines[index] {
                        SourceLine::Text(row) if row.trim_start().starts_with('|') => {
                            table_lines.push(row.clone());
                            index += 1;
                        }
                        _ => break,
                    }
                }
                if let Some(table) = render_table(&table_lines) {
                    flush_paragraph(&mut paragraph, &mut blocks);
                    blocks.push(table);
                } else {
                    paragraph.extend(table_lines);
                }
            }
            SourceLine::Text(line) if is_bullet(line) || is_ordered(line) => {
                flush_paragraph(&mut paragraph, &mut blocks);
                let mut rows = Vec::new();
                let mut levels: Vec<(usize, bool, usize)> = Vec::new(); // indentation, ordered, number
                while let Some(SourceLine::Text(row)) = lines.get(index) {
                    let ordered = is_ordered(row);
                    if !ordered && !is_bullet(row) { break; }
                    let indent = row.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
                    while levels.last().is_some_and(|(col,_,_)| *col > indent) { levels.pop(); }
                    if levels.last().is_none_or(|(col,_,_)| *col != indent) { levels.push((indent, ordered, 0)); }
                    let depth = levels.len() - 1;
                    let (_, kind, count) = levels.last_mut().unwrap();
                    if *kind != ordered { *kind = ordered; *count = 0; }
                    *count += 1;
                    let body = if ordered { strip_ordered(row) } else { strip_bullet(row) };
                    rows.push(ListRow { depth, number: ordered.then_some(*count), spans: inline(&body) }); index += 1;
                }
                blocks.push(Block::List(rows));
            }
            SourceLine::Text(line) if heading_of(line).is_some() => {
                flush_paragraph(&mut paragraph, &mut blocks);
                let (level, body) = heading_of(line).unwrap();
                blocks.push(Block::Heading { level, spans: inline(body) });
                index += 1;
            }
            SourceLine::Text(line) if line.starts_with('>') => {
                flush_paragraph(&mut paragraph, &mut blocks);
                let mut quoted = Vec::new();
                while index < lines.len() {
                    if let SourceLine::Text(row) = &lines[index] {
                        if row.starts_with('>') {
                            let rest = row.strip_prefix("> ").or_else(|| row.strip_prefix('>')).unwrap_or(row);
                            quoted.push(rest.to_string());
                            index += 1;
                            continue;
                        }
                    }
                    break;
                }
                blocks.push(Block::Quote(parse_depth(&quoted.join("\n"), depth+1)));
            }
            SourceLine::Text(line) if is_rule(line) => {
                flush_paragraph(&mut paragraph, &mut blocks);
                blocks.push(Block::Rule);
                index += 1;
            }
            SourceLine::Text(line) => {
                paragraph.push(line.clone());
                index += 1;
            }
        }
    }
    flush_paragraph(&mut paragraph, &mut blocks);
    blocks
}

#[allow(dead_code)]
pub fn looks_like_markdown(text: &str) -> bool {
    let mut previous = '\n';
    let chars: Vec<char> = text.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        if previous == '\n' && *ch == '#' {
            let hashes = chars[index..].iter().take_while(|item| **item == '#').count();
            if (1..=6).contains(&hashes) && chars.get(index + hashes) == Some(&' ') {
                return true;
            }
        }
        if previous == '\n' && chars[index..].starts_with(&['`', '`', '`']) {
            return true;
        }
        if previous == '\n' {
            let rest: String = chars[index..].iter().collect();
            if is_bullet(&rest) || is_ordered(&rest) || rest.starts_with("> ") || rest.starts_with('>') {
                return true;
            }
            if rest.contains('|') && rest.trim_start().starts_with('|') {
                return true;
            }
        }
        previous = *ch;
    }
    text.contains("**") || text.contains("__") || text.contains('`')
}

pub fn is_local_file_path(value: &str) -> bool {
    let text = value.trim();
    LITERAL_PATH.is_match(text) && has_letter_extension(text)
}

fn file_reference(value: &str) -> Option<&str> {
    let value = value.trim();
    let path = LINE_SUFFIX.find(value).map_or(value, |suffix| &value[..suffix.start()]);
    (is_local_file_path(path) || ROOTED_PATH.is_match(path)).then_some(path)
}

fn has_letter_extension(text: &str) -> bool {
    text.rsplit_once('.').is_some_and(|(_, ext)| ext.bytes().any(|byte| byte.is_ascii_alphabetic()))
}

fn flush_paragraph(paragraph: &mut Vec<String>, blocks: &mut Vec<Block>) {
    if paragraph.is_empty() {
        return;
    }
    let text = paragraph.join("\n");
    paragraph.clear();
    blocks.push(Block::Paragraph(inline(&text)));
}

fn extract_fences(raw: &str) -> (Vec<SourceLine>, Vec<Fence>) {
    let source: Vec<&str> = raw.split('\n').collect();
    let mut lines = Vec::new();
    let mut fences = Vec::new();
    let mut index = 0;
    while index < source.len() {
        if let Some(info) = fence_open(source[index]) {
            let mut body = Vec::new();
            index += 1;
            while index < source.len() && !is_fence_marker(source[index]) {
                body.push(source[index]);
                index += 1;
            }
            if index < source.len() && is_fence_marker(source[index]) {
                index += 1;
            }
            let fence_index = fences.len();
            fences.push(render_fence(info, &body.join("\n")));
            lines.push(SourceLine::Fence(fence_index));
            continue;
        }
        lines.push(SourceLine::Text(source[index].to_string()));
        index += 1;
    }
    (lines, fences)
}

fn is_fence_marker(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    let spaces = line.len() - trimmed.len();
    spaces <= 3 && trimmed.starts_with("```")
}

fn fence_open(line: &str) -> Option<&str> {
    if !is_fence_marker(line) {
        return None;
    }
    let trimmed = line.trim_start();
    Some(&trimmed[3..])
}

fn render_fence(info: &str, code: &str) -> Fence {
    let raw = info.trim();
    if let Some((start, end, path)) = parse_cite(raw) {
        let lang = extension_of(&path);
        return Fence {
            lang,
            path,
            start,
            end,
            code: code.strip_suffix('\n').unwrap_or(code).to_string(),
        };
    }
    let lang = raw.split_whitespace().next().unwrap_or("").to_string();
    Fence {
        lang,
        path: String::new(),
        start: String::new(),
        end: String::new(),
        code: code.strip_suffix('\n').unwrap_or(code).to_string(),
    }
}

fn parse_cite(raw: &str) -> Option<(String, String, String)> {
    let (start, rest) = raw.split_once(':')?;
    if start.is_empty() || !start.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let (end, path) = rest.split_once(':')?;
    if end.is_empty() || !end.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    Some((start.to_string(), end.to_string(), path.to_string()))
}

fn extension_of(path: &str) -> String {
    match split_extension(path) {
        Some((_, ext)) if !ext.is_empty() && ext.chars().all(|ch| ch.is_ascii_alphanumeric()) => ext.to_string(),
        _ => String::new(),
    }
}

// Keep marker positions until they pair. Unfinished streaming output stays literal;
// closed styles can overlap code, local paths and several parts of a link label.
static CODE_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\n]+)`").unwrap());
static LINK_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\[\]\n]+)\]\((<[^<>\n]+>|(?:[^()\n]+|\([^()\n]*\))+)\)").unwrap());

fn link_destination(value: &str) -> Option<LinkTarget> {
    let value = value.trim();
    let value = value.strip_prefix('<').and_then(|value| value.strip_suffix('>')).unwrap_or(value);
    if is_http_url(value) {
        return Some(LinkTarget::Url(value.into()));
    }
    if let Some(url) = domain_url(value) { return Some(LinkTarget::Url(url)); }
    // Markdown destinations may percent-encode spaces in a local filename.
    if value.contains("%20") && matches!(crate::sessions::display_session_paths(value), std::borrow::Cow::Borrowed(_)) {
        let decoded = value.replace("%20", " ");
        if let Some(path) = file_reference(&decoded) { return Some(LinkTarget::File(path.into())); }
    }
    file_reference(value).map(|path| LinkTarget::File(path.into()))
}

pub fn is_http_url(value: &str) -> bool {
    !value.contains('\\') && !value.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        && url::Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        && value.split_once("://").is_some_and(|(_, rest)| !rest.starts_with('/'))
}

fn domain_url(value: &str) -> Option<std::sync::Arc<str>> {
    let host = value.split(['/', '?', '#', ':']).next()?;
    let (labels, suffix) = host.rsplit_once('.')?;
    // Restrict automatic links to common web suffixes so filenames such as notes.md
    // and config.json keep their existing local-file behavior.
    if !matches!(suffix.to_ascii_lowercase().as_str(), "com" | "org" | "net" | "edu" | "gov" | "mil"
        | "info" | "biz" | "io" | "ai" | "app" | "dev" | "xyz" | "cloud" | "site" | "online"
        | "cn" | "hk" | "tw" | "uk" | "us" | "de" | "fr" | "jp" | "kr" | "ca" | "au" | "nz"
        | "sg" | "in" | "co" | "eu" | "ch" | "nl" | "ru" | "br") || labels.is_empty()
        || !BARE_DOMAIN.find(value).is_some_and(|m| m.start() == 0 && m.end() == value.len()) {
        return None;
    }
    let url = format!("https://{value}");
    is_http_url(&url).then(|| url.into())
}

fn inline(text: &str) -> Vec<Span> { inline_runs(text, true) }

fn inline_runs(text: &str, links: bool) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut open: Vec<(u8, usize, usize)> = Vec::new(); // marker, width, span index
    let mut codes = CODE_TOKEN.find_iter(text).peekable();
    let mut anchors = LINK_TOKEN.captures_iter(text).filter_map(|capture| {
        link_destination(capture.get(2)?.as_str()).map(|target| (capture, target))
    }).peekable();
    let (mut i, mut plain) = (0, 0);
    let flush = |s: &mut Vec<Span>, start: usize, end: usize| { if start < end { s.push(Span::plain(text[start..end].to_owned())); } };
    while i < text.len() {
        while codes.peek().is_some_and(|m| m.start() < i) { codes.next(); }
        while anchors.peek().is_some_and(|(m, _)| m.get(0).unwrap().start() < i) { anchors.next(); }
        let ch = text.as_bytes()[i];
        if ch == b'\\' && text.as_bytes().get(i + 1).is_some_and(|c| matches!(c, b'*' | b'_' | b'`' | b'[' | b']')) {
            flush(&mut spans, plain, i); spans.push(Span::plain(text[i+1..i+2].into())); i += 2;
        } else if let Some(m) = codes.next_if(|m| m.start() == i) {
            flush(&mut spans, plain, i);
            let value = &text[i+1..m.end()-1];
            let mut span = Span::plain(value.into());
            if links { span.target = link_destination(value); }
            span.code = true; spans.push(span); i = m.end();
        } else if let Some((m, target)) = anchors.next_if(|(m, _)| links && m.get(0).unwrap().start() == i) {
            flush(&mut spans, plain, i);
            for mut span in inline_runs(&m[1], false) {
                span.target = Some(target.clone()); spans.push(span);
            }
            i = m.get(0).unwrap().end();
        } else if ch == b'*' || ch == b'_' {
            let count = text.as_bytes()[i..].iter().take_while(|c| **c == ch).count();
            let end = i + count;
            let prev = text[..i].chars().next_back(); let next = text[end..].chars().next();
            if count > 3 || (ch == b'_' && prev.is_some_and(char::is_alphanumeric) && next.is_some_and(char::is_alphanumeric)) { i = end; continue; }
            flush(&mut spans, plain, i);
            let mut left = count;
            // Strong spans in the original renderer also allow a trailing space.
            if prev.is_some_and(|c| !c.is_whitespace()) || (count == 2 && next.is_none_or(|c| !c.is_alphanumeric())) {
                while let Some((marker, remaining, pos)) = open.last_mut() {
                    if *marker != ch || left == 0 { break; }
                    let width = left.min(*remaining).min(2);
                    left -= width; *remaining -= width;
                    spans[*pos].text.truncate(*remaining);
                    for span in &mut spans[*pos+1..] { if width == 2 { span.bold = true; } else { span.italic = true; } }
                    if *remaining == 0 { open.pop(); }
                }
            }
            if left > 0 {
                if open.len() < 32 && next.is_some_and(|c| !c.is_whitespace()) { open.push((ch, left, spans.len())); }
                spans.push(Span::plain(text[i..i+left].to_owned()));
            }
            i = end;
        } else if let Some(mut end) = links.then(|| bare_url_end(text, i)).flatten() {
            if let Some((b'_', n, _)) = open.last() {
                if text[i..end].ends_with(&"_".repeat(*n)) { end -= n; }
            }
            flush(&mut spans, plain, i);
            let href = text[i..end].to_owned();
            let target = is_http_url(&href).then(|| LinkTarget::Url(href.as_str().into()));
            spans.push(Span { target, ..Span::plain(href) }); i = end;
        } else { i += text[i..].chars().next().unwrap().len_utf8(); continue; }
        plain = i;
    }
    flush(&mut spans, plain, text.len());
    spans.retain(|s| !s.text.is_empty());
    if spans.is_empty() { spans.push(Span::default()); }
    if links { link_prose_paths(spans) } else { spans }
}

fn link_prose_paths(spans: Vec<Span>) -> Vec<Span> {
    let mut out = Vec::new();
    for span in spans {
        if span.code || span.target.is_some() { out.push(span); continue; }
        let part = |s: &str| Span { text: s.into(), bold: span.bold, italic: span.italic, ..Span::default() };
        let mut sites = BARE_DOMAIN.find_iter(&span.text).filter_map(|m| {
            if !lookbehind_ok(&span.text, m.start()) || span.text[..m.start()].ends_with('@') {
                return None;
            }
            let after = &span.text[m.end()..];
            if after.starts_with(|ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '\\'))
                || after.strip_prefix('.').is_some_and(|next| next.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_')) {
                return None;
            }
            let label = m.as_str().trim_end_matches(is_url_trail);
            domain_url(label).map(|url| (m.start(), m.start() + label.len(), LinkTarget::Url(url)))
        }).peekable();
        let mut files = PROSE_PATH.find_iter(&span.text)
            .filter(|m| lookbehind_ok(&span.text, m.start()) && has_letter_extension(m.as_str()))
            .map(|m| (m.start(), m.end(), LinkTarget::File(m.as_str().into()))).peekable();
        let mut start = 0;
        while sites.peek().is_some() || files.peek().is_some() {
            let next = match (sites.peek(), files.peek()) {
                (Some(site), Some(file)) if file.0 < site.0 => files.next(),
                (Some(_), _) => sites.next(),
                _ => files.next(),
            };
            let Some((left, right, target)) = next else { break; };
            if left < start { continue; }
            if start < left { out.push(part(&span.text[start..left])); }
            out.push(Span { target: Some(target), ..part(&span.text[left..right]) });
            start = right;
        }
        if start == 0 { out.push(span); } else if start < span.text.len() { out.push(part(&span.text[start..])); }
    }
    out
}

fn bare_url_end(text: &str, index: usize) -> Option<usize> {
    let rest = &text[index..];
    if !rest.get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
        && !rest.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://")) {
        return None;
    }
    if index > 0 {
        let prev = text[..index].chars().next_back().unwrap();
        if matches!(prev, '"' | '\'' | '>' | '=') {
            return None;
        }
    }
    let mut end = 0;
    for (offset, ch) in rest.char_indices() {
        if ch.is_whitespace() || matches!(ch, '<' | '>' | '*' | '`' | '、' | '，' | '。' | '；' | '！' | '？' | '）') {
            break;
        }
        end = offset + ch.len_utf8();
    }
    let mut cut = end;
    while cut > 8 {
        let ch = rest[..cut].chars().next_back().unwrap();
        if is_url_trail(ch) {
            cut -= ch.len_utf8();
        } else {
            break;
        }
    }
    if cut <= 8 {
        return None;
    }
    Some(index + cut)
}

fn is_url_trail(ch: char) -> bool {
    matches!(ch, ')' | ',' | '.' | ';' | ':' | '!' | '?' | '，' | '。' | '；' | '：' | '！' | '？')
}

fn lookbehind_ok(text: &str, index: usize) -> bool {
    if index == 0 {
        return true;
    }
    let prev = text[..index].chars().next_back().unwrap();
    !(prev.is_ascii_alphanumeric() || prev == '_' || matches!(prev, ':' | '=' | '"' | '\'' | '/' | '\\' | '.' | '>' | '-'))
}

fn split_extension(text: &str) -> Option<(&str, &str)> {
    let dot = text.rfind('.')?;
    if dot == 0 || dot + 1 >= text.len() {
        return None;
    }
    Some((&text[..dot], &text[dot + 1..]))
}

pub(crate) fn bullet_marker(line: &str) -> Option<(&str, char, &str)> {
    let trimmed = line.trim_start();
    let mut chars = trimmed.chars();
    let marker = chars.next()?;
    let body = chars.as_str();
    (matches!(marker, '-' | '*' | '+') && body.starts_with(char::is_whitespace))
        .then_some((&line[..line.len() - trimmed.len()], marker, body))
}

fn is_bullet(line: &str) -> bool { bullet_marker(line).is_some() }

fn strip_bullet(line: &str) -> String {
    bullet_marker(line).map(|(_, _, body)| body.trim_start().to_string()).unwrap_or_default()
}

pub(crate) fn ordered_marker(line: &str) -> Option<(&str, &str, &str)> {
    let trimmed = line.trim_start();
    let (digits, after) = trimmed.split_once('.')?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    let body = after.strip_prefix([' ', '\t'])?;
    Some((&line[..line.len() - trimmed.len()], digits, body))
}

fn is_ordered(line: &str) -> bool { ordered_marker(line).is_some() }

fn strip_ordered(line: &str) -> String {
    ordered_marker(line).map(|(_, _, body)| body.trim_start().to_string()).unwrap_or_default()
}

fn heading_of(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let body = rest.trim_start();
    if body.is_empty() { None } else { Some((hashes as u8, body)) }
}

fn is_rule(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let marker = trimmed.chars().next().unwrap();
    if !matches!(marker, '-' | '*' | '_') {
        return false;
    }
    trimmed.chars().all(|ch| ch == marker)
}

fn is_table_sep(line: &str) -> bool {
    let cells = split_cells(line);
    cells.len() >= 2
        && cells.iter().all(|cell| {
            let body = cell.trim();
            let body = body.strip_prefix(':').unwrap_or(body);
            let body = body.strip_suffix(':').unwrap_or(body);
            !body.is_empty() && body.chars().all(|ch| ch == '-')
        })
}

fn split_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|cell| cell.trim().to_string()).collect()
}

fn render_table(lines: &[String]) -> Option<Block> {
    if lines.len() < 2 || !is_table_sep(&lines[1]) {
        return None;
    }
    let header: Vec<Vec<Span>> = split_cells(&lines[0]).into_iter().map(|cell| inline(&cell)).collect();
    let width = header.len();
    let mut rows = Vec::new();
    for line in lines.iter().skip(2) {
        let cells = split_cells(line);
        let mut row = Vec::new();
        for index in 0..width {
            row.push(inline(cells.get(index).map(String::as_str).unwrap_or("")));
        }
        rows.push(row);
    }
    Some(Block::Table { header, rows })
}

/// Shared column widths so every row lines up. Units are pixels at 13px text.
pub fn column_widths(header: &[Vec<Span>], rows: &[Vec<Vec<Span>>], minimum: f32, mut measure: impl FnMut(&[Span], bool) -> f32) -> Vec<f32> {
    let mut widths: Vec<_> = header.iter().map(|cell| measure(cell, true)).collect();
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = width.max(measure(cell, false));
        }
    }
    // Match the renderer's max-content table and its 60% minimum width.
    // Distribute spare width without shrinking the text of any cell.
    let padding = 21.;
    let text_width: f32 = widths.iter().sum();
    let extra = (minimum - 2. - widths.len() as f32 * padding - text_width).max(0.);
    let columns = widths.len() as f32;
    for width in &mut widths {
        let share = if text_width > 0. { *width / text_width } else { 1. / columns };
        *width += padding + extra * share;
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_compacts_blank_lines_without_losing_markdown_indentation() {
        let original = "\r\n## Title\r\n \r\n\r\n  1. A  \r\n  2. B\r\n\r\n\r\n```text\r\n    A\r\n\r\n\r\n    B\r\n```\r\n \r\n";
        assert_eq!(compact_blank_lines(original), "## Title\n\n  1. A  \n  2. B\n\n```text\n    A\n\n\n    B\n```");
    }

    #[test]
    fn bullets_headings_and_emphasis() {
        let blocks = parse("- **先看** `src/input.rs`\n\n# 标题\n\n普通 *斜体*");
        match &blocks[0] {
            Block::List(items) => {
                assert_eq!(items[0].spans[0], Span { bold: true, ..Span::plain("先看".into()) });
                assert_eq!(items[0].spans[1], Span::plain(" ".into()));
                assert_eq!(items[0].spans[2], Span { code: true, ..Span::file("src/input.rs".into()) });
            }
            other => panic!("bullet, got {other:?}"),
        }
        assert_eq!(
            blocks[1],
            Block::Heading { level: 1, spans: vec![Span::plain("标题".into())] }
        );
        match &blocks[2] {
            Block::Paragraph(spans) => {
                assert_eq!(spans[0], Span::plain("普通 ".into()));
                assert_eq!(spans[1], Span { italic: true, ..Span::plain("斜体".into()) });
            }
            other => panic!("paragraph, got {other:?}"),
        }
    }

    #[test]
    fn nested_inline_styles_share_visible_text_and_link_targets() {
        let spans = inline("**甲 *乙* [`src/lib.rs` 与 ***丙***](https://x.ai/a(b))** 及 `*原样*` **未闭合");
        assert_eq!(spans.iter().map(|s| s.text.as_str()).collect::<String>(), "甲 乙 src/lib.rs 与 丙 及 *原样* **未闭合");
        let find = |value| spans.iter().find(|s| s.text == value).unwrap();
        assert!(find("乙").italic && find("乙").bold);
        for value in ["src/lib.rs", " 与 ", "丙"] { assert_eq!(find(value).target, Some(LinkTarget::Url("https://x.ai/a(b)".into()))); assert!(find(value).bold); }
        assert!(find("src/lib.rs").code && find("丙").italic);
        assert!(find("*原样*").code && !find("*原样*").italic);
    }

    #[test]
    fn quoted_lists_keep_depth_numbering_and_nested_formatting() {
        let blocks = parse("> 1. 父项\n>    - **子项**\n>      1. 孙项\n> 2. 下一项\n> > 深层引用");
        let Block::Quote(inner) = &blocks[0] else { panic!() };
        let Block::List(rows) = &inner[0] else { panic!() };
        assert_eq!(rows.iter().map(|r| (r.depth,r.number)).collect::<Vec<_>>(), [(0,Some(1)),(1,None),(2,Some(1)),(0,Some(2))]);
        assert!(rows[1].spans[0].bold); assert!(matches!(inner[1], Block::Quote(_)));
    }

    #[test]
    fn fence_keeps_the_citation() {
        let blocks = parse("```12:34:src/main.rs\nfn main() {}\n```");
        match &blocks[0] {
            Block::Fence(fence) => {
                assert_eq!(fence.path, "src/main.rs");
                assert_eq!(fence.start, "12");
                assert_eq!(fence.end, "34");
                assert_eq!(fence.lang, "rs");
                assert_eq!(fence.code, "fn main() {}");
            }
            other => panic!("fence, got {other:?}"),
        }
    }

    #[test]
    fn paths_links_and_versions() {
        let blocks = parse("见 docs/mockups.html 和 [文档](https://x.ai/docs)。版本 0.1.15 还是文字。");
        let Block::Paragraph(spans) = &blocks[0] else { panic!("{:?}", blocks); };
        assert!(spans.iter().any(|span| span == &Span::file("docs/mockups.html".into())));
        assert!(spans.iter().any(|span| matches!(&span.target, Some(LinkTarget::Url(href)) if href.as_ref() == "https://x.ai/docs")));
        let flat = spans.iter().map(|s| s.text.as_str()).collect::<String>();
        assert!(flat.contains("0.1.15"));
        assert!(!spans.iter().any(|span| matches!(&span.target, Some(LinkTarget::File(text)) if text.contains("0.1.15"))));
    }

    #[test]
    fn windows_paths_indented_fences_and_empty_table_cells_match_the_renderer() {
        let path = r"D:\工作区\报告.md";
        let blocks = parse(&format!("见 {path}，以及 `{path}`。\n\n```txt\n    ```\n仍在代码块\n```\n\n| 左 || 右 |\n| --- | --- | --- |\n|| 中 ||"));
        let Block::Paragraph(spans) = &blocks[0] else { panic!() };
        assert_eq!(spans.iter().filter(|span| matches!(&span.target, Some(LinkTarget::File(p)) if p == path)).count(), 2);
        assert!(matches!(&blocks[1], Block::Fence(fence) if fence.code == "    ```\n仍在代码块"));
        let Block::Table { header, rows } = &blocks[2] else { panic!() };
        assert_eq!(header.len(), 3);
        assert_eq!(rows[0][1], vec![Span::plain("中".into())]);
    }

    #[test]
    fn table_quote_and_rule() {
        let blocks = parse("| 名 | 值 |\n| --- | --- |\n| a | b |\n\n> 引用\n\n---");
        match &blocks[0] {
            Block::Table { header, rows } => {
                assert_eq!(header.len(), 2);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0][0], vec![Span::plain("a".into())]);
            }
            other => panic!("table, got {other:?}"),
        }
        let header = match &blocks[0] {
            Block::Table { header, .. } => header.clone(),
            _ => unreachable!(),
        };
        let rows = match &blocks[0] {
            Block::Table { rows, .. } => rows.clone(),
            _ => unreachable!(),
        };
        let widths = column_widths(&header, &rows, 0., |cell, _| {
            cell.iter().map(|span| span.text.chars().count() as f32 * 8.).sum()
        });
        assert_eq!(widths.len(), 2);
        assert!(widths[0] <= widths[1]);
        assert_eq!(blocks[1], Block::Quote(vec![Block::Paragraph(vec![Span::plain("引用".into())])]));
        assert_eq!(blocks[2], Block::Rule);
    }

    #[test]
    fn table_columns_share_the_wider_cell() {
        let header = vec![inline("名次"), inline("名字")];
        let rows = vec![
            vec![inline("6"), inline("Claude-Red")],
            vec![inline("7"), inline("RedTeam-Tools")],
        ];
        let widths = column_widths(&header, &rows, 300., |cell, _| {
            cell.iter().map(|span| span.text.chars().count() as f32 * 8.).sum()
        });
        assert!(widths[1] > widths[0]);
        assert!(widths[1] > 100.0);
        assert!((widths.iter().sum::<f32>() + 2. - 300.).abs() < 0.01);
    }

    #[test]
    fn markdown_distinguishes_web_domains_from_local_file_references() {
        let text = "看portal.example.edu.cn，然后访问 example.org/docs，或查看 `notes.md` 和 src/app.ts。邮箱 hello@example.com";
        let spans = inline(text);
        let targets = spans.iter().filter_map(|span| span.target.clone()).collect::<Vec<_>>();
        assert_eq!(targets, vec![
            LinkTarget::Url("https://portal.example.edu.cn".into()),
            LinkTarget::Url("https://example.org/docs".into()),
            LinkTarget::File("notes.md".into()),
            LinkTarget::File("src/app.ts".into()),
        ]);
        assert_eq!(inline("`example.com`")[0].target, Some(LinkTarget::Url("https://example.com".into())));
        assert_eq!(inline("[Docs](example.com/help)")[0].target, Some(LinkTarget::Url("https://example.com/help".into())));
        assert_eq!(inline("https://example.test/help，后续文字")[0].target, Some(LinkTarget::Url("https://example.test/help".into())));
        assert_eq!(inline(r"`C:\work\example.com`")[0].target, Some(LinkTarget::File(r"C:\work\example.com".into())));
        assert!(!is_http_url("javascript:alert(1)"));
    }

    #[test]
    fn bare_filename_in_code_is_a_file_and_in_prose_is_not() {
        assert!(is_local_file_path("README.md"));
        assert!(!is_local_file_path("0.1.15"));
        let blocks = parse("看 `README.md` 和 README.md");
        let Block::Paragraph(spans) = &blocks[0] else { panic!("{:?}", blocks); };
        assert_eq!(spans.iter().filter(|span| matches!(&span.target, Some(LinkTarget::File(_)))).count(), 1);
    }

    #[test]
    fn local_markdown_links_and_path_references_keep_visible_labels() {
        let blocks = parse(concat!(
            "包在 \x60secure_release\\out\\package.aipatch\x60，变更见 [**发布说明**](docs/Release%20Notes.md#L8-L10)。",
            "工作目录 \x60D:\\用户\\My Project\\working-copy\x60，版本 \x600.6.117-fix1\x60，分支 \x60origin/0.6.117\x60。"
        ));
        let Block::Paragraph(spans) = &blocks[0] else { panic!("{blocks:?}"); };
        let lookup = |label: &str| spans.iter().find(|span| span.text == label).unwrap();
        let package = lookup(r"secure_release\out\package.aipatch");
        assert_eq!(package.target, Some(LinkTarget::File(package.text.clone())));
        assert!(package.code);
        let notes = lookup("发布说明");
        assert!(notes.bold);
        assert_eq!(notes.target, Some(LinkTarget::File("docs/Release Notes.md".into())));
        let folder = lookup(r"D:\用户\My Project\working-copy");
        assert_eq!(folder.target, Some(LinkTarget::File(folder.text.clone())));
        assert!(lookup("0.6.117-fix1").target.is_none());
        assert!(lookup("origin/0.6.117").target.is_none());
        assert!(inline(concat!("\x60", r"\\server\share\project.md", "\x60")).iter().all(|span| span.target.is_none()));
    }
}

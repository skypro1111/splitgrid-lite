use crate::math::{render_math_str, replace_inline_math_str};

// Agent text as markdown, matching `ios/SplitGridKit/Sources/SplitGridKit/Markdown.swift`:
// splits into blocks (paragraphs, headings, lists, quotes, fenced code, display math, GFM tables, rules)
// and parses inline markdown (emphasis, strikethrough, inline code, safe links, images-as-links, inline LaTeX math)
// into structured spans for Compose `AnnotatedString` and SwiftUI `AttributedString`.
// Raw HTML stays literal text; images become links (no remote fetches); only http, https and mailto links are kept.

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MdBlock {
    Paragraph { text: String },
    Heading { level: u8, text: String },
    /// `marker`: `"•"` or `"1."` etc.; `depth`: nesting from indent (0..=4).
    ListItem { marker: String, text: String, depth: u8 },
    Quote { text: String },
    Code { lang: Option<String>, text: String },
    /// Display LaTeX math (`$$...$$` or `\[...\]`), rendered to Unicode math.
    Math { rendered: String },
    /// A GFM table, its cells by row (the separator row dropped).
    Table { rows: Vec<Vec<String>> },
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdInlineSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    /// Only safe URLs (`http`, `https`, `mailto`).
    pub link: Option<String>,
}

fn trim_spaces(s: &str) -> &str {
    s.trim_matches(|c: char| c == ' ' || c == '\t')
}

/// Splits Markdown text into block elements.
#[uniffi::export]
pub fn markdown_blocks(text: String) -> Vec<MdBlock> {
    let normalized = text.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out: Vec<MdBlock> = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut quote: Vec<String> = Vec::new();
    let mut i = 0;

    let flush_para = |para: &mut Vec<&str>, out: &mut Vec<MdBlock>| {
        if !para.is_empty() {
            out.push(MdBlock::Paragraph { text: para.join("\n") });
            para.clear();
        }
    };
    let flush_quote = |quote: &mut Vec<String>, out: &mut Vec<MdBlock>| {
        if !quote.is_empty() {
            out.push(MdBlock::Quote { text: quote.join("\n") });
            quote.clear();
        }
    };

    while i < lines.len() {
        let line = lines[i];
        let trimmed = trim_spaces(line);

        // Fenced code: ``` or ~~~, closed by the same fence (or end of text).
        if let Some(fence) = fence_of(trimmed) {
            flush_para(&mut para, &mut out);
            flush_quote(&mut quote, &mut out);
            let lang = trim_spaces(&trimmed[fence.len()..]);
            let mut body: Vec<&str> = Vec::new();
            i += 1;
            while i < lines.len() && !trim_spaces(lines[i]).starts_with(fence) {
                body.push(lines[i]);
                i += 1;
            }
            out.push(MdBlock::Code {
                lang: if lang.is_empty() { None } else { Some(lang.to_string()) },
                text: body.join("\n"),
            });
            i += 1;
            continue;
        }

        // Display math block: `$$...$$` (single or multi-line).
        if let Some(rest) = trimmed.strip_prefix("$$") {
            flush_para(&mut para, &mut out);
            flush_quote(&mut quote, &mut out);
            if let Some(expr) = rest.strip_suffix("$$") {
                out.push(MdBlock::Math {
                    rendered: render_math_str(expr),
                });
                i += 1;
                continue;
            }
            let mut body: Vec<&str> = Vec::new();
            if !rest.is_empty() {
                body.push(rest);
            }
            i += 1;
            while i < lines.len() {
                let cur = trim_spaces(lines[i]);
                if let Some(before) = cur.strip_suffix("$$") {
                    let before = trim_spaces(before);
                    if !before.is_empty() {
                        body.push(before);
                    }
                    i += 1;
                    break;
                }
                body.push(lines[i]);
                i += 1;
            }
            out.push(MdBlock::Math {
                rendered: render_math_str(&body.join("\n")),
            });
            continue;
        }

        // Display math block: `\[...\]`.
        if let Some(rest) = trimmed.strip_prefix("\\[") {
            flush_para(&mut para, &mut out);
            flush_quote(&mut quote, &mut out);
            if let Some(expr) = rest.strip_suffix("\\]") {
                out.push(MdBlock::Math {
                    rendered: render_math_str(expr),
                });
                i += 1;
                continue;
            }
            let mut body: Vec<&str> = Vec::new();
            if !rest.is_empty() {
                body.push(rest);
            }
            i += 1;
            while i < lines.len() {
                let cur = trim_spaces(lines[i]);
                if let Some(before) = cur.strip_suffix("\\]") {
                    let before = trim_spaces(before);
                    if !before.is_empty() {
                        body.push(before);
                    }
                    i += 1;
                    break;
                }
                body.push(lines[i]);
                i += 1;
            }
            out.push(MdBlock::Math {
                rendered: render_math_str(&body.join("\n")),
            });
            continue;
        }

        if trimmed.is_empty() {
            flush_para(&mut para, &mut out);
            flush_quote(&mut quote, &mut out);
            i += 1;
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix('>') {
            flush_para(&mut para, &mut out);
            let q = rest.strip_prefix(' ').unwrap_or(rest);
            quote.push(q.to_string());
            i += 1;
            continue;
        }
        flush_quote(&mut quote, &mut out);

        if let Some((level, text)) = heading(trimmed) {
            flush_para(&mut para, &mut out);
            out.push(MdBlock::Heading { level, text });
            i += 1;
            continue;
        }

        if is_rule(trimmed) {
            flush_para(&mut para, &mut out);
            out.push(MdBlock::Rule);
            i += 1;
            continue;
        }

        // GFM table: a row of cells, then a separator row of dashes.
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            flush_para(&mut para, &mut out);
            let mut rows = vec![table_cells(trimmed)];
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !trim_spaces(lines[i]).is_empty() {
                rows.push(table_cells(trim_spaces(lines[i])));
                i += 1;
            }
            out.push(MdBlock::Table { rows });
            continue;
        }

        if let Some((marker, text)) = list_item(trimmed) {
            flush_para(&mut para, &mut out);
            let indent: usize = line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum();
            let depth = (indent / 2).min(4) as u8;
            out.push(MdBlock::ListItem { marker, text, depth });
            i += 1;
            continue;
        }

        // A continuation line of a list item joins it.
        if para.is_empty()
            && line.starts_with("  ")
            && let Some(MdBlock::ListItem { text, .. }) = out.last_mut()
        {
            text.push('\n');
            text.push_str(trimmed);
            i += 1;
            continue;
        }

        para.push(line);
        i += 1;
    }

    flush_para(&mut para, &mut out);
    flush_quote(&mut quote, &mut out);
    out
}

fn fence_of(trimmed: &str) -> Option<&'static str> {
    if trimmed.starts_with("```") {
        Some("```")
    } else if trimmed.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

fn heading(s: &str) -> Option<(u8, String)> {
    let hashes = s.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &s[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut text = trim_spaces(rest);
    while let Some(stripped) = text.strip_suffix('#') {
        text = stripped;
    }
    Some((hashes as u8, trim_spaces(text).to_string()))
}

fn is_rule(s: &str) -> bool {
    let mut chars = s.chars().filter(|&c| c != ' ');
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1usize;
    for c in chars {
        if c != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn list_item(s: &str) -> Option<(String, String)> {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'-' | b'*' | b'+') && bytes[1] == b' ' {
        let rest = &s[2..];
        let text = if let Some(t) = rest.strip_prefix("[ ] ") {
            format!("☐ {t}")
        } else if let Some(t) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
            format!("☑ {t}")
        } else {
            rest.to_string()
        };
        return Some(("•".to_string(), text));
    }
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len > 0 && digits_len <= 9 {
        let rest = &s[digits_len..];
        let rb = rest.as_bytes();
        if rb.len() >= 2 && matches!(rb[0], b'.' | b')') && rb[1] == b' ' {
            return Some((format!("{}.", &s[..digits_len]), rest[2..].to_string()));
        }
    }
    None
}

fn is_table_separator(line: &str) -> bool {
    let t = trim_spaces(line);
    if !t.contains('-') || (!t.contains('|') && !t.starts_with('-')) {
        return false;
    }
    t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn table_cells(row: &str) -> Vec<String> {
    let r = row.strip_prefix('|').unwrap_or(row);
    let r = r.strip_suffix('|').unwrap_or(r);
    r.split('|').map(|cell| trim_spaces(cell).to_string()).collect()
}

/// Only web (`http`, `https`) and `mailto` links are kept; `javascript:` and the like are dropped.
#[uniffi::export]
pub fn markdown_safe_link(url: String) -> bool {
    is_safe_link(&url)
}

pub(crate) fn is_safe_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "mailto")
}

/// `![alt](src)` → a link reading `"[image: alt]"` (or `"[image]"`), so no remote image is fetched.
pub(crate) fn images_as_links(text: &str) -> String {
    if !text.contains("![") {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;

    while i < n {
        if chars[i] == '!' && i + 1 < n && chars[i + 1] == '[' {
            // Find closing `]` on the same line.
            let mut j = i + 2;
            while j < n && chars[j] != ']' && chars[j] != '\n' {
                j += 1;
            }
            if j < n && chars[j] == ']' && j + 1 < n && chars[j + 1] == '(' {
                let mut k = j + 2;
                let mut url_end = None;
                let mut close_paren = None;
                while k < n && chars[k] != '\n' {
                    if chars[k] == ')' {
                        if url_end.is_none() {
                            url_end = Some(k);
                        }
                        close_paren = Some(k);
                        break;
                    }
                    if chars[k].is_whitespace() && url_end.is_none() {
                        url_end = Some(k);
                    }
                    k += 1;
                }
                if let (Some(ue), Some(cp)) = (url_end, close_paren) {
                    let alt: String = chars[i + 2..j].iter().collect();
                    let url: String = chars[j + 2..ue].iter().collect();
                    let label = if alt.is_empty() {
                        "\\[image\\]".to_string()
                    } else {
                        format!("\\[image: {alt}\\]")
                    };
                    out.push('[');
                    out.push_str(&label);
                    out.push_str("](");
                    out.push_str(&url);
                    out.push(')');
                    i = cp + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[derive(Clone, Default, PartialEq, Eq)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strikethrough: bool,
    code: bool,
    link: Option<String>,
}

fn push_span(out: &mut Vec<MdInlineSpan>, text: &str, style: &InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.bold == style.bold
        && last.italic == style.italic
        && last.strikethrough == style.strikethrough
        && last.code == style.code
        && last.link == style.link
    {
        last.text.push_str(text);
        return;
    }
    out.push(MdInlineSpan {
        text: text.to_string(),
        bold: style.bold,
        italic: style.italic,
        strikethrough: style.strikethrough,
        code: style.code,
        link: style.link.clone(),
    });
}

/// Parses inline markdown (emphasis, strikethrough, inline code, safe links, images-as-links, inline LaTeX math)
/// into styled spans; preserves whitespace and line breaks; keeps raw HTML verbatim as plain text.
#[uniffi::export]
pub fn markdown_inline(text: String) -> Vec<MdInlineSpan> {
    let pre = replace_inline_math_str(&images_as_links(&text));
    let chars: Vec<char> = pre.chars().collect();
    let mut out = Vec::new();
    parse_inline(&chars, &InlineStyle::default(), &mut out);
    out
}

/// Convenience helper returning the plain rendered text of `markdown_inline(text)`.
#[uniffi::export]
pub fn markdown_inline_plain_text(text: String) -> String {
    let spans = markdown_inline(text);
    let mut out = String::new();
    for s in spans {
        out.push_str(&s.text);
    }
    out
}

fn is_md_escapable(c: char) -> bool {
    matches!(
        c,
        '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '#' | '+' | '-' | '.' | '!' | '~' | '|' | '<' | '>'
    )
}

fn parse_inline(chars: &[char], style: &InlineStyle, out: &mut Vec<MdInlineSpan>) {
    let n = chars.len();
    let mut i = 0;
    let mut plain = String::new();

    let flush_plain = |plain: &mut String, out: &mut Vec<MdInlineSpan>| {
        if !plain.is_empty() {
            push_span(out, plain, style);
            plain.clear();
        }
    };

    while i < n {
        let c = chars[i];

        // Backslash escape.
        if c == '\\' && i + 1 < n && is_md_escapable(chars[i + 1]) {
            plain.push(chars[i + 1]);
            i += 2;
            continue;
        }

        // Inline code span: `...` or ``...``.
        if c == '`' {
            let mut ticks = 0;
            while i + ticks < n && chars[i + ticks] == '`' {
                ticks += 1;
            }
            if let Some(close_start) = find_closing_ticks(chars, i + ticks, ticks) {
                flush_plain(&mut plain, out);
                let mut content: String = chars[i + ticks..close_start].iter().collect();
                if content.len() >= 2
                    && content.starts_with(' ')
                    && content.ends_with(' ')
                    && !content.chars().all(|ch| ch == ' ')
                {
                    content = content[1..content.len() - 1].to_string();
                }
                let mut code_style = style.clone();
                code_style.code = true;
                push_span(out, &content, &code_style);
                i = close_start + ticks;
                continue;
            }
            for _ in 0..ticks {
                plain.push('`');
            }
            i += ticks;
            continue;
        }

        // Link: [label](url).
        if c == '['
            && style.link.is_none()
            && let Some((label_end, url, after)) = parse_link(chars, i)
        {
            flush_plain(&mut plain, out);
            let mut link_style = style.clone();
            if is_safe_link(&url) {
                link_style.link = Some(url);
            }
            parse_inline(&chars[i + 1..label_end], &link_style, out);
            i = after;
            continue;
        }

        // Strikethrough: ~~...~~.
        if c == '~'
            && i + 1 < n
            && chars[i + 1] == '~'
            && !style.strikethrough
            && let Some(close) = find_closing_delim(chars, i + 2, '~', 2)
        {
            flush_plain(&mut plain, out);
            let mut s = style.clone();
            s.strikethrough = true;
            parse_inline(&chars[i + 2..close], &s, out);
            i = close + 2;
            continue;
        }

        // Emphasis: ***, **, *, ___, __, _.
        if c == '*' || c == '_' {
            // Avoid intraword underscore emphasis like `foo_bar_baz`.
            let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
            let mut run = 0;
            while i + run < n && chars[i + run] == c {
                run += 1;
            }
            if !(c == '_' && prev_alnum) && i + run < n && !chars[i + run].is_whitespace() {
                if run >= 3
                    && (!style.bold || !style.italic)
                    && let Some(close) = find_closing_emph(chars, i + 3, c, 3)
                {
                    flush_plain(&mut plain, out);
                    let mut s = style.clone();
                    s.bold = true;
                    s.italic = true;
                    parse_inline(&chars[i + 3..close], &s, out);
                    i = close + 3;
                    continue;
                }
                if run >= 2
                    && !style.bold
                    && let Some(close) = find_closing_emph(chars, i + 2, c, 2)
                {
                    flush_plain(&mut plain, out);
                    let mut s = style.clone();
                    s.bold = true;
                    parse_inline(&chars[i + 2..close], &s, out);
                    i = close + 2;
                    continue;
                }
                if run >= 1
                    && !style.italic
                    && let Some(close) = find_closing_emph(chars, i + 1, c, 1)
                {
                    flush_plain(&mut plain, out);
                    let mut s = style.clone();
                    s.italic = true;
                    parse_inline(&chars[i + 1..close], &s, out);
                    i = close + 1;
                    continue;
                }
            }
            for _ in 0..run {
                plain.push(c);
            }
            i += run;
            continue;
        }

        plain.push(c);
        i += 1;
    }

    flush_plain(&mut plain, out);
}

fn find_closing_ticks(chars: &[char], start: usize, ticks: usize) -> Option<usize> {
    let n = chars.len();
    let mut j = start;
    while j < n {
        if chars[j] == '`' {
            let mut c = 0;
            while j + c < n && chars[j + c] == '`' {
                c += 1;
            }
            if c == ticks {
                return Some(j);
            }
            j += c;
        } else {
            j += 1;
        }
    }
    None
}

fn find_closing_delim(chars: &[char], start: usize, ch: char, count: usize) -> Option<usize> {
    let n = chars.len();
    if start >= n || chars[start].is_whitespace() {
        return None;
    }
    let mut j = start;
    while j + count <= n {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '`' {
            let mut ticks = 0;
            while j + ticks < n && chars[j + ticks] == '`' {
                ticks += 1;
            }
            if let Some(end) = find_closing_ticks(chars, j + ticks, ticks) {
                j = end + ticks;
                continue;
            }
            j += ticks;
            continue;
        }
        if (0..count).all(|k| chars[j + k] == ch) && j > start && !chars[j - 1].is_whitespace() {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn find_closing_emph(chars: &[char], start: usize, ch: char, count: usize) -> Option<usize> {
    let n = chars.len();
    if start >= n || chars[start].is_whitespace() {
        return None;
    }
    let mut j = start;
    while j + count <= n {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '`' {
            let mut ticks = 0;
            while j + ticks < n && chars[j + ticks] == '`' {
                ticks += 1;
            }
            if let Some(end) = find_closing_ticks(chars, j + ticks, ticks) {
                j = end + ticks;
                continue;
            }
            j += ticks;
            continue;
        }
        if chars[j] == ch {
            let mut run = 0;
            while j + run < n && chars[j + run] == ch {
                run += 1;
            }
            let after_alnum = j + count < n && chars[j + count].is_alphanumeric();
            if run >= count && j > start && !chars[j - 1].is_whitespace() && !(ch == '_' && after_alnum) {
                return Some(j);
            }
            j += run;
            continue;
        }
        j += 1;
    }
    None
}

/// Parses `[label](url)` starting at `[`. Returns `(label_end_idx, url, next_idx_after_close_paren)`.
fn parse_link(chars: &[char], start: usize) -> Option<(usize, String, usize)> {
    let n = chars.len();
    let mut j = start + 1;
    let mut depth = 1usize;
    while j < n {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '`' {
            let mut ticks = 0;
            while j + ticks < n && chars[j + ticks] == '`' {
                ticks += 1;
            }
            if let Some(end) = find_closing_ticks(chars, j + ticks, ticks) {
                j = end + ticks;
                continue;
            }
            j += ticks;
            continue;
        }
        if chars[j] == '[' {
            depth += 1;
        } else if chars[j] == ']' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        j += 1;
    }
    if j >= n || chars[j] != ']' || j + 1 >= n || chars[j + 1] != '(' {
        return None;
    }
    let label_end = j;
    let mut k = j + 2;
    while k < n && chars[k].is_whitespace() && chars[k] != '\n' {
        k += 1;
    }
    let url_start = k;
    let mut paren_depth = 0usize;
    let mut url_end = None;
    while k < n && chars[k] != '\n' {
        if chars[k] == '\\' && k + 1 < n {
            k += 2;
            continue;
        }
        if chars[k] == '(' {
            paren_depth += 1;
        } else if chars[k] == ')' {
            if paren_depth == 0 {
                let ue = url_end.unwrap_or(k);
                let url: String = chars[url_start..ue].iter().collect();
                return Some((label_end, url, k + 1));
            }
            paren_depth -= 1;
        } else if chars[k].is_whitespace() && url_end.is_none() {
            url_end = Some(k);
        }
        k += 1;
    }
    None
}

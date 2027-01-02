use std::collections::HashMap;
use std::ops::Range;

use crate::query::query_escapable;

/// A property value as written in Markdown.
///
/// Values are untyped at this level: a property's schema decides whether
/// `2026-10-25` is a date or just text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// Plain or quoted text, with escapes removed.
    Text(String),
    /// A link to an entity, `[[Name#prop(value)]]`.
    Link(Link),
    /// A reference to a block by its `id` property, `((id))`.
    BlockRef(String),
    /// An explicit list, `[a, b]`. Lists don't nest.
    List(Vec<Value>),
}

/// A link to an entity by name, optionally narrowed by the target's properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub qualifiers: Vec<Qualifier>,
}

/// One `#key` or `#key(value)` inside a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qualifier {
    pub key: String,
    pub value: Option<Value>,
}

/// How a property was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyStyle {
    /// `key:: value` on a line of its own.
    Line,
    /// `#key` within the text: a tag. It has no value, since a `(value)`
    /// after it is ordinary text.
    Inline,
}

/// One occurrence of a property in a block's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub key: String,
    pub value: Option<Value>,
    pub style: PropertyStyle,
    /// Byte range of the occurrence within the block's text.
    pub span: Range<usize>,
}

/// A `##key`, `##key(parameter)` or `##key:: value` line: a built-in
/// property, which Quiddity gives a meaning of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaProperty {
    pub key: String,
    /// What follows `::`, for a `##key:: value` line. Such a line has no
    /// parameter, and a line with a parameter has no value.
    pub value: Option<Value>,
    /// What is between the parentheses, trimmed and as written: escapes
    /// are left in, for whatever reads it (often [`crate::parse_query`]).
    pub parameter: Option<String>,
    /// Byte range of the whole line within the block's text.
    pub span: Range<usize>,
}

/// Everything Quiddity cares about in a block's text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    pub properties: Vec<Property>,
    /// Meta-property lines, in order.
    pub meta: Vec<MetaProperty>,
    /// Links in the text and in property values, in order of appearance.
    pub links: Vec<Link>,
    /// Block references in the text, in order of appearance.
    pub block_refs: Vec<String>,
}

/// Parses a block's text. Never fails: malformed syntax is plain text.
#[must_use]
pub fn parse_block(text: &str) -> Block {
    let mut block = Block::default();
    let mut fence: Option<(char, usize)> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        if !advance_fence(&mut fence, content) {
            parse_line(content, offset, &mut block);
        }
        offset += line.len();
    }
    block
}

/// An entity's properties block: only its property lines, tags and `##` lines
/// are read, and the rest is said to be stray.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PropertiesBlock {
    /// What the block's property, tag and `##` lines say. Spans are within
    /// the block's text.
    pub block: Block,
    /// Byte ranges of the lines that are none of those: prose, which a
    /// properties block can't hold. They are read as nothing.
    pub stray: Vec<Range<usize>>,
}

/// Reads `text` as a properties block, or says it isn't one: a block is one
/// when its first line that isn't blank is a `key:: value` line, a line of
/// nothing but tags (`#a #b`) or a `##` line, except a `##blob` line, which
/// makes a block a blob and nothing else. Any later line that is none of
/// those is stray, so prose typed into a properties block neither becomes a
/// property nor hides the others.
#[must_use]
pub fn parse_properties_block(text: &str) -> Option<PropertiesBlock> {
    let mut found = PropertiesBlock::default();
    let mut offset = 0;
    let mut started = false;
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        // Fenced code is prose, whatever its lines look like, so a fence can't
        // be where a block starts and what is inside it is stray.
        let in_fence = advance_fence(&mut fence, content);
        if !content.trim().is_empty() {
            if !started && starts_a_blob(content) {
                return None;
            }
            if !in_fence && is_properties_line(content) {
                parse_line(content, offset, &mut found.block);
            } else if started {
                found.stray.push(offset..offset + content.len());
            } else {
                return None;
            }
            started = true;
        }
        offset += line.len();
    }
    started.then_some(found)
}

/// Whether a line is a `##blob` line, in either form, which is what makes its
/// block a blob.
fn starts_a_blob(line: &str) -> bool {
    let key = parse_meta_line(line)
        .map(|(key, _)| key)
        .or_else(|| parse_meta_value_line(line).map(|(key, _)| key));
    key.is_some_and(|key| crate::normalise_name(&key) == "blob")
}

/// Whether a line belongs in a properties block.
fn is_properties_line(line: &str) -> bool {
    // Most lines are prose, so don't read one as what only a `#` can start.
    parse_property_line(line).is_some()
        || line.trim_start().starts_with('#')
            && (parse_meta_line(line).is_some()
                || parse_meta_value_line(line).is_some()
                || is_tags_line(line))
}

/// Whether a line is nothing but tags, `#a #[[b c]]`.
fn is_tags_line(line: &str) -> bool {
    let mut sc = Scanner::new(line);
    sc.skip_ws();
    if sc.at_end() {
        return false;
    }
    while !sc.at_end() {
        if !sc.eat("#") || parse_key(&mut sc).is_none() {
            return false;
        }
        sc.skip_ws();
    }
    true
}

/// Whether a block consists only of lines that belong in a properties block,
/// as [`parse_properties_block`] has them, with no prose. A blob's block, which
/// starts with a `##blob` line, does too.
#[must_use]
pub fn is_properties_block(text: &str) -> bool {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty()).peekable();
    lines.peek().is_some() && lines.all(is_properties_line)
}

/// Whether a `key:: value` line's value was meant as a list and is read as
/// text, since something in it isn't closed: `[a, b (draft]`.
#[must_use]
pub fn is_broken_list(line: &str) -> bool {
    split_property_line(line)
        .and_then(|(_, value)| value)
        .is_some_and(|value| {
            Scanner::new(value).at_list_start()
                && value.ends_with(']')
                && matches!(parse_line_value(value), Value::Text(_))
        })
}

/// Parses a `key:: value` line, or a line that is only `#key`, which is the
/// same property without a value.
///
/// The key must start with a letter, digit or underscore and may not contain
/// `:`, `#`, brackets or parentheses. `::` must be followed by whitespace or
/// the end of the line.
#[must_use]
pub fn parse_property_line(line: &str) -> Option<(String, Option<Value>)> {
    split_property_line(line)
        .map(|(key, value)| (key, value.map(parse_line_value)))
        .or_else(|| hash_property_line(line).map(|key| (key, None)))
}

/// Parses a line that is nothing but `##key` or `##key(parameter)`: a
/// meta-property. The parameter is kept as written, trimmed of spaces and
/// tabs, and `()` is no parameter.
///
/// Parentheses in the parameter must balance, except where escaped, inside a
/// link, or inside a quoted name at the start of a query term, which is where
/// [`crate::parse_query`] reads quotes. So a query needs no escaping.
pub fn parse_meta_line(line: &str) -> Option<(String, Option<String>)> {
    let mut sc = Scanner::new(line.trim().strip_prefix("##")?);
    let key = parse_key(&mut sc)?;
    if sc.at_end() {
        return Some((key, None));
    }
    if !sc.eat("(") {
        return None;
    }
    let start = sc.pos;
    let mut depth = 0usize;
    // The last character that wasn't whitespace, to tell where a term starts.
    let mut prev: Option<char> = Some('(');
    loop {
        let c = sc.peek()?;
        // Escapes, keys, quotes and links are skipped as the query parser
        // reads them, so that the two agree on where the parameter ends.
        if c == '\\' && sc.rest()[1..].chars().next().is_some_and(query_escapable) {
            sc.bump();
            sc.bump();
            // An escaped operator is part of a name, so no term starts after it.
            prev = Some('\\');
            continue;
        }
        match c {
            ')' if depth == 0 => break,
            '#' => {
                sc.bump();
                parse_key(&mut sc);
            }
            '"' if prev.is_some_and(|p| matches!(p, '(' | '&' | '|' | '~')) => {
                parse_quoted(&mut sc)?;
            }
            '[' => {
                if parse_link(&mut sc).is_none() {
                    sc.bump();
                }
            }
            _ => {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                sc.bump();
            }
        }
        // Only what the query parser skips between terms is whitespace here.
        if !matches!(c, ' ' | '\t') {
            prev = sc.src[..sc.pos].chars().next_back();
        }
    }
    // Only space and tab, the whitespace the scan above allows between terms:
    // trimming a form feed would leave a quote at the start that the scan
    // had read as part of a name, and the parameter would not read back.
    let parameter = sc.src[start..sc.pos].trim_matches([' ', '\t']);
    sc.bump();
    sc.at_end()
        .then(|| (key, (!parameter.is_empty()).then(|| parameter.to_owned())))
}

/// Parses a line that is `##key:: value`: a `##` property whose value is
/// written as a property line's is, so a list or a link needs no query syntax.
/// `::` must be followed by whitespace or the end of the line, and a line with
/// no value is the same as `##key`.
#[must_use]
pub fn parse_meta_value_line(line: &str) -> Option<(String, Option<Value>)> {
    split_meta_value_line(line).map(|(key, value)| (key, value.map(parse_line_value)))
}

/// Splits a `##key:: value` line into its key and unparsed value.
fn split_meta_value_line(line: &str) -> Option<(String, Option<&str>)> {
    let mut sc = Scanner::new(line.trim().strip_prefix("##")?);
    let key = parse_key(&mut sc)?;
    let rest = sc.rest().strip_prefix("::")?;
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let rest = rest.trim();
    Some((key, (!rest.is_empty()).then_some(rest)))
}

/// The key of a line that is nothing but `#key`.
fn hash_property_line(line: &str) -> Option<String> {
    let mut sc = Scanner::new(line.trim().strip_prefix('#')?);
    let key = parse_key(&mut sc)?;
    sc.at_end().then_some(key)
}

/// Whether `key` can be written bare in a `key:: value` line: it starts with a
/// letter, digit or underscore, doesn't end in whitespace, and has none of the
/// characters that would end it or start something else. Any other key is
/// bracketed, `[[x:y]]:: value`.
pub(crate) fn is_line_key(key: &str) -> bool {
    key.chars().next().is_some_and(is_key_start)
        && !key.ends_with(char::is_whitespace)
        && !key.contains([':', '#', '[', ']', '(', ')', '`'])
}

/// Splits a `key:: value` line into its key and unparsed value. The key is
/// bare, or bracketed as it is after `#`.
fn split_property_line(line: &str) -> Option<(String, Option<&str>)> {
    let trimmed = line.trim_start();
    let (key, rest) = if trimmed.starts_with("[[") {
        let mut sc = Scanner::new(trimmed);
        let key = parse_key(&mut sc)?;
        // The key ends at the first `]]`, but a link's qualifier can hold one
        // in a quoted value. A line that begins with a link reaching past the
        // key, with the key's `]]` inside such a quote, is that link, not a
        // key: `[[a#b("x ]]:: y")]]`. An unquoted `]]` ends the key, since
        // the formatter quotes one in a qualifier, and a key like `a#b(c`
        // would otherwise have no way to be written before a value that
        // closes the parenthesis: `[[a#b(c]]:: )]]`.
        let mut link = Scanner::new(trimmed);
        link.watch = sc.pos;
        if parse_link(&mut link).is_some() && link.pos != sc.pos && link.watched_in_quote {
            return None;
        }
        (key, sc.rest().strip_prefix("::")?)
    } else {
        let sep = trimmed.find("::")?;
        let key = &trimmed[..sep];
        if !is_line_key(key) {
            return None;
        }
        (key.to_owned(), &trimmed[sep + 2..])
    };
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let rest = rest.trim();
    Some((key, (!rest.is_empty()).then_some(rest)))
}

/// Parses the value part of a `key:: value` line.
///
/// A value that is exactly a list, quoted string, link or block reference is
/// parsed as such; anything else is the text as written.
#[must_use]
pub fn parse_line_value(value: &str) -> Value {
    line_value(value).0
}

/// A line value with the links and block references in it. As in inline
/// values, those inside quoted text don't count.
fn line_value(value: &str) -> (Value, Refs) {
    let mut sc = Scanner::new(value);
    let mut refs = Refs::default();
    let parsed = if sc.at_list_start() {
        parse_list(&mut sc, Within::Line, &mut refs)
    } else {
        parse_scalar(&mut sc, &[], Within::Line, &mut refs)
    };
    sc.skip_ws();
    match parsed {
        Some(Some(v)) if sc.at_end() => (v, refs),
        _ => {
            let mut scanned = Block::default();
            scan_inline(value, 0, false, &mut scanned);
            let refs = Refs {
                links: scanned.links,
                block_refs: scanned.block_refs,
            };
            (Value::Text(value.to_owned()), refs)
        }
    }
}

/// Links and block references found while parsing a value.
#[derive(Default)]
struct Refs {
    links: Vec<Link>,
    block_refs: Vec<String>,
}

impl Refs {
    fn add_to(self, block: &mut Block) {
        block.links.extend(self.links);
        block.block_refs.extend(self.block_refs);
    }
}

/// Whether `key` can be written after `#` without `[[…]]` around it.
pub(crate) fn is_bare_key(key: &str) -> bool {
    let mut sc = Scanner::new(key);
    !key.starts_with('[') && parse_key(&mut sc).as_deref() == Some(key) && sc.at_end()
}

fn parse_line(line: &str, offset: usize, block: &mut Block) {
    if let Some((key, parameter)) = parse_meta_line(line) {
        // A parameter that reads as a query links to what it names.
        if let Some(Ok(query)) = parameter.as_deref().map(crate::parse_query) {
            block.links.extend(query.links().into_iter().cloned());
        }
        block.meta.push(MetaProperty {
            key,
            value: None,
            parameter,
            span: offset..offset + line.len(),
        });
    } else if let Some((key, value)) = split_meta_value_line(line) {
        let value = value.map(|v| {
            let (value, refs) = line_value(v);
            refs.add_to(block);
            value
        });
        block.meta.push(MetaProperty {
            key,
            value,
            parameter: None,
            span: offset..offset + line.len(),
        });
    } else if let Some((key, value)) = split_property_line(line) {
        let value = value.map(|v| {
            let (value, refs) = line_value(v);
            refs.add_to(block);
            value
        });
        block.properties.push(Property {
            key,
            value,
            style: PropertyStyle::Line,
            span: offset..offset + line.len(),
        });
    } else {
        scan_inline(line, offset, true, block);
    }
}

fn scan_inline(line: &str, offset: usize, tags: bool, block: &mut Block) {
    let mut sc = Scanner::new(line);
    let mut prev: Option<char> = None;
    while let Some(c) = sc.peek() {
        let at = sc.pos;
        if sc.eat_escape().is_some() {
            prev = Some(c);
            continue;
        }
        match c {
            '`' => skip_code_span(&mut sc),
            '[' if sc.rest().starts_with("[[") => match parse_link(&mut sc) {
                Some(link) => block.links.push(link),
                None => sc.pos += 2,
            },
            // Straight after a word it's a call, `print((x))`, not a reference.
            '(' if sc.rest().starts_with("((") && !prev.is_some_and(is_call_name) => {
                match parse_block_ref(&mut sc) {
                    Some(id) => block.block_refs.push(id),
                    // One step, not two: in `[text](((id)))` the first parenthesis
                    // is the link's, and the reference starts at the second.
                    None => {
                        sc.bump();
                    }
                }
            }
            '#' if tags
                && (prev.is_none_or(|p| p.is_whitespace() || p == '(')
                    || follows_property(block, offset + at))
                // A heading that a Markdown link goes to, `[see](#heading)`.
                && !line[..at].ends_with("](") =>
            {
                sc.pos += 1;
                if let Some(key) = parse_key(&mut sc) {
                    block.properties.push(Property {
                        key,
                        value: None,
                        style: PropertyStyle::Inline,
                        span: offset + at..offset + sc.pos,
                    });
                }
            }
            _ => {
                sc.bump();
            }
        }
        prev = line[..sc.pos].chars().next_back();
    }
}

/// Whether `c` can end the name of something that is called, `f((x))`.
fn is_call_name(c: char) -> bool {
    c == '_' || crate::name::is_word_char(c)
}

/// Whether an inline property ends exactly at `pos`, so that `#a(1)#b(2)`
/// is two properties.
fn follows_property(block: &Block, pos: usize) -> bool {
    block
        .properties
        .last()
        .is_some_and(|p| p.style == PropertyStyle::Inline && p.span.end == pos)
}

/// Moves the fence state past `line`, and says whether the line is part of a
/// fence: its opening line, what is inside, or its closing line.
pub(crate) fn advance_fence(fence: &mut Option<(char, usize)>, line: &str) -> bool {
    match (fence_marker(line), *fence) {
        (Some((c, n, _)), None) => *fence = Some((c, n)),
        (Some((c, n, true)), Some((open, len))) if c == open && n >= len => *fence = None,
        (None, None) => return false,
        _ => {}
    }
    true
}

/// Returns the fence character, its run length, and whether the rest of the
/// line is blank (so it could close a fence).
///
/// A line that closes its own run, such as ```` ```x``` then ````, isn't a
/// fence: `CommonMark` reads the backtick form as an inline code span, and
/// tildes are held to the same rule so that `~~~x~~~` can't hide what follows.
fn fence_marker(line: &str) -> Option<(char, usize, bool)> {
    let t = line.trim_start();
    let c = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = t.len() - t.trim_start_matches(c).len();
    let rest = &t[n..];
    let closes_itself = if c == '`' {
        rest.contains('`')
    } else {
        rest.contains(&t[..n])
    };
    (n >= 3 && !closes_itself).then(|| (c, n, rest.trim().is_empty()))
}

pub(crate) fn skip_code_span(sc: &mut Scanner<'_>) {
    let rest = sc.rest();
    let run = rest.len() - rest.trim_start_matches('`').len();
    let (fence, after) = rest.split_at(run);
    let mut search = 0;
    while let Some(i) = after[search..].find(fence) {
        let at = search + i;
        let len = after[at..].len() - after[at..].trim_start_matches('`').len();
        if len == run {
            sc.pos += run + at + run;
            return;
        }
        search = at + len;
    }
    sc.pos += run;
}

pub(crate) fn is_key_start(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_key_char(c: char) -> bool {
    crate::name::is_word_char(c) || matches!(c, '_' | '-' | '/' | '.')
}

pub(crate) fn is_escapable(c: char) -> bool {
    matches!(c, '\\' | '(' | ')' | '[' | ']' | ',' | '"' | '#')
}

/// Parses a property key after `#`: either bare (`status`, `due-date`,
/// `area/work`) or bracketed (`[[due date]]`). Trailing full stops belong to
/// the sentence, not the key, and all-digit keys (`#123`) aren't keys.
pub(crate) fn parse_key(sc: &mut Scanner<'_>) -> Option<String> {
    let start = sc.pos;
    if let Some(inner) = sc.rest().strip_prefix("[[") {
        // A key holds no brackets, so the first one has to close it.
        let end = inner.find(['[', ']'])?;
        let key = inner[..end].trim();
        if key.is_empty() || !inner[end..].starts_with("]]") {
            return None;
        }
        sc.pos += 2 + end + 2;
        return Some(key.to_owned());
    }
    if !sc.peek().is_some_and(is_key_start) {
        return None;
    }
    while sc.peek().is_some_and(is_key_char) {
        sc.bump();
    }
    let key = sc.src[start..sc.pos].trim_end_matches('.');
    sc.pos = start + key.len();
    if key.chars().all(|c| c.is_ascii_digit()) {
        sc.pos = start;
        return None;
    }
    Some(key.to_owned())
}

/// Parses `(value)`. The outer `None` means it wasn't well-formed (and the
/// scanner hasn't moved); the inner `None` means `()`.
fn parse_paren_value(sc: &mut Scanner<'_>, refs: &mut Refs) -> Option<Option<Value>> {
    let start = sc.pos;
    let watched_in_quote = sc.watched_in_quote;
    let result = parse_paren_value_inner(sc, refs);
    if result.is_none() {
        sc.pos = start;
        sc.watched_in_quote = watched_in_quote;
    }
    result
}

fn parse_paren_value_inner(sc: &mut Scanner<'_>, refs: &mut Refs) -> Option<Option<Value>> {
    if !sc.eat("(") {
        return None;
    }
    sc.skip_ws();
    let value = if sc.at_list_start() {
        parse_list(sc, Within::Link, refs)?
    } else {
        parse_scalar(sc, &[')'], Within::Link, refs)?
    };
    sc.skip_ws();
    sc.eat(")").then_some(value)
}

/// Where a value is written.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Within {
    /// A property line, where a code span is opaque, as it is in prose.
    Line,
    /// A link's qualifier. A backtick there is only a backtick: a span could
    /// reach past the end of the link.
    Link,
}

fn parse_list(sc: &mut Scanner<'_>, within: Within, refs: &mut Refs) -> Option<Option<Value>> {
    sc.eat("[");
    let mut items = Vec::new();
    sc.skip_ws();
    if sc.eat("]") {
        return Some(Some(Value::List(items)));
    }
    loop {
        let item = parse_scalar(sc, &[',', ']'], within, refs)?;
        items.push(item.unwrap_or_else(|| Value::Text(String::new())));
        sc.skip_ws();
        if sc.eat("]") {
            return Some(Some(Value::List(items)));
        }
        if !sc.eat(",") {
            return None;
        }
        // A comma after the last item adds nothing.
        sc.skip_ws();
        if sc.eat("]") {
            return Some(Some(Value::List(items)));
        }
    }
}

/// Parses a single value up to one of `terms` (or the end, if `terms` is
/// empty). Brackets and parentheses inside it must balance.
fn parse_scalar(
    sc: &mut Scanner<'_>,
    terms: &[char],
    within: Within,
    refs: &mut Refs,
) -> Option<Option<Value>> {
    sc.skip_ws();
    if sc.peek() == Some('"') {
        let start = sc.pos;
        let quoted = parse_quoted(sc)?;
        sc.watched_in_quote |= (start..sc.pos).contains(&sc.watch);
        return Some(Some(Value::Text(quoted)));
    }
    let start = sc.pos;
    let mut text = String::new();
    let mut depth = 0usize;
    // Where this scan tried a link, to remember if it comes to nothing.
    let mut tried = Vec::new();
    loop {
        let Some(c) = sc.peek() else {
            if terms.is_empty() {
                break;
            }
            sc.note_dead_end(&tried);
            return None;
        };
        if depth == 0 && terms.contains(&c) {
            break;
        }
        if let Some(e) = sc.eat_escape() {
            text.push(e);
            continue;
        }
        let at = sc.pos;
        if sc.rest().starts_with("[[") {
            // A link's value only. A line's is read once, from its start.
            if within == Within::Link {
                if sc.is_dead_end(at, terms, depth) {
                    sc.note_dead_end(&tried);
                    return None;
                }
                tried.push((at, terms.len(), depth));
            }
            if let Some(link) = parse_link(sc) {
                text.push_str(&sc.src[at..sc.pos]);
                refs.links.push(link);
                continue;
            }
        } else if sc.rest().starts_with("((")
            && let Some(id) = parse_block_ref(sc)
        {
            text.push_str(&sc.src[at..sc.pos]);
            refs.block_refs.push(id);
            continue;
        }
        match c {
            '`' if within == Within::Line => {
                skip_code_span(sc);
                text.push_str(&sc.src[at..sc.pos]);
                continue;
            }
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        text.push(c);
        sc.bump();
    }
    let untrimmed = &sc.src[start..sc.pos];
    let raw = untrimmed.trim();
    if raw.is_empty() {
        return Some(None);
    }
    if raw.starts_with("[[")
        && let from = start + (untrimmed.len() - untrimmed.trim_start().len())
        && let Some(link) = sc.whole_link(from, from + raw.len())
    {
        return Some(Some(Value::Link(link)));
    }
    let mut whole = Scanner::new(raw);
    if raw.starts_with("((")
        && let Some(id) = parse_block_ref(&mut whole).filter(|_| whole.at_end())
    {
        return Some(Some(Value::BlockRef(id)));
    }
    Some(Some(Value::Text(text.trim().to_owned())))
}

pub(crate) fn parse_quoted(sc: &mut Scanner<'_>) -> Option<String> {
    let start = sc.pos;
    sc.bump();
    let mut s = String::new();
    loop {
        match sc.bump() {
            Some('"') => return Some(s),
            Some('\\') => match sc.bump() {
                Some('n') => s.push('\n'),
                Some('r') => s.push('\r'),
                Some(c) => s.push(c),
                None => break,
            },
            Some(c) => s.push(c),
            None => break,
        }
    }
    sc.pos = start;
    None
}

/// Reads the items of a reference property's value, so that `a, [[b]]`,
/// `[a, [[b]]]` and `[[a]], [[b]]` all mean the same. Lists are flattened and
/// each text in them is split on its top-level commas, trimmed, with empty
/// pieces dropped. A comma inside `[[…]]` or `((…))` doesn't split, which is
/// how a name with a comma in it is written, and nor does one in a code span.
///
/// Text has lost its quotes and escapes by the time it is a [`Value`], so a
/// quoted or escaped comma splits here too: use `[[…]]` for those names.
pub fn ref_items(value: &Value) -> Vec<Value> {
    match value {
        Value::Text(text) => text_parts(text, true),
        Value::List(items) => items.iter().flat_map(ref_items).collect(),
        other => vec![other.clone()],
    }
}

/// Reads text as it should be shown: the links and block references written
/// in it as values, and the text between them as text. Text with neither is
/// returned as it is, in one piece.
#[must_use]
pub fn text_with_links(text: &str) -> Vec<Value> {
    text_parts(text, false)
}

/// Splits `text` into text, links and block references, and also on top-level
/// commas (trimming each piece) if `split`.
fn text_parts(text: &str, split: bool) -> Vec<Value> {
    let mut parts = Vec::new();
    let mut sc = Scanner::new(text);
    // Where the piece being read starts.
    let mut from = 0;
    while let Some(c) = sc.peek() {
        let at = sc.pos;
        let found = match c {
            '`' => {
                skip_code_span(&mut sc);
                continue;
            }
            _ => parse_reference(&mut sc),
        };
        match found {
            Some(v) if !split => {
                push_text(&mut parts, &text[from..at], false);
                parts.push(v);
                from = sc.pos;
            }
            Some(_) => {}
            None if split && c == ',' => {
                push_text(&mut parts, &text[from..at], true);
                sc.bump();
                from = sc.pos;
            }
            None => {
                sc.bump();
            }
        }
    }
    push_text(&mut parts, &text[from..], split);
    parts
}

/// The link or block reference the scanner is at, if it is at one.
fn parse_reference(sc: &mut Scanner<'_>) -> Option<Value> {
    if sc.rest().starts_with("[[") {
        parse_link(sc).map(Value::Link)
    } else if sc.rest().starts_with("((") {
        parse_block_ref(sc).map(Value::BlockRef)
    } else {
        None
    }
}

/// Adds `piece` as a value: when `whole`, trimmed and, if it is exactly one
/// link or block reference, as that.
fn push_text(parts: &mut Vec<Value>, piece: &str, whole: bool) {
    let piece = if whole { piece.trim() } else { piece };
    if piece.is_empty() {
        return;
    }
    if whole {
        let mut sc = Scanner::new(piece);
        if let Some(v) = parse_reference(&mut sc).filter(|_| sc.at_end()) {
            parts.push(v);
            return;
        }
    }
    parts.push(Value::Text(piece.to_owned()));
}

fn parse_block_ref(sc: &mut Scanner<'_>) -> Option<String> {
    let inner = sc.rest().strip_prefix("((")?;
    let end = inner.find("))")?;
    let id = inner[..end].trim();
    if id.is_empty() || id.contains(|c: char| c.is_whitespace() || c == '(' || c == ')') {
        return None;
    }
    sc.pos += 2 + end + 2;
    Some(id.to_owned())
}

/// How many links can be inside one another, which is far more than anyone
/// writes. A `[[` any deeper is text. Text arrives by sync and import, and
/// reading it recurses, so without a limit enough brackets would overflow the
/// stack and take the process with them.
///
/// A link is read once and remembered, so one first met inside others that
/// came to nothing keeps the room it had there. That only tells past the
/// limit, and reading it afresh at each depth would make unclosed brackets
/// quadratic.
const MAX_LINK_NESTING: usize = 32;

/// Parses `[[…]]`. If what follows the name isn't qualifiers, as in
/// `[[Learning #rust and more]]`, everything up to the first `]]` is taken as
/// the name. That is not so if it holds another `[[`, which is then a link of
/// its own, or a qualifier's value that isn't well-formed: those are mistakes,
/// or another app's nested links, and nobody means them as a name.
pub(crate) fn parse_link(sc: &mut Scanner<'_>) -> Option<Link> {
    if sc.links_open == MAX_LINK_NESTING {
        return None;
    }
    let key = (sc.pos, sc.src.len());
    // Nearly every link is on its own, with nothing to look up.
    if let Some(known) = sc.memo.as_ref().and_then(|memo| memo.links.get(&key)) {
        let found = known.clone();
        sc.pos = found.stop;
        if found.watched_in_quote {
            sc.watched_in_quote = true;
        }
        // Only reading around a failure asks for a link twice, so don't count
        // on whatever holds it being self-contained.
        sc.strayed = true;
        return found.link;
    }
    let quoted_before = std::mem::take(&mut sc.watched_in_quote);
    let strayed_before = std::mem::take(&mut sc.strayed);
    let inside_link = sc.links_open != 0;
    sc.links_open += 1;
    let (link, reading) = read_link(sc);
    sc.links_open -= 1;
    sc.strayed |= reading == Reading::Other;
    // Only a link inside another is asked for again: by each link around it
    // that fails, and by the value that it is the whole of. Not remembering
    // the others saves copying most links.
    if inside_link {
        let found = Found {
            link: link.clone(),
            stop: sc.pos,
            watched_in_quote: sc.watched_in_quote,
            self_contained: !sc.strayed,
        };
        sc.memo.get_or_insert_default().links.insert(key, found);
    }
    if quoted_before {
        sc.watched_in_quote = true;
    }
    sc.strayed |= strayed_before;
    link
}

/// How [`read_link`] got its answer.
#[derive(Debug, PartialEq)]
enum Reading {
    /// A name, any qualifiers and the `]]` that closes them.
    Structured,
    /// No link, or one that is everything up to a `]]`.
    Other,
}

/// [`parse_link`], without remembering what was found.
fn read_link(sc: &mut Scanner<'_>) -> (Option<Link>, Reading) {
    let start = sc.pos;
    let watched_in_quote = sc.watched_in_quote;
    if let Some(link) = parse_structured_link(sc) {
        return (Some(link), Reading::Structured);
    }
    // It stops at a value it can't read.
    let at_value = sc.peek() == Some('(');
    sc.pos = start;
    sc.watched_in_quote = watched_in_quote;
    let link = if at_value { None } else { plain_link(sc) };
    (link, Reading::Other)
}

/// A link whose name is everything up to the first `]]`.
fn plain_link(sc: &mut Scanner<'_>) -> Option<Link> {
    let inner = sc.rest().strip_prefix("[[")?;
    // Stop at another `[[`, rather than look for a `]]` past it.
    let end = inner
        .as_bytes()
        .windows(2)
        .position(|w| w == b"]]" || w == b"[[")?;
    let name = inner[..end].trim();
    if name.is_empty() || !inner[end..].starts_with("]]") {
        return None;
    }
    sc.pos += 2 + end + 2;
    Some(Link {
        name: name.to_owned(),
        qualifiers: Vec::new(),
    })
}

fn parse_structured_link(sc: &mut Scanner<'_>) -> Option<Link> {
    if !sc.eat("[[") {
        return None;
    }
    let mut name = String::new();
    while !sc.rest().starts_with("]]") && !sc.at_qualifier() {
        if let Some(e) = sc.eat_escape() {
            name.push(e);
        } else if sc.rest().starts_with("[[") {
            return None;
        } else {
            name.push(sc.bump()?);
        }
    }
    let mut qualifiers = Vec::new();
    while sc.eat("#") {
        let key = parse_key(sc)?;
        let mut ignored = Refs::default();
        let value = match sc.peek() {
            Some('(') => parse_paren_value(sc, &mut ignored)?,
            _ => None,
        };
        qualifiers.push(Qualifier { key, value });
    }
    let name = name.trim();
    (sc.eat("]]") && !name.is_empty()).then(|| Link {
        name: name.to_owned(),
        qualifiers,
    })
}

/// What [`parse_link`] found somewhere, to save finding it again.
#[derive(Debug, Clone)]
struct Found {
    link: Option<Link>,
    /// Where it left the scanner.
    stop: usize,
    /// Whether it read the watched byte in quotes.
    watched_in_quote: bool,
    /// Whether it and every link in it were structured, so that reading it
    /// looked at nothing past `stop` that mattered, and it would read the
    /// same from text that stopped there.
    self_contained: bool,
}

pub(crate) struct Scanner<'a> {
    pub(crate) src: &'a str,
    pub(crate) pos: usize,
    /// A byte to watch: the one after a bracketed key's `]]`, which a quoted
    /// value holds only if it holds the `]]` too, since a quote starts at a
    /// `"` and that byte is a `:`. `usize::MAX` watches nothing.
    watch: usize,
    /// Whether a quoted value read so far holds the watched byte.
    watched_in_quote: bool,
    /// How many links are being read, each inside the last.
    links_open: usize,
    /// Whether a link has failed, or wasn't structured, since this was last
    /// cleared.
    strayed: bool,
    /// Made when first there is something to remember, which for most text
    /// is never.
    memo: Option<Box<Memo>>,
}

/// What a scanner has learnt by going over nested links. Without it, a link
/// is read again by every one around it that fails, and each level of nesting
/// multiplies the work.
#[derive(Default)]
struct Memo {
    /// What [`parse_link`] has found, by where it started and where the text
    /// ended, which [`Scanner::whole_link`] brings forward.
    links: HashMap<(usize, usize), Found>,
    /// Places a qualifier's value reached and never ended, so neither will
    /// another that reaches one with as many brackets open, or more. Keyed by
    /// position, by where the text ended, and by how many characters would
    /// have ended the value, which tells a list's item from a value on its
    /// own; holds the fewest brackets.
    dead_ends: HashMap<(usize, usize, usize), usize>,
}

impl<'a> Scanner<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            watch: usize::MAX,
            watched_in_quote: false,
            links_open: 0,
            strayed: false,
            memo: None,
        }
    }

    /// The link that is all of the text from `start` to `end`, read as though
    /// the text stopped there.
    fn whole_link(&mut self, start: usize, end: usize) -> Option<Link> {
        let (src, pos) = (self.src, self.pos);
        // Nothing reads the watched byte of a value's own link.
        let watched_in_quote = self.watched_in_quote;
        let key = (start, src.len());
        let link = match self.memo.as_ref().and_then(|memo| memo.links.get(&key)) {
            Some(found) if found.self_contained && found.stop == end => found.link.clone(),
            _ => {
                self.src = &src[..end];
                self.pos = start;
                let link = parse_link(self).filter(|_| self.at_end());
                self.src = src;
                link
            }
        };
        self.pos = pos;
        self.watched_in_quote = watched_in_quote;
        link
    }

    fn is_dead_end(&self, at: usize, terms: &[char], depth: usize) -> bool {
        let key = (at, self.src.len(), terms.len());
        self.memo
            .as_ref()
            .and_then(|memo| memo.dead_ends.get(&key))
            .is_some_and(|&fewest| depth >= fewest)
    }

    fn note_dead_end(&mut self, tried: &[(usize, usize, usize)]) {
        for &(at, terms, depth) in tried {
            let key = (at, self.src.len(), terms);
            let memo = self.memo.get_or_insert_default();
            let fewest = memo.dead_ends.entry(key).or_insert(depth);
            *fewest = depth.min(*fewest);
        }
    }

    pub(crate) fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    pub(crate) fn peek(&self) -> Option<char> {
        #[cfg(test)]
        tests::count_step();
        self.rest().chars().next()
    }

    pub(crate) fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    pub(crate) fn eat(&mut self, s: &str) -> bool {
        let matched = self.rest().starts_with(s);
        if matched {
            self.pos += s.len();
        }
        matched
    }

    pub(crate) fn eat_escape(&mut self) -> Option<char> {
        let mut chars = self.rest().chars();
        if chars.next()? != '\\' {
            return None;
        }
        let c = chars.next().filter(|&c| is_escapable(c))?;
        self.pos += 1 + c.len_utf8();
        Some(c)
    }

    pub(crate) fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.pos += 1;
        }
    }

    pub(crate) fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn at_list_start(&self) -> bool {
        self.rest().starts_with('[') && !self.rest().starts_with("[[")
    }

    fn at_qualifier(&self) -> bool {
        self.rest()
            .strip_prefix('#')
            .is_some_and(|r| r.starts_with("[[") || r.chars().next().is_some_and(is_key_start))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// How many more characters this thread's parsers may look at.
        static STEPS_LEFT: Cell<usize> = const { Cell::new(usize::MAX) };
    }

    pub(super) fn count_step() {
        STEPS_LEFT.set(
            STEPS_LEFT
                .get()
                .checked_sub(1)
                .expect("the parser is reading the same text over and over"),
        );
    }

    // Work is counted rather than timed, and stops the test when it is spent:
    // a parser that reads each level of nesting again for the one around it
    // would take for ever over these.
    #[test]
    fn nesting_doesnt_multiply_the_work() {
        let unclosed = |unit: &str, n| unit.repeat(n);
        let closed = |open: &str, close: &str, n| open.repeat(n) + &close.repeat(n);
        let n = 64;
        for (text, per_byte) in [
            (unclosed("[[#t(", n), 20),
            (unclosed("[[#t([ ", n), 20),
            (unclosed("[[a#t(", n) + "]]", 20),
            (closed("[[a#t(", ")]]", n), 20),
            (closed("[[a#t([ ", "])]]", n), 20),
        ] {
            for parse in [
                |text: &str| drop(crate::parse_query(text)),
                |text: &str| drop(parse_block(text)),
            ] {
                STEPS_LEFT.set(per_byte * text.len());
                parse(&text);
            }
        }
        STEPS_LEFT.set(usize::MAX);
    }

    #[test]
    fn links_nest_only_so_far() {
        let nested = |n: usize| "[[a#k(".repeat(n) + "x" + &")]]".repeat(n);
        // How many links are read as links, following each one's value in.
        let depth = |n: usize| {
            let mut found = parse_block(&nested(n)).links.remove(0);
            let mut depth = 1;
            while let Some(Value::Link(inner)) = found.qualifiers[0].value.take() {
                found = inner;
                depth += 1;
            }
            let innermost = (n - depth > 0).then(|| {
                let inside = n - depth;
                "[[a#k(".repeat(inside) + "x" + &")]]".repeat(inside)
            });
            assert_eq!(
                found_text(&parse_block(&nested(n)).links[0]),
                innermost.unwrap_or_else(|| "x".to_owned())
            );
            depth
        };
        fn found_text(link: &Link) -> String {
            match link.qualifiers[0].value.as_ref() {
                Some(Value::Link(inner)) => found_text(inner),
                Some(Value::Text(text)) => text.clone(),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(depth(MAX_LINK_NESTING), MAX_LINK_NESTING);
        assert_eq!(depth(MAX_LINK_NESTING + 1), MAX_LINK_NESTING);
        assert_eq!(depth(MAX_LINK_NESTING * 3), MAX_LINK_NESTING);
    }

    #[test]
    fn links_side_by_side_are_not_nested() {
        let n = MAX_LINK_NESTING * 3;
        assert_eq!(parse_block(&"[[a]] ".repeat(n)).links.len(), n);
    }

    // What is past the limit is text, and a link written out again keeps it
    // that way, quoting it where it would otherwise read as a link.
    #[test]
    fn a_link_past_the_limit_is_written_back_as_it_was_read() {
        for n in [MAX_LINK_NESTING, MAX_LINK_NESTING + 1, MAX_LINK_NESTING * 2] {
            let text = "[[a#k(".repeat(n) + "x" + &")]]".repeat(n);
            let link = parse_block(&text).links.remove(0);
            let written = crate::format_link(&link);
            assert_eq!(parse_block(&written).links, [link]);
        }
    }

    // As much as anything sends, on a stack no bigger than any that parses:
    // WASM's is 1 MiB, and Rayon's and Android's threads have more.
    #[test]
    fn no_depth_of_brackets_overflows_the_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                // Many times what the stack would take without the limits.
                let n = 2_000;
                let links = "[[a#k(".repeat(n) + &")]]".repeat(n);
                // The most a query can take of both at once.
                let both = "#k(".repeat(128) + &"[[a#k(".repeat(n);
                for text in [
                    links,
                    "[[a#k([".repeat(n),
                    both,
                    "~".repeat(n * 10),
                    "(".repeat(n * 10),
                    "a|".repeat(n * 10),
                ] {
                    drop(crate::parse_query(&text));
                    drop(parse_block(&text));
                    drop(parse_block(&format!("k:: {text}")));
                    drop(parse_block(&format!("##query({text})")));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    // A link that failed somewhere inside may read differently from less text,
    // so it isn't taken for the value it makes up without reading that again.
    #[test]
    fn a_link_with_a_failure_inside_is_read_again_as_a_value() {
        let block = parse_block("[[a#k([,[[a#k([[#t((((]])]]])]]");
        assert_eq!(
            block.links[0].qualifiers[0].value,
            Some(Value::List(vec![text(""), text("[[a#k([[#t((((]])]]")]))
        );
    }

    // A form feed or a newline isn't skipped before a value, only trimmed off
    // it.
    #[test]
    fn a_value_that_is_a_link_can_have_space_about_it() {
        let block = parse_block("[[a#k(\u{c}[[b]] )]]");
        assert_eq!(
            block.links[0].qualifiers[0].value,
            Some(Value::Link(link("b")))
        );
    }

    // A value that is a link is read from the text up to where the value ends.
    // The `[[#t(` in this one is no link there, though it is one, by its first
    // `]]`, where the text goes on.
    #[test]
    fn a_value_is_read_as_far_as_it_goes() {
        let block = parse_block("[[a#k([[#t(]])]]");
        assert_eq!(
            block.links[0].qualifiers[0].value,
            Some(Value::Text("[[#t(]]".to_owned()))
        );
    }

    fn text(s: &str) -> Value {
        Value::Text(s.to_owned())
    }

    fn link(name: &str) -> Link {
        Link {
            name: name.to_owned(),
            qualifiers: Vec::new(),
        }
    }

    fn props(src: &str) -> Vec<(String, Option<Value>)> {
        parse_block(src)
            .properties
            .into_iter()
            .map(|p| (p.key, p.value))
            .collect()
    }

    fn prop(key: &str, value: Option<Value>) -> (String, Option<Value>) {
        (key.to_owned(), value)
    }

    /// A key is skipped whole, even a bracketed one that would not do as a
    /// link: the parameter ends where the query parser would end it.
    #[test]
    fn a_bracketed_key_in_a_parameter_is_read_as_a_key() {
        assert_eq!(
            parse_meta_line("##k(#[[#a#(]])"),
            Some(("k".to_owned(), Some("#[[#a#(]]".to_owned())))
        );
    }

    /// A comma inside brackets is part of the value; one after they close
    /// ends it.
    #[test]
    fn a_list_splits_after_brackets_close() {
        assert_eq!(
            props("k:: [(a, b), c]"),
            [prop(
                "k",
                Some(Value::List(vec![text("(a, b)"), text("c")]))
            )]
        );
    }

    /// A link's qualifier can hold `]]` and `::` in its value, and a bracketed
    /// key ends at the first `]]`, so a line that began with such a link was
    /// read as a key and a value, and the link was lost. The `block` fuzz
    /// target found it by formatting a link and reading it back.
    #[test]
    fn a_link_with_a_separator_in_a_qualifier_is_not_a_bracketed_key() {
        let line = r#"[[Book#author("a ]]:: [[Jane]]")]]"#;
        assert_eq!(parse_property_line(line), None, "{line}");
        let block = parse_block(line);
        assert!(block.properties.is_empty(), "{line}");
        assert_eq!(block.links.len(), 1, "{line}");
        assert_eq!(block.links[0].name, "Book", "{line}");
        // As the fuzzer had it: a link read out of text, written and read again.
        let read = parse_block("See [[b#a(x ]]:: [[c]])]]");
        let [link] = read.links.as_slice() else {
            panic!("one link: {:?}", read.links);
        };
        assert_eq!(
            parse_block(&crate::format::format_link(link)).links,
            std::slice::from_ref(link)
        );
    }

    /// An unquoted `]]` ends a bracketed key even where a link could read on
    /// past it, so a key like `a#b(c` can be written before any value. The
    /// `block` fuzz target found `[[b#a/(x]]:: )]]` read as a link.
    #[test]
    fn an_unquoted_separator_ends_a_bracketed_key_before_a_closing_parenthesis() {
        for (line, key, value) in [
            ("[[b#a(x]]:: )]]", "b#a(x", ")]]"),
            (
                "[[Book#author(a ]]:: [[Jane]])]]",
                "Book#author(a",
                "[[Jane]])]]",
            ),
        ] {
            assert_eq!(
                parse_property_line(line),
                Some((key.to_owned(), Some(text(value)))),
                "{line}"
            );
        }
    }

    #[test]
    fn a_property_line_takes_a_bracketed_key() {
        for (line, key) in [
            ("[[x:y]]:: 1", "x:y"),
            ("[[-z]]:: 1", "-z"),
            ("[[a(b)]]:: 1", "a(b)"),
            ("[[ two words ]]:: 1", "two words"),
            ("[[a]]:: 1", "a"),
            ("  [[123]]:: 1", "123"),
        ] {
            assert_eq!(
                parse_property_line(line),
                Some((key.to_owned(), Some(text("1")))),
                "{line}"
            );
        }
        // Not property lines: nothing after the brackets, a space before the
        // `::`, an empty or nested key, or a bracketed key with no `::` space.
        for line in [
            "[[x]]",
            "[[x]] :: 1",
            "[[]]:: 1",
            "[[a[b]]:: 1",
            "[[x]]::1",
            "[[x]] and [[y]]:: 1",
        ] {
            assert_eq!(parse_property_line(line), None, "{line}");
        }
        let block = parse_block("[[x:y]]:: see [[Link]]");
        assert_eq!(block.properties.len(), 1);
        assert_eq!(block.links, vec![link("Link")]);
    }

    #[test]
    fn property_lines() {
        assert_eq!(
            props("type:: person\nborn:: 1970-01-01\nDue date:: tomorrow"),
            vec![
                prop("type", Some(text("person"))),
                prop("born", Some(text("1970-01-01"))),
                prop("Due date", Some(text("tomorrow"))),
            ]
        );
        assert_eq!(props("empty::"), vec![prop("empty", None)]);
        let lines: Vec<_> = "#flag\n  #[[Due date]]\nkey:: v"
            .lines()
            .map(|l| parse_property_line(l).unwrap())
            .collect();
        assert_eq!(
            lines,
            vec![
                prop("flag", None),
                prop("Due date", None),
                prop("key", Some(text("v")))
            ]
        );
        assert_eq!(
            props("  indented:: yes"),
            vec![prop("indented", Some(text("yes")))]
        );
    }

    #[test]
    fn not_property_lines() {
        for line in [
            "http://example.com::x",
            "no space::after",
            "- bullet:: no",
            "#tag:: no",
            "key :: no",
            ":: no",
            // Prose with a code span that holds `::` (issue 91).
            "An entity with `favourite:: true` is listed on the left.",
            "`code` then key:: value",
        ] {
            assert!(parse_property_line(line).is_none(), "{line}");
        }
        assert!(props("An entity with `favourite:: true` is listed.").is_empty());
        assert!(!is_properties_block(
            "An entity with `favourite:: true` is listed."
        ));
    }

    #[test]
    fn line_values() {
        assert_eq!(
            parse_line_value("[a, b, [[C]]]"),
            Value::List(vec![text("a"), text("b"), Value::Link(link("C"))])
        );
        assert_eq!(parse_line_value("[[Jane]]"), Value::Link(link("Jane")));
        assert_eq!(parse_line_value("((abc))"), Value::BlockRef("abc".into()));
        assert_eq!(parse_line_value("\"quoted, text\""), text("quoted, text"));
        assert_eq!(parse_line_value("a, b"), text("a, b"));
        assert_eq!(
            parse_line_value("met [[Jane]] at lunch"),
            text("met [[Jane]] at lunch")
        );
        assert_eq!(parse_line_value(r"C:\Users\me"), text(r"C:\Users\me"));
        assert_eq!(parse_line_value("\"unterminated"), text("\"unterminated"));
        assert_eq!(parse_line_value("[unterminated"), text("[unterminated"));
        assert_eq!(parse_line_value("[a] and more"), text("[a] and more"));
        assert_eq!(parse_line_value("\"a\" b"), text("\"a\" b"));
        // A comma after the last item adds nothing, and one between two does.
        let list = |items: &[&str]| Value::List(items.iter().map(|s| text(s)).collect());
        assert_eq!(parse_line_value("[a, b, ]"), list(&["a", "b"]));
        assert_eq!(parse_line_value("[a,,b]"), list(&["a", "", "b"]));
    }

    /// Nothing in a code span is a link, or ends an item, as in prose.
    #[test]
    fn code_spans_in_line_values_are_opaque() {
        for line in [
            "k:: `[[x]]`",
            "k:: see `((x))` there",
            "k:: [`a, [[x]]`]",
            "k:: [a `] [[x]]` b, c] and",
        ] {
            let block = parse_block(line);
            assert!(block.links.is_empty(), "{line}");
            assert!(block.block_refs.is_empty(), "{line}");
        }
        assert_eq!(
            parse_line_value("[`a, b`, c]"),
            Value::List(vec![text("`a, b`"), text("c")])
        );
        assert_eq!(
            ref_items(&text("`a, [[b]]`, c")),
            [text("`a, [[b]]`"), text("c")]
        );
        assert_eq!(text_with_links("`[[a]]`"), [text("`[[a]]`")]);
        // A backtick in a link's qualifier can't pair with one after the link.
        let [link] = parse_block("k:: [[x#y(a`b)]] and `code`")
            .links
            .try_into()
            .unwrap();
        assert_eq!(link.qualifiers[0].value, Some(text("a`b")));
    }

    #[test]
    fn a_list_that_is_read_as_text_is_broken() {
        for line in ["k:: [a, b (c]", "k:: [a, b]]", r#"k:: [a, "b" c]"#] {
            assert!(is_broken_list(line), "{line}");
        }
        for line in [
            "k:: [a, b]",
            r#"k:: "[a, b (c]""#,
            "k:: [a](https://example.com)",
            "k:: [[a]], [[b]]",
            "k:: a [b]",
            "k::",
            "#k",
        ] {
            assert!(!is_broken_list(line), "{line}");
        }
    }

    #[test]
    fn reference_items_split_on_commas_outside_links() {
        let items = |s: &str| ref_items(&parse_line_value(s));
        let want = vec![Value::Link(link("a")), Value::Link(link("b"))];
        assert_eq!(items("[[a]], [[b]]"), want);
        assert_eq!(items("[a, [[b]]]").len(), 2);
        assert_eq!(items(" [[a]] ,b"), vec![Value::Link(link("a")), text("b")]);
        assert_eq!(
            items("[[a, b]], c"),
            vec![Value::Link(link("a, b")), text("c")]
        );
        assert_eq!(items("x [[a, b]] y"), vec![text("x [[a, b]] y")]);
        assert_eq!(
            items("((abc)), d"),
            vec![Value::BlockRef("abc".into()), text("d")]
        );
        assert_eq!(items("a,, ,b"), vec![text("a"), text("b")]);
        assert_eq!(items("[[a]]"), vec![Value::Link(link("a"))]);
        assert!(items(",").is_empty());
    }

    #[test]
    fn text_with_links_keeps_the_text_between() {
        assert_eq!(
            text_with_links("a, [[b]] c"),
            vec![text("a, "), Value::Link(link("b")), text(" c")]
        );
        assert_eq!(text_with_links("plain, text"), vec![text("plain, text")]);
        assert_eq!(text_with_links("[[unclosed"), vec![text("[[unclosed")]);
    }

    #[test]
    fn inline_properties() {
        assert_eq!(
            props("Call #status about #project, see #[[due date]]."),
            vec![
                prop("status", None),
                prop("project", None),
                prop("due date", None),
            ]
        );
    }

    #[test]
    fn tag_keys_include_combining_marks() {
        assert_eq!(props("#cafe\u{301}"), vec![prop("cafe\u{301}", None)]);
        assert_eq!(props("#caf\u{e9}"), vec![prop("caf\u{e9}", None)]);
    }

    #[test]
    fn a_tag_has_no_value() {
        // What follows a tag is text, whatever it looks like.
        assert_eq!(props("#p(a)"), vec![prop("p", None)]);
        assert_eq!(props("#p([a, b])"), vec![prop("p", None)]);
        assert_eq!(props("#p(a)#p(b)"), vec![prop("p", None)]);
        assert_eq!(props("#a(#b)"), vec![prop("a", None), prop("b", None)]);
        assert_eq!(props("#p()"), vec![prop("p", None)]);
        let block = parse_block("#p([[Jane]]) and #q(((abc)))");
        assert_eq!(
            block.links,
            vec![link("Jane")],
            "a link in the text is a link"
        );
        assert_eq!(block.block_refs, vec!["abc".to_owned()]);
    }

    #[test]
    fn tags_may_abut() {
        assert_eq!(props("#a#b"), vec![prop("a", None), prop("b", None)]);
        assert_eq!(props("#a x#b"), vec![prop("a", None)], "not after a word");
    }

    #[test]
    fn inline_property_spans() {
        let src = "go #to(there) and #[[far away]]";
        let block = parse_block(src);
        let spans: Vec<_> = block
            .properties
            .iter()
            .map(|p| &src[p.span.clone()])
            .collect();
        assert_eq!(spans, ["#to", "#[[far away]]"]);
    }

    #[test]
    fn not_tags() {
        for src in [
            "# Heading",
            "## Heading",
            "issue #123",
            "foo#bar",
            "https://example.com/#frag",
            "`#code`",
            "``a `#b` c``",
            r"\#escaped",
            "#[[ ]]",
            "[see](#heading)",
            "#[[a[b]]",
            "``a #b`` c",
            "`a`` #b` c",
            "```\n#fenced\n```",
            "~~~~\n#fenced\n~~~\n#still\n~~~~",
        ] {
            assert_eq!(props(src), vec![], "{src}");
        }
    }

    #[test]
    fn a_line_that_closes_its_own_fence_is_not_one() {
        for src in [
            "```x``` then\nsee [[Link]] #tag",
            "~~~x~~~ then\nsee [[Link]] #tag",
        ] {
            let block = parse_block(src);
            assert_eq!(block.links, vec![link("Link")], "{src}");
            assert_eq!(block.properties.len(), 1, "{src}");
        }
        // A longer tilde run inside is not a closer for a shorter opener's
        // line, but a real info string is still a fence.
        assert_eq!(props("```rust\n#fenced\n```"), vec![]);
        assert_eq!(props("~~~a ~~ b\n#fenced\n~~~"), vec![]);
    }

    #[test]
    fn tags_after_code_and_fences() {
        assert_eq!(props("`code` #tag"), vec![prop("tag", None)]);
        assert_eq!(props("```\nx\n```\n#tag"), vec![prop("tag", None)]);
        assert_eq!(props("(#tag)"), vec![prop("tag", None)]);
        assert_eq!(props("[x] (#tag)"), vec![prop("tag", None)]);
        assert_eq!(props("unclosed `` #tag"), vec![prop("tag", None)]);
        assert_eq!(props("not a link [[ #tag"), vec![prop("tag", None)]);
        assert_eq!(props("not a ref (( #tag"), vec![prop("tag", None)]);
        assert_eq!(props("#tag."), vec![prop("tag", None)]);
        assert_eq!(props("#v1.2"), vec![prop("v1.2", None)]);
        assert_eq!(props("#area/work"), vec![prop("area/work", None)]);
    }

    #[test]
    fn links() {
        let block =
            parse_block("See [[Jane]] and [[Jane#type(person)#born(1970-01-01)]] or [[C# notes]].");
        assert_eq!(
            block.links,
            vec![
                link("Jane"),
                Link {
                    name: "Jane".into(),
                    qualifiers: vec![
                        Qualifier {
                            key: "type".into(),
                            value: Some(text("person"))
                        },
                        Qualifier {
                            key: "born".into(),
                            value: Some(text("1970-01-01"))
                        },
                    ],
                },
                link("C# notes"),
            ]
        );
    }

    #[test]
    fn link_edge_cases() {
        let links = |s: &str| parse_block(s).links;
        assert_eq!(links("[[]]"), vec![]);
        assert_eq!(links("[[unclosed"), vec![]);
        assert_eq!(links("[[C#]]"), vec![link("C#")]);
        assert_eq!(links(r"[[F\#sharp]]"), vec![link("F#sharp")]);
        assert_eq!(
            links("[[Learning #1 and more]]"),
            vec![link("Learning #1 and more")]
        );
        let block = parse_block("[[x#y #k (z)]]");
        assert_eq!(
            (block.links, block.properties),
            (vec![link("x#y #k (z)")], vec![]),
            "nothing inside a link is a tag"
        );
        // Mistakes, and links that another app lets nest.
        for not_a_name in [
            "[[Name#bad(]]",
            "[[Jane#type(person]]",
            "[[Jane#type(person)(x)]]",
        ] {
            assert_eq!(links(not_a_name), vec![], "{not_a_name}");
        }
        for nested in ["[[a [[b]] c]]", "[[a#x [[b]] c]]", "[[a#x(y [[b]]"] {
            assert_eq!(links(nested), vec![link("b")], "{nested}");
        }
        assert_eq!(
            links("[[Book#author([[Jane]])]]"),
            vec![Link {
                name: "Book".into(),
                qualifiers: vec![Qualifier {
                    key: "author".into(),
                    value: Some(Value::Link(link("Jane")))
                }],
            }]
        );
        assert_eq!(
            links("[[X#[[multi word]]]]"),
            vec![Link {
                name: "X".into(),
                qualifiers: vec![Qualifier {
                    key: "multi word".into(),
                    value: None
                }]
            }]
        );
    }

    #[test]
    fn references_in_property_values() {
        let block = parse_block(
            "author:: [[Jane]]\nsee:: ((a)) and [[Ann]]\nquoted:: \"[[No]] ((no))\"\n##tag:: [[Bob]]",
        );
        assert_eq!(block.links, vec![link("Jane"), link("Ann"), link("Bob")]);
        assert_eq!(block.block_refs, vec!["a".to_owned()]);
    }

    #[test]
    fn markdown_links_to_entities_and_blocks_count_as_references() {
        let block = parse_block("[the graph]([[Graph view]]) and [a point](((abc-1))) here");
        assert_eq!(
            block
                .links
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>(),
            ["Graph view"]
        );
        assert_eq!(block.block_refs, vec!["abc-1".to_owned()]);
        assert!(parse_block("[x](`((abc))`)").block_refs.is_empty());
    }

    #[test]
    fn block_refs() {
        let block =
            parse_block("As ((0198f0c4-aaaa)) said, (( not a ref )), `((code))`, [((b))], ((c(d))");
        assert_eq!(
            block.block_refs,
            vec!["0198f0c4-aaaa".to_owned(), "b".to_owned()]
        );
        for call in ["print((x))", "f_((x))", "log2((x))"] {
            assert_eq!(parse_block(call).block_refs, Vec::<String>::new(), "{call}");
        }
        assert_eq!(parse_block("(x)((b)).").block_refs, vec!["b".to_owned()]);
    }

    #[test]
    fn properties_block() {
        assert!(is_properties_block("type:: journal\n\ndate:: 2026-10-25\n"));
        assert!(!is_properties_block("type:: journal\nand some text"));
        assert!(!is_properties_block(""));
        assert!(is_properties_block("#tag"));
        assert!(is_properties_block("#person #employee\nborn:: 1970"));
        assert!(is_properties_block("type:: person\n#flag"));
        assert!(!is_properties_block("#tag and prose"));
        assert!(!is_properties_block("#tag(1)"));
        assert!(!is_properties_block("#123"));
        assert!(is_properties_block(
            "type:: property\n##transitive\n##values(#type(place))"
        ));
    }

    #[test]
    fn meta_lines() {
        let meta = |s: &str, k: &str, p: Option<&str>| {
            assert_eq!(
                parse_meta_line(s),
                Some((k.to_owned(), p.map(str::to_owned))),
                "{s:?}"
            );
        };
        meta("##transitive", "transitive", None);
        meta("  ##inverse( children ) ", "inverse", Some("children"));
        meta("##values()", "values", None);
        meta("##[[odd key]](x)", "odd key", Some("x"));
        meta(
            "##values(#type(city) | #type(country))",
            "values",
            Some("#type(city) | #type(country)"),
        );
        meta(r"##values(a \) b)", "values", Some(r"a \) b"));
        meta(
            r#"##values("a)" | [[b)]])"#,
            "values",
            Some(r#""a)" | [[b)]]"#),
        );
        meta(r#"##values(O"Brien)"#, "values", Some(r#"O"Brien"#));
        // Found by fuzzing: a form feed isn't space between terms, so the
        // quote is part of the name and doesn't start a quoted one.
        meta("##values(a ~\u{c}\"b)", "values", Some("a ~\u{c}\"b"));
        // Found by fuzzing: the same at the start of the parameter. Trimming
        // the form feeds would leave a quote there, which reads as an
        // unterminated quoted name once the line is formatted and read again.
        meta(
            "##values(\u{c}\"\0 (place) | [[Earth]])",
            "values",
            Some("\u{c}\"\0 (place) | [[Earth]]"),
        );
        for not in [
            "## heading",
            "##",
            "###x",
            "##x(a",
            "##x(a) b",
            "##x.",
            "##x((a)",
            "a ##x",
            "#x",
        ] {
            assert_eq!(parse_meta_line(not), None, "{not:?}");
        }
    }

    /// A meta-property line isn't prose: the properties in its parameter
    /// aren't the block's, but the links in it are.
    #[test]
    fn meta_lines_in_blocks() {
        let text = "type:: property\n##values(#type([[place]]) | x)\n##transitive";
        let block = parse_block(text);
        assert_eq!(block.properties.len(), 1);
        assert_eq!(
            block
                .meta
                .iter()
                .map(|m| &text[m.span.clone()])
                .collect::<Vec<_>>(),
            ["##values(#type([[place]]) | x)", "##transitive"]
        );
        assert_eq!(block.links, [link("place")]);
        assert!(parse_block("##values(#k(a) &)").links.is_empty());
    }

    #[test]
    fn meta_value_lines() {
        let value = |line: &str| parse_meta_value_line(line);
        assert_eq!(
            value("##tag:: person"),
            Some(("tag".into(), Some(text("person"))))
        );
        assert_eq!(
            value("  ##tag:: [person, [[Ann]]] "),
            Some((
                "tag".into(),
                Some(Value::List(vec![text("person"), Value::Link(link("Ann"))]))
            ))
        );
        assert_eq!(value("##journal::"), Some(("journal".into(), None)));
        assert_eq!(
            value("##[[odd key]]:: x"),
            Some(("odd key".into(), Some(text("x"))))
        );
        for not in [
            "##tag",
            "##tag(x)",
            "##tag::x",
            "##tag :: x",
            "tag:: x",
            "# #tag:: x",
            "###tag:: x",
            "##:: x",
            "##k(a):: b",
        ] {
            assert_eq!(value(not), None, "{not:?}");
        }
        // Neither form is the other's.
        assert_eq!(parse_meta_line("##tag:: x"), None);
        assert_eq!(parse_property_line("##tag:: x"), None);
        assert!(is_properties_block("##tag:: [a, b]\nnote:: x"));
    }

    #[test]
    fn meta_value_lines_in_blocks() {
        let text = "type:: x\n##tag:: [[Ann]]\n##values(#a)\n##journal::";
        let block = parse_block(text);
        let seen: Vec<_> = block
            .meta
            .iter()
            .map(|m| {
                (
                    &text[m.span.clone()],
                    m.value.is_some(),
                    m.parameter.is_some(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("##tag:: [[Ann]]", true, false),
                ("##values(#a)", false, true),
                ("##journal::", false, false),
            ]
        );
        assert_eq!(block.links, [link("Ann")]);
        assert_eq!(block.properties.len(), 1, "a ## line is not a property");
    }

    /// Found by fuzzing: `##key::` with nothing after it has neither a value
    /// nor a parameter, so it can't be told from `##key` by what it holds. It
    /// is still the value form, which is the one that reads it.
    #[test]
    fn a_meta_value_line_may_have_no_value() {
        let block = parse_block("##k:: \n##[[a::b]]");
        let seen: Vec<_> = block
            .meta
            .iter()
            .map(|m| (m.key.as_str(), m.value.is_some(), m.parameter.is_some()))
            .collect();
        assert_eq!(seen, [("k", false, false), ("a::b", false, false)]);
        assert_eq!(parse_meta_line("##k:: "), None);
        assert_eq!(parse_meta_value_line("##k:: "), Some(("k".into(), None)));
        assert_eq!(
            parse_meta_line("##[[a::b]]"),
            Some(("a::b".into(), None)),
            "a `::` inside a bracketed key is part of the key"
        );
    }

    #[test]
    fn a_properties_block_is_known_by_its_first_line() {
        let yes = |text: &str| parse_properties_block(text).is_some();
        assert!(yes("type:: person"));
        assert!(
            yes("\n\n  born:: 1970\nsome prose"),
            "blank lines don't count"
        );
        assert!(yes("#person"));
        assert!(yes("#a #[[b c]]"));
        assert!(yes("##journal(2026-10-09)"));
        assert!(yes("##tag:: [a]"));
        assert!(!yes("prose\ntype:: person"), "prose first");
        assert!(!yes("#todo buy milk"), "a tag in prose");
        assert!(!yes("#a."), "a full stop isn't part of a tag");
        assert!(!yes("#123"));
        assert!(!yes(""));
        assert!(!yes(" \n\t\n"));
        assert!(!yes("- bullet:: no"));
    }

    #[test]
    fn a_blob_line_first_makes_a_blob_not_a_properties_block() {
        let yes = |text: &str| parse_properties_block(text).is_some();
        assert!(!yes("##blob(abc, image/png, 1)"));
        assert!(!yes("\n  ##Blob(x)\ncaption"));
        assert!(!yes("##blob:: x"));
        assert!(!yes("##blob"));
        // Anywhere else, or another key, it is as any `##` line is.
        assert!(yes("kind:: a\n##blob(abc, image/png, 1)"));
        assert!(yes("##blobs(x)"));
        assert!(yes("##block(x)"));
    }

    #[test]
    fn fenced_code_in_a_properties_block_is_stray() {
        let text = "a:: 1\n```\nb:: 2\n#c\n```\nd:: 3\n~~~x~~~";
        let found = parse_properties_block(text).unwrap();
        let keys: Vec<_> = found.block.properties.iter().map(|p| &*p.key).collect();
        assert_eq!(keys, ["a", "d"]);
        let stray: Vec<_> = found.stray.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(stray, ["```", "b:: 2", "#c", "```", "~~~x~~~"]);
        // An unclosed fence runs to the end.
        let found = parse_properties_block("a:: 1\n```\nb:: 2").unwrap();
        assert_eq!(found.block.properties.len(), 1);
        // A block can't start with a fence, whatever follows.
        assert!(parse_properties_block("```\na:: 1\n```").is_none());
    }

    #[test]
    fn prose_in_a_properties_block_is_stray() {
        let text = "type:: person\nMet at [[Summit]] #oops\n#a #b\r\n\nborn:: 1970";
        let found = parse_properties_block(text).unwrap();
        let stray: Vec<_> = found.stray.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(stray, ["Met at [[Summit]] #oops"]);
        let keys: Vec<_> = found
            .block
            .properties
            .iter()
            .map(|p| p.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["type", "a", "b", "born"],
            "the stray line adds nothing"
        );
        assert!(
            found.block.links.is_empty(),
            "a stray line's links aren't read"
        );
        let spans: Vec<_> = found
            .block
            .properties
            .iter()
            .map(|p| &text[p.span.clone()])
            .collect();
        assert_eq!(spans, ["type:: person", "#a", "#b", "born:: 1970"]);
    }

    #[test]
    fn tag_lines() {
        for yes in ["#a", "  #a  #b ", "#a#b", "#[[b c]] #d", "\t#a"] {
            assert!(is_tags_line(yes), "{yes:?}");
        }
        for no in ["", "  ", "a", "#a b", "#a. #b", "# a", "#", "#a x#b", "##a"] {
            assert!(!is_tags_line(no), "{no:?}");
        }
    }

    #[test]
    fn bare_keys() {
        assert!(is_bare_key("status"));
        assert!(is_bare_key("area/work"));
        assert!(!is_bare_key("due date"));
        assert!(!is_bare_key("trailing."));
        assert!(!is_bare_key("123"));
        assert!(!is_bare_key(""));
    }
}

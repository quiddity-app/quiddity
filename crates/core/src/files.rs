//! Exporting a whole graph to a directory of Markdown files, and importing
//! one, either Quiddity's own export or a Logseq graph.
//!
//! ```text
//! export/
//!   quiddity.json        marks the directory as a Quiddity export
//!   quiddity.toml        the graph's settings, if any are set
//!   entities/Jane.md
//!   entities/Jane 2.md   same name, different entity
//!   journals/2026-10-25.md
//! ```

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use jiff::civil::Date;
use quiddity_syntax::{
    Link, PropertyStyle, Value, fold, format_meta_line, format_property_line, normalise_name,
    parse_block, parse_meta_line, parse_property_line,
};
use tracing::{debug, instrument, trace, warn};

use crate::merge::is_spent_duplicate;
use crate::outline::{
    Indent, Outline, OutlineBlock, PageTimes, export_entity, import_outline, import_outline_at,
    parse_outline,
};
use crate::{BlockId, Graph, Identity, Index, Result, Settings};

pub const MANIFEST: &str = "quiddity.json";
const MANIFEST_BODY: &str = "{\"format\": \"quiddity\", \"version\": 1}\n";
/// The graph's settings: see [`Settings`].
pub const SETTINGS: &str = "quiddity.toml";

/// Writes every entity to `dir`, which must be empty or not yet exist.
/// Returns the number of files written.
///
/// If writing fails part way, what was written is removed (the directory too,
/// if it was made for this), so that the export can be tried again: it
/// refuses a directory that isn't empty, which a half-written one would be.
#[instrument(level = "debug", skip(graph), fields(dir = %dir.display()))]
pub fn export_dir(graph: &Graph, dir: &Path) -> Result<usize> {
    let existed = dir.exists();
    if existed && fs::read_dir(dir)?.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} is not empty", dir.display()),
        )
        .into());
    }
    // Only Windows limits the whole path. Cutting names for it elsewhere would
    // make an export's file names depend on where it was written.
    removing_on_failure(dir, existed, || write_export(graph, dir, cfg!(windows)))
}

/// Runs `write`, which fills `dir`. If it fails, takes out what it wrote and
/// returns its error: the directory itself unless it `existed` already, and
/// then only what is in it, which the caller found empty.
fn removing_on_failure<T>(
    dir: &Path,
    existed: bool,
    write: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let result = write();
    if result.is_err() {
        discard_export(dir, existed);
    }
    result
}

/// Takes out an export that [`export_dir`] has written into `dir`, for a
/// caller whose own later step failed (the files of binaries, say) and that
/// would leave an export without them: the directory, unless it `existed`
/// before, and then only what is in it.
///
/// Only for a directory `export_dir` has just succeeded in: it removes
/// everything in it, and `export_dir` refuses one that had anything in it.
pub fn discard_export(dir: &Path, existed: bool) {
    let removed = if existed {
        empty_dir(dir)
    } else {
        fs::remove_dir_all(dir)
    };
    if let Err(error) = removed {
        warn!(dir = %dir.display(), %error, "couldn't remove a failed export");
    }
}

/// Removes everything in `dir`, and not `dir`.
fn empty_dir(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// `limit_path` keeps every file's whole path within Windows' limit.
fn write_export(graph: &Graph, dir: &Path, limit_path: bool) -> Result<usize> {
    // The manifest goes first, so that a crash never leaves a directory with
    // things in it and no marker: a caller that replaces earlier exports
    // (`serve --export`) would take it for somebody else's and refuse it.
    fs::create_dir_all(dir)?;
    fs::write(dir.join(MANIFEST), MANIFEST_BODY)?;
    fs::create_dir_all(dir.join("entities"))?;
    fs::create_dir_all(dir.join("journals"))?;
    let settings = graph.settings();
    if !settings.is_empty() {
        fs::write(dir.join(SETTINGS), settings.to_toml())?;
    }

    let index = Index::build(graph)?;
    let mut used = HashSet::new();
    let mut written = 0;
    let stem_units = if limit_path {
        windows_stem_budget(dir)
    } else {
        usize::MAX
    };
    // Entities with one name are numbered in the order they are met, so that
    // order must not depend on where they sit among the roots, which moves,
    // or the files of one export swap contents in the next. A block's ID is
    // the same on every device and never changes. Within one device it is
    // creation order, so the oldest `Jane` is `Jane.md`.
    let mut roots = graph.roots();
    roots.sort_unstable();
    for entity in roots {
        if is_spent_duplicate(graph, &index, entity)? {
            continue;
        }
        let info = index.entity(entity).expect("every root is indexed");
        let (sub, stem) = match info.identity() {
            Some(Identity::Journal(date)) => ("journals", date.to_string()),
            _ => ("entities", file_stem_within(&info.name, stem_units)),
        };
        let path = unique_path(&dir.join(sub), &stem, &mut used);
        trace!(path = %path.display(), "exporting");
        fs::write(path, export_entity(graph, entity)?)?;
        written += 1;
    }
    debug!(entities = written, "exported");
    Ok(written)
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportedDir {
    /// The entities made, those the import made of its own accord included.
    pub entities: Vec<BlockId>,
    /// The symbolic links that weren't followed, whether or not there was
    /// anything to import at the other end.
    pub links: Vec<PathBuf>,
}

/// Imports every Markdown file under `dir` as an entity. Files in a
/// `journals` directory named for a date (`2026-10-25.md`, or Logseq's
/// `2026_10_25.md`) become journal pages. A `quiddity.toml` sets the graph's
/// settings; those it doesn't mention are left as they were.
///
/// In a Logseq graph (no `quiddity.json`), a page name with a `/` in it is a
/// namespace: `Places/Scotland` is a child of `Places`. Logseq writes the
/// slash as `___` in file names, so that is read back as `/` when the file has
/// no `title::`; it also percent-encodes the characters a file name can't hold
/// (`What%3F.md` is `What?`), which are decoded after that, so that an encoded
/// underscore stays one. Each namespaced page gets a `parent` property naming the page
/// above it, ancestors that have no page of their own are made, and `parent`
/// is defined, with `children` as its inverse, unless the graph has it already.
///
/// A Logseq graph also links to its journals by the date as Logseq writes it
/// (`[[10th November 2026]]`), which isn't the name a journal has here. So a
/// journal that is linked to that way gets the Logseq form as an `alias`, and
/// one that is linked to but has no file (Logseq makes a day's file only once
/// something is written on it) is made, so that the link has somewhere to go.
///
/// Symbolic links are not followed, and are in what it returns.
pub fn import_dir(graph: &Graph, dir: &Path) -> Result<ImportedDir> {
    import_dir_dated(graph, dir, &HashMap::new())
}

/// [`import_dir`], dating the pages in `times`, keyed by the file's path
/// relative to `dir`, as they say. A page with no entry is dated by the
/// clock, as it would be by [`import_dir`].
#[instrument(level = "debug", skip(graph, times), fields(dir = %dir.display()))]
pub fn import_dir_dated<S: std::hash::BuildHasher>(
    graph: &Graph,
    dir: &Path,
    times: &HashMap<PathBuf, PageTimes, S>,
) -> Result<ImportedDir> {
    // Name the directory: the error from reading it doesn't.
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a directory", dir.display()),
        )
        .into());
    }
    let mut found = Found::default();
    collect_markdown(dir, &mut found)?;
    let Found {
        markdown: mut files,
        mut links,
    } = found;
    // Read first, so that a mistake in it stops the import before anything
    // has been added.
    let settings = match read_unless_link(&dir.join(SETTINGS)) {
        Ok(text) => Some(Settings::from_toml(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    // A linked manifest is not one: its target shouldn't pick how pages are read.
    let logseq = !fs::symlink_metadata(dir.join(MANIFEST)).is_ok_and(|m| m.is_file());
    let indent = if logseq { Indent::Auto } else { Indent::Tabs };
    files.sort();
    links.sort();
    if files.is_empty() {
        warn!("no Markdown files to import");
    }
    // Every file is read before any is imported, since a journal needs to know
    // whether a page that comes after it links to it by date.
    let mut parsed = Vec::with_capacity(files.len());
    for path in files {
        let mut outline = parse_outline(&fs::read_to_string(&path)?, indent);
        if logseq {
            outline.properties = outline.properties.map(|p| crate::logseq::read_lists(&p));
        }
        parsed.push((path, outline));
    }
    let linked = if logseq {
        linked_days(parsed.iter().map(|(_, outline)| outline))
    } else {
        BTreeSet::new()
    };
    let mut ids = Vec::new();
    let mut ancestors = Vec::new();
    let mut journalled = HashSet::new();
    for (path, mut outline) in parsed {
        trace!(path = %path.display(), "importing");
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let in_journals = path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "journals");
        if in_journals && let Ok(date) = stem.replace('_', "-").parse::<Date>() {
            if !has_journal_line(&outline) {
                let date = date.to_string();
                let mut lines = vec![format_meta_line(crate::journal::KEY, Some(&date))];
                lines.extend(outline.properties.take());
                outline.properties = Some(lines.join("\n"));
            }
            // A journal is named for its day, in the form a journal has here,
            // whatever the file was called. An explicit title still wins.
            outline.title.get_or_insert_with(|| date.to_string());
            // A file with another title is an ordinary page, not the day's
            // journal, so it gets neither the day's alias nor its place.
            if outline
                .title
                .as_deref()
                // The index names an entity by its title's first line.
                .is_some_and(|t| crate::journal::is_named_for(t.lines().next().unwrap_or(""), date))
            {
                if linked.contains(&date) {
                    append_property(&mut outline, &alias_line(date));
                }
                journalled.insert(date);
            }
        } else if logseq {
            let name = (outline.title.clone())
                .unwrap_or_else(|| percent_decode(&stem.replace("___", "/")));
            if let Some(parent) = namespace_parent(&name) {
                add_parent(&mut outline, &parent);
                ancestors.push(parent);
            }
            outline.title = Some(name);
        }
        let at = path
            .strip_prefix(dir)
            .ok()
            .and_then(|p| times.get(p))
            .copied();
        ids.push(import_outline_at(graph, &outline, &stem, at)?);
    }
    for date in linked.iter().filter(|d| !journalled.contains(*d)) {
        let day = date.to_string();
        let outline = Outline {
            title: Some(day.clone()),
            properties: Some(format!(
                "{}\n{}",
                format_meta_line(crate::journal::KEY, Some(&day)),
                alias_line(*date)
            )),
            blocks: Vec::new(),
        };
        ids.push(import_outline(graph, &outline, &day)?);
    }
    if !ancestors.is_empty() {
        ids.extend(import_namespaces(graph, ancestors)?);
    }
    if let Some(settings) = settings {
        debug!("applying the settings");
        graph.apply_settings(&settings)?;
    }
    debug!(entities = ids.len(), links = links.len(), "imported");
    Ok(ImportedDir {
        entities: ids,
        links,
    })
}

/// `s` with each `%XX` read as the byte it stands for, as Logseq encodes the
/// characters of a page name that a file name can't have. Text that wouldn't
/// be UTF-8 once decoded isn't percent-encoding, so it is returned as it was,
/// whole: half a name decoded would be worse than none. The same goes for a
/// result that couldn't be a name (it has a control character, so `%0A` would
/// end the name's one line, or is blank). A name has no space around it, so
/// `a%20` is `a`. A `%` that isn't followed by two hex digits is just a `%`.
fn percent_decode(s: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    }
    // An iterator, not an index: a loop that steps by a counter can be sent
    // round for ever by a mutant, and the run counts that as a failure.
    let mut bytes = s.bytes();
    let mut out = Vec::with_capacity(s.len());
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut rest = bytes.clone();
            let pair = rest.next().zip(rest.next());
            if let Some((hi, lo)) = pair.and_then(|(hi, lo)| hex(hi).zip(hex(lo))) {
                out.push(hi * 16 + lo);
                bytes = rest;
                continue;
            }
        }
        out.push(b);
    }
    match String::from_utf8(out) {
        Ok(d) if !d.trim().is_empty() && !d.chars().any(char::is_control) => d.trim().to_owned(),
        _ => s.to_owned(),
    }
}

/// What [`decode_page_names`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DecodedNames {
    /// The entities renamed, as `(was, now)`; with `dry_run`, those that would be.
    pub renamed: Vec<(String, String)>,
    /// Entities left as they were because another entity has the decoded name,
    /// as `(name, the name it would have had)`.
    pub clashing: Vec<(String, String)>,
    /// The entities whose `parent` was added or changed, as `(name now, parent
    /// now)`.
    pub reparented: Vec<(String, String)>,
}

/// A one-off repair for a Logseq graph imported before the import decoded
/// percent-encoded file names: renames each entity whose name decodes to
/// something else (`What%3F` to `What?`), and sees that the namespaces that
/// follow from the new names are there.
///
/// The old name is not kept as an alias, so a `parent` that names it is
/// changed to the new one, whichever entity it is on. An entity whose name
/// gained a `/` (`Places%2FScotland`) and has no `parent` is given one, as the
/// import would have, and so is a parent the import wrote for the shorter name
/// (`parent:: [[Places]]` on `Places/A%2FB`, which is now under `Places/A`).
/// Ancestors with no page of their own are made, and `parent` is defined if the
/// graph doesn't. A `parent` that is anything else (a list, or a page that isn't
/// the one the import would have named) is left as it is.
///
/// Journals are left alone, since their names are their days. An entity whose
/// decoded name is another's is left as it is and reported, as is any two that
/// would decode to one name, since a rename must not make a duplicate. Nothing
/// is changed with `dry_run`.
pub fn decode_page_names(graph: &Graph, dry_run: bool) -> Result<DecodedNames> {
    let index = Index::build(graph)?;
    let mut taken = HashSet::new();
    let mut done = DecodedNames::default();
    // Every entity that isn't a journal, with the name it had and has.
    let mut entities = Vec::new();
    // By the old name, as names are matched.
    let mut renames = HashMap::new();
    let mut roots = graph.roots();
    roots.sort_unstable();
    for entity in roots {
        let info = index.entity(entity).expect("every root is indexed");
        // Only a journal has an identity to be a duplicate of, so this leaves
        // out the spent duplicates too.
        if matches!(info.identity(), Some(Identity::Journal(_))) {
            continue;
        }
        let mut now = info.name.clone();
        let decoded = percent_decode(&info.name);
        if decoded != info.name {
            let key = normalise_name(&decoded);
            if !index.named(&decoded).is_empty() || !taken.insert(key) {
                done.clashing.push((info.name.clone(), decoded));
            } else {
                renames.insert(normalise_name(&info.name), decoded.clone());
                done.renamed.push((info.name.clone(), decoded.clone()));
                now = decoded;
            }
        }
        entities.push((entity, info.name.clone(), now));
    }
    let mut ancestors = Vec::new();
    for (entity, was, now) in entities {
        let current = graph
            .entity_properties(entity)?
            .into_iter()
            .find(|p| normalise_name(&p.key) == "parent")
            .map(|p| p.value);
        let parent = repaired_parent(current.as_ref().map(Option::as_ref), &was, &now, &renames);
        if !dry_run {
            if now != was {
                graph.set_text(entity, &now)?;
            }
            if let Some(parent) = &parent {
                set_parent(graph, entity, parent)?;
                ancestors.push(parent.clone());
            }
        }
        if let Some(parent) = parent {
            done.reparented.push((now, parent));
        }
    }
    if !ancestors.is_empty() {
        import_namespaces(graph, ancestors)?;
    }
    graph.commit();
    Ok(done)
}

/// What an entity's `parent` should be named after its name went from `was` to
/// `now`, if that isn't what it says. `current` is its own `parent` property:
/// `None` if it has none, and `Some(None)` if it has one with no value.
fn repaired_parent(
    current: Option<Option<&Value>>,
    was: &str,
    now: &str,
    renames: &HashMap<String, String>,
) -> Option<String> {
    let new_parent = namespace_parent(now);
    match current {
        // The import made a parent for every namespace it saw, so a page
        // with a `/` and none has dropped it on purpose.
        None => namespace_parent(was).map_or(new_parent, |_| None),
        Some(Some(Value::Link(link))) => {
            let key = normalise_name(&link.name);
            if let Some(renamed) = renames.get(&key) {
                return Some(renamed.clone());
            }
            // The one the import wrote for the old name, which is no longer
            // the namespace.
            let wrote = namespace_parent(was).map(|p| normalise_name(&p));
            new_parent.filter(|p| wrote.as_ref() == Some(&key) && normalise_name(p) != key)
        }
        Some(_) => None,
    }
}

/// Makes the entity's own `parent` line say `parent`, in its properties block:
/// the line that is there, or a new one at the end.
fn set_parent(graph: &Graph, entity: BlockId, parent: &str) -> Result<()> {
    let line = format_property_line(
        "parent",
        Some(&Value::Link(Link {
            name: parent.to_owned(),
            qualifiers: vec![],
        })),
    );
    let Some(block) = graph.properties_block(entity)? else {
        graph.create_block(Some(entity), Some(0), &line)?;
        return Ok(());
    };
    let text = graph.text(block)?;
    let mut lines: Vec<&str> = text.split('\n').collect();
    let at = lines
        .iter()
        .position(|l| parse_property_line(l).is_some_and(|(k, _)| normalise_name(&k) == "parent"));
    match at {
        Some(at) => lines[at] = &line,
        None => lines.push(&line),
    }
    graph.set_text(block, &lines.join("\n"))?;
    Ok(())
}

/// Whether the outline's properties block says it is a day's journal.
fn has_journal_line(outline: &Outline) -> bool {
    outline.properties.as_deref().is_some_and(|p| {
        p.lines().any(|l| {
            parse_meta_line(l).is_some_and(|(k, _)| normalise_name(&k) == crate::journal::KEY)
        })
    })
}

/// Whether the outline's properties block has a line for `key`.
fn has_property(outline: &Outline, key: &str) -> bool {
    outline.properties.as_deref().is_some_and(|p| {
        p.lines()
            .any(|l| parse_property_line(l).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)))
    })
}

/// The namespace above a page name: `Places/Scotland` is under `Places`.
fn namespace_parent(name: &str) -> Option<String> {
    let (parent, child) = name.rsplit_once('/')?;
    let parent = parent.trim();
    (!parent.is_empty() && !child.trim().is_empty()).then(|| parent.to_owned())
}

/// Adds `parent:: [[parent]]` to the outline, unless it says its own.
fn add_parent(outline: &mut Outline, parent: &str) {
    if has_property(outline, "parent") {
        return;
    }
    let line = format_property_line(
        "parent",
        Some(&Value::Link(Link {
            name: parent.to_owned(),
            qualifiers: vec![],
        })),
    );
    append_property(outline, &line);
}

/// Adds a line to the end of the outline's properties block.
fn append_property(outline: &mut Outline, line: &str) {
    outline.properties = Some(match outline.properties.take() {
        Some(p) => format!("{p}\n{line}"),
        None => line.to_owned(),
    });
}

/// The months, as Logseq's `MMMM` writes them.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A day as Logseq writes it in a link by default (`do MMMM yyyy`):
/// `10th November 2026`.
fn logseq_day_name(date: Date) -> String {
    let day = date.day();
    let suffix = match (day % 10, day / 10) {
        (_, 1) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!(
        "{day}{suffix} {} {}",
        MONTHS[usize::from(date.month().unsigned_abs()) - 1],
        date.year()
    )
}

/// The day a link's name says, if it is written as [`logseq_day_name`] writes
/// it, whatever the case. The name is built again from the day it seems to
/// say and compared, so `1th January 2026` and `31st June 2026` aren't days.
fn logseq_day(name: &str) -> Option<Date> {
    let mut parts = name.split_whitespace();
    let (day, month, year) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let digits = day.len() - day.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(month))? + 1;
    let date = Date::new(
        year.parse().ok()?,
        i8::try_from(month).ok()?,
        day[..digits].parse().ok()?,
    )
    .ok()?;
    let canonical = logseq_day_name(date);
    canonical
        .eq_ignore_ascii_case(&format!("{day} {} {year}", MONTHS[month - 1]))
        .then_some(date)
}

/// The `alias` line that lets a link in Logseq's form find the day's journal.
fn alias_line(date: Date) -> String {
    format_property_line("alias", Some(&Value::Text(logseq_day_name(date))))
}

/// The days that the outlines link to by Logseq's name for them, in a link or
/// as a tag (`#[[10th November 2026]]`, which is a link too).
fn linked_days<'a>(outlines: impl Iterator<Item = &'a Outline>) -> BTreeSet<Date> {
    fn read(text: &str, days: &mut BTreeSet<Date>) {
        let block = parse_block(text);
        let tags = block
            .properties
            .iter()
            .filter(|p| p.style == PropertyStyle::Inline)
            .map(|p| &p.key);
        days.extend(
            block
                .links
                .iter()
                .map(|l| &l.name)
                .chain(tags)
                .filter_map(|name| logseq_day(name)),
        );
    }
    fn walk(blocks: &[OutlineBlock], days: &mut BTreeSet<Date>) {
        for block in blocks {
            read(&block.text, days);
            walk(&block.children, days);
        }
    }
    let mut days = BTreeSet::new();
    for outline in outlines {
        if let Some(properties) = &outline.properties {
            read(properties, &mut days);
        }
        walk(&outline.blocks, &mut days);
    }
    days
}

/// Makes the namespaces that were named as parents but have no page, and the
/// `parent` property if the graph doesn't define it.
fn import_namespaces(graph: &Graph, mut pending: Vec<String>) -> Result<Vec<BlockId>> {
    let index = Index::build(graph)?;
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(normalise_name(&name)) || !index.named(&name).is_empty() {
            continue;
        }
        let mut outline = Outline {
            title: Some(name.clone()),
            properties: None,
            blocks: Vec::new(),
        };
        if let Some(parent) = namespace_parent(&name) {
            add_parent(&mut outline, &parent);
            pending.push(parent);
        }
        ids.push(import_outline(graph, &outline, &name)?);
    }
    if index.property_entity("parent").is_none() {
        let outline = Outline {
            title: Some("parent".into()),
            properties: Some("##inverse(children)".into()),
            blocks: Vec::new(),
        };
        ids.push(import_outline(graph, &outline, "parent")?);
    }
    Ok(ids)
}

/// Reads a file, but a symbolic link is as good as missing: what it points at
/// may be outside the directory being imported, and a graph that came from
/// someone else mustn't be able to pull other files in.
fn read_unless_link(path: &Path) -> io::Result<String> {
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(io::ErrorKind::NotFound.into());
    }
    fs::read_to_string(path)
}

/// What is in a directory to import.
#[derive(Default)]
struct Found {
    markdown: Vec<PathBuf>,
    links: Vec<PathBuf>,
}

/// Collects the Markdown files under `dir`, and the symbolic links. Links, to
/// files or to directories, are not followed, so an import reads only what is
/// inside the directory it was given.
fn collect_markdown(dir: &Path, found: &mut Found) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Hidden directories, and Logseq's config and backups.
        if name.starts_with('.') || name == "logseq" {
            trace!(path = %path.display(), "skipping");
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            debug!(path = %path.display(), "skipping a symbolic link");
            found.links.push(path);
        } else if kind.is_dir() {
            collect_markdown(&path, found)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            found.markdown.push(path);
        }
    }
    Ok(())
}

/// The most characters of an entity's name that go in a file name.
const MAX_STEM_CHARS: usize = 120;
/// The most bytes. File systems limit a name's length in bytes (255 on Linux
/// and APFS), not characters, and CJK characters take three and emoji four.
/// What is left of 255 holds a number (`Jane 2`) and `.md`.
const MAX_STEM_BYTES: usize = 200;

/// Windows' limit on a whole path, in UTF-16 units, without the terminating
/// NUL. Without opting in to long paths, a longer one can't be written.
const WINDOWS_MAX_PATH: usize = 259;
/// The least a stem is cut to for the sake of a long path. A directory that
/// deep leaves nothing that fits, and a name this short is still a name.
const MIN_STEM_UNITS: usize = 16;

/// How many UTF-16 units of stem keep a file in `dir` within Windows' path
/// limit: what is left after the directory, `\entities\`, a number (` 999`)
/// and `.md`. The directory is made absolute first, since that is the path
/// Windows measures.
fn windows_stem_budget(dir: &Path) -> usize {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
    let dir_units = dir.to_string_lossy().encode_utf16().count();
    WINDOWS_MAX_PATH
        .saturating_sub(dir_units + r"\entities\".len() + " 999.md".len())
        .max(MIN_STEM_UNITS)
}

/// A file name for an entity, cut to at most `max_units` UTF-16 units. Names
/// needn't be unique or file-system safe; the real name is kept in the file's
/// `title::`.
fn file_stem_within(name: &str, max_units: usize) -> String {
    let mut bytes = 0;
    let mut units = 0;
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(MAX_STEM_CHARS)
        .take_while(|c| {
            bytes += c.len_utf8();
            units += c.len_utf16();
            bytes <= MAX_STEM_BYTES && units <= max_units
        })
        .collect();
    let safe = safe
        .trim()
        .trim_end_matches(['.', ' '])
        .trim_start_matches('.');
    // Windows reads `con.txt` as the device too, so it is the part before the
    // first dot that counts.
    let (base, rest) = safe.split_at(safe.find('.').unwrap_or(safe.len()));
    match safe {
        "" => "untitled".to_owned(),
        _ if is_device_name(base.trim_end()) => format!("{base}_{rest}"),
        s => s.to_owned(),
    }
}

/// Whether Windows treats `name` as a device, whatever follows a dot and
/// whatever the case. The superscript digits are devices too.
fn is_device_name(name: &str) -> bool {
    matches!(
        name.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "COM\u{b9}"
            | "COM\u{b2}"
            | "COM\u{b3}"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "LPT\u{b9}"
            | "LPT\u{b2}"
            | "LPT\u{b3}"
    )
}

/// `dir/stem.md`, or `dir/stem 2.md` and so on if taken. Compared as names
/// are everywhere (`fold`: Unicode form and case), so that two names a file
/// system may treat as one path, because it ignores case or normalises
/// `é` composed and decomposed (macOS does both), don't overwrite each other.
fn unique_path(dir: &Path, stem: &str, used: &mut HashSet<String>) -> PathBuf {
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            stem.to_owned()
        } else {
            format!("{stem} {n}")
        };
        let key = format!("{}/{}", dir.display(), fold(&candidate));
        if used.insert(key) {
            return dir.join(format!("{candidate}.md"));
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod logseq_days {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            /// Whatever day it is, Logseq's name for it reads back as that day, in
            /// any case.
            #[test]
            fn a_days_logseq_name_reads_back(days in -800_000i32..2_000_000) {
                let date = Date::new(1970, 1, 1).unwrap() + jiff::Span::new().days(days);
                let name = logseq_day_name(date);
                prop_assert_eq!(logseq_day(&name), Some(date));
                prop_assert_eq!(logseq_day(&name.to_uppercase()), Some(date));
            }
        }
    }

    mod percent {
        use super::*;
        use proptest::prelude::*;

        /// Every byte of `s` that isn't an ASCII letter or digit, as `%XX`, in
        /// either case of hex.
        fn encode(s: &str, upper: bool) -> String {
            s.bytes()
                .map(|b| match b {
                    b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
                    b if upper => format!("%{b:02X}"),
                    b => format!("%{b:02x}"),
                })
                .collect()
        }

        proptest! {
            /// What is encoded decodes to what it was, whatever the case of the
            /// hex, unless it couldn't be a name.
            #[test]
            fn decoding_undoes_encoding(s in "[a-z0-9 %?:#é日/_.\u{1f600}]{1,12}", upper: bool) {
                prop_assume!(!s.trim().is_empty() && s == s.trim());
                prop_assert_eq!(percent_decode(&encode(&s, upper)), s);
            }

            /// Text with no `%` in it has nothing to decode: it is only trimmed,
            /// unless it couldn't be a name, and then it is left as it was.
            #[test]
            fn text_without_a_percent_is_only_trimmed(s in "[^%]{0,12}") {
                let a_name = !s.trim().is_empty() && !s.chars().any(char::is_control);
                let expected = if a_name { s.trim().to_owned() } else { s.clone() };
                prop_assert_eq!(percent_decode(&s), expected);
            }
        }

        #[test]
        fn only_what_is_encoded_utf8_and_a_name_is_decoded() {
            for (name, expected) in [
                ("What%3F", "What?"),
                ("a%2fb", "a/b"),
                ("caf%C3%A9", "café"),
                // Not hex, or cut short: a `%` is itself.
                ("100%", "100%"),
                ("100%2", "100%2"),
                ("%zz", "%zz"),
                ("5%%41", "5%A"),
                // Not UTF-8 once decoded, and not a name: left whole.
                ("a%C3", "a%C3"),
                ("a%0Ab", "a%0Ab"),
                ("%20", "%20"),
                ("a%20", "a"),
                (" %41 ", "A"),
            ] {
                assert_eq!(percent_decode(name), expected, "{name}");
            }
        }
    }

    #[test]
    fn only_a_day_written_as_logseq_writes_it_is_one() {
        let day = |s| logseq_day(s).map(|d| d.to_string());
        assert_eq!(day("10th November 2026").as_deref(), Some("2026-11-10"));
        for (name, expected) in [
            ("1st January 2026", "2026-01-01"),
            ("2nd february 2026", "2026-02-02"),
            ("3rd March 2026", "2026-03-03"),
            ("11th April 2026", "2026-04-11"),
            ("12th May 2026", "2026-05-12"),
            ("13th June 2026", "2026-06-13"),
            ("21st July 2026", "2026-07-21"),
            ("22nd August 2026", "2026-08-22"),
            ("23rd September 2026", "2026-09-23"),
            ("30th October 2026", "2026-10-30"),
            (" 29th  February   2028 ", "2028-02-29"),
        ] {
            assert_eq!(day(name).as_deref(), Some(expected), "{name}");
        }
        for not in [
            "",
            "November 2026",
            "10 November 2026",
            "10th Nov 2026",
            "11st November 2026",
            "1th November 2026",
            "010th November 2026",
            "31st June 2026",
            "29th February 2026",
            "10th November 02026",
            "10th November 2026 extra",
            "2026-11-10",
            "Places/10th November 2026",
        ] {
            assert_eq!(day(not), None, "{not}");
        }
    }

    /// A stem with no path-length limit, which is every other platform's.
    fn file_stem(name: &str) -> String {
        file_stem_within(name, usize::MAX)
    }

    /// Importing from somewhere that isn't there says where.
    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_imported() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let (dir, outside) = (tmp.path().join("in"), tmp.path().join("out"));
        fs::create_dir_all(dir.join("entities")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.md"), "- secret\n").unwrap();
        fs::write(outside.join("quiddity.toml"), "not [valid toml").unwrap();
        fs::write(dir.join("entities/real.md"), "- real\n").unwrap();
        // Read as a Logseq name only if the linked manifest is ignored.
        fs::write(dir.join("entities/What%3F.md"), "- name\n").unwrap();
        symlink(outside.join("secret.md"), dir.join("entities/leak.md")).unwrap();
        symlink(&outside, dir.join("linked")).unwrap();
        symlink(outside.join("missing.md"), dir.join("entities/dangling.md")).unwrap();
        symlink(outside.join("quiddity.toml"), dir.join("quiddity.toml")).unwrap();
        fs::write(outside.join("quiddity.json"), "{}").unwrap();
        symlink(outside.join("quiddity.json"), dir.join("quiddity.json")).unwrap();
        let graph = Graph::new();
        let ImportedDir {
            entities: ids,
            links,
        } = import_dir(&graph, &dir).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(
            links,
            [
                "entities/dangling.md",
                "entities/leak.md",
                "linked",
                "quiddity.json",
                "quiddity.toml"
            ]
            .map(|link| dir.join(link))
        );
        let names: Vec<_> = ids
            .iter()
            .map(|id| graph.entity_name(*id).unwrap())
            .collect();
        assert!(names.contains(&"What?".to_owned()), "{names:?}");
    }

    #[test]
    fn importing_a_missing_directory_names_it() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nothing");
        let err = import_dir(&Graph::new(), &missing).unwrap_err();
        assert!(err.to_string().contains(&missing.display().to_string()));
    }

    #[test]
    fn file_stems() {
        assert_eq!(file_stem("Jane"), "Jane");
        assert_eq!(file_stem("a/b: c?"), "a_b_ c_");
        assert_eq!(file_stem("..."), "untitled");
        assert_eq!(file_stem(".hidden"), "hidden");
        assert_eq!(file_stem("con"), "con_");
    }

    /// Windows reads the part before the first dot as the device, so `con.txt`
    /// (which becomes `con.txt.md`) is as bad as `con`.
    #[test]
    fn device_names_are_found_before_the_first_dot() {
        assert_eq!(file_stem("con.txt"), "con_.txt");
        assert_eq!(file_stem("CON.tar.gz"), "CON_.tar.gz");
        assert_eq!(file_stem("Nul.x"), "Nul_.x");
        assert_eq!(file_stem("COM1"), "COM1_");
        assert_eq!(file_stem("lpt\u{b2}.log"), "lpt\u{b2}_.log");
        assert_eq!(file_stem("conin$"), "conin$_");
        // Not devices: only the whole part before the dot counts.
        assert_eq!(file_stem("Conan.txt"), "Conan.txt");
        assert_eq!(file_stem("a.con"), "a.con");
        assert_eq!(file_stem("com10"), "com10");
        assert_eq!(file_stem("con-x.txt"), "con-x.txt");
    }

    /// The names the file system sees are what is limited, so count bytes:
    /// 130 CJK characters are 390.
    #[test]
    fn long_stems_are_cut_by_bytes_on_a_character() {
        let cjk = file_stem(&"日".repeat(130));
        assert_eq!(cjk, "日".repeat(MAX_STEM_BYTES / 3));
        assert_eq!(file_stem(&"a".repeat(300)), "a".repeat(MAX_STEM_CHARS));
        // Four-byte characters, where the byte limit falls between two.
        assert_eq!(
            file_stem(&"🦀".repeat(100)),
            "🦀".repeat(MAX_STEM_BYTES / 4)
        );
        // The cut doesn't leave a trailing space or dot to be trimmed away
        // into a different name.
        assert_eq!(
            file_stem(&format!("{} x", "a".repeat(MAX_STEM_CHARS - 1))),
            "a".repeat(MAX_STEM_CHARS - 1)
        );
    }

    #[test]
    fn stems_are_cut_to_the_units_they_are_given() {
        assert_eq!(file_stem_within("abcdef", 4), "abcd");
        // A crab is two UTF-16 units, so two fit in five and not three.
        assert_eq!(
            file_stem_within(&"\u{1f980}".repeat(10), 5),
            "\u{1f980}".repeat(2)
        );
        assert_eq!(file_stem_within("ab ", 3), "ab");
        assert_eq!(file_stem_within("abc", usize::MAX), "abc");
    }

    /// The budget is what Windows' path limit leaves of `dir\entities\`, a
    /// number and `.md`, and never so little that nothing is left.
    #[test]
    fn the_windows_budget_is_what_the_path_limit_leaves() {
        let overhead = r"\entities\".len() + " 999.md".len();
        let dir = |n: usize| PathBuf::from(format!("/{}", "d".repeat(n - 1)));
        assert_eq!(
            windows_stem_budget(&dir(40)),
            WINDOWS_MAX_PATH - 40 - overhead
        );
        assert_eq!(
            windows_stem_budget(&dir(200)),
            WINDOWS_MAX_PATH - 200 - overhead
        );
        assert_eq!(windows_stem_budget(&dir(240)), MIN_STEM_UNITS);
        assert_eq!(windows_stem_budget(&dir(900)), MIN_STEM_UNITS);
        // A relative directory is measured where it will be.
        let here = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .encode_utf16()
            .count();
        assert_eq!(
            windows_stem_budget(Path::new("x")),
            WINDOWS_MAX_PATH - (here + 1 + 1) - overhead
        );
    }

    /// With the limit on, a deep directory leaves little room for a name, and
    /// the whole path of every file is within what Windows allows. Without it,
    /// the same names are written whole.
    #[test]
    fn a_limited_export_keeps_whole_paths_short() {
        let tmp = tempfile::tempdir().unwrap();
        let graph = Graph::new();
        graph.create_entity(&"a".repeat(100), &[]).unwrap();
        graph.create_entity(&"\u{1f980}".repeat(40), &[]).unwrap();
        graph.commit();

        let deep = tmp.path().join("d".repeat(200));
        let out = deep.join("out");
        write_export(&graph, &out, true).unwrap();
        let mut longest = 0;
        for entry in fs::read_dir(out.join("entities")).unwrap() {
            let path = entry.unwrap().path();
            longest = longest.max(path.to_string_lossy().encode_utf16().count());
        }
        assert!(longest <= WINDOWS_MAX_PATH, "{longest}");
        assert!(
            longest > WINDOWS_MAX_PATH - 8,
            "cut no more than it had to: {longest}"
        );

        let free = tmp.path().join("free");
        write_export(&graph, &free, false).unwrap();
        let names: Vec<_> = fs::read_dir(free.join("entities"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.contains(&format!("{}.md", "a".repeat(100))),
            "{names:?}"
        );
    }

    mod stems {
        use proptest::prelude::*;

        use super::*;

        proptest! {
            /// However dots, spaces and device names are mixed, the part of
            /// the stem before its first dot is never a device.
            #[test]
            fn stems_are_never_devices(
                name in "(con|PRN|aux|NUL|com1|LPT9|x|\\.|\\.|a|[ ]){1,6}",
            ) {
                let stem = file_stem(&name);
                let base = stem.split('.').next().unwrap();
                prop_assert!(!is_device_name(base.trim_end()), "{stem:?}");
            }

            /// Whatever the name, the stem fits with room for a number and
            /// the extension, and is never empty.
            #[test]
            fn stems_fit_in_a_file_name(name in "(.|日|🦀|é|/| |\\.){0,300}") {
                let stem = file_stem(&name);
                prop_assert!(!stem.is_empty());
                prop_assert!(stem.chars().count() <= MAX_STEM_CHARS);
                prop_assert!(format!("{stem} 99999.md").len() <= 255, "{stem:?}");
            }
        }
    }

    /// What a failed write leaves behind: a file and a nested directory.
    fn half_write(dir: &Path) -> Result<()> {
        fs::create_dir_all(dir.join("entities"))?;
        fs::write(dir.join("entities/Jane.md"), "x")?;
        fs::write(dir.join("quiddity.json"), "{}")?;
        Err(io::Error::other("disk full").into())
    }

    #[test]
    fn a_failed_export_takes_out_the_directory_it_made() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        let err = removing_on_failure(&dir, false, || half_write(&dir)).unwrap_err();
        assert!(err.to_string().contains("disk full"), "{err}");
        assert!(!dir.exists());
    }

    #[test]
    fn a_failed_export_empties_a_directory_that_was_there() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        fs::create_dir(&dir).unwrap();
        assert!(removing_on_failure(&dir, true, || half_write(&dir)).is_err());
        assert!(dir.is_dir());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_successful_export_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        for existed in [false, true] {
            drop(fs::remove_dir_all(&dir));
            if existed {
                fs::create_dir(&dir).unwrap();
            }
            let n = removing_on_failure(&dir, existed, || {
                drop(half_write(&dir));
                Ok(7)
            })
            .unwrap();
            assert_eq!(n, 7);
            assert!(dir.join("entities/Jane.md").is_file());
        }
    }

    #[test]
    fn namespace_parents() {
        assert_eq!(namespace_parent("a/b/c").as_deref(), Some("a/b"));
        assert_eq!(namespace_parent("a / b").as_deref(), Some("a"));
        assert_eq!(namespace_parent("a"), None);
        assert_eq!(namespace_parent("/a"), None);
        assert_eq!(namespace_parent("a/"), None);
    }

    #[test]
    fn unique_paths() {
        let mut used = HashSet::new();
        let dir = Path::new("x");
        assert_eq!(unique_path(dir, "Jane", &mut used), dir.join("Jane.md"));
        assert_eq!(unique_path(dir, "jane", &mut used), dir.join("jane 2.md"));
        assert_eq!(unique_path(dir, "Jane", &mut used), dir.join("Jane 3.md"));
    }

    /// `Café` composed and decomposed are one path on macOS, so the second
    /// must not take the first's name.
    #[test]
    fn unique_paths_ignore_unicode_form() {
        let mut used = HashSet::new();
        let dir = Path::new("x");
        assert_eq!(
            unique_path(dir, "Caf\u{e9}", &mut used),
            dir.join("Caf\u{e9}.md")
        );
        assert_eq!(
            unique_path(dir, "Cafe\u{301}", &mut used),
            dir.join("Cafe\u{301} 2.md")
        );
        assert_eq!(
            unique_path(dir, "CAF\u{c9}", &mut used),
            dir.join("CAF\u{c9} 3.md")
        );
    }

    /// Different directories don't compete for names.
    #[test]
    fn unique_paths_are_per_directory() {
        let mut used = HashSet::new();
        let (a, b) = (Path::new("a"), Path::new("b"));
        assert_eq!(unique_path(a, "Jane", &mut used), a.join("Jane.md"));
        assert_eq!(unique_path(b, "Jane", &mut used), b.join("Jane.md"));
    }

    mod props {
        use proptest::prelude::*;

        use super::*;

        /// Stems weighted towards what differs only in form or case.
        fn stem() -> impl Strategy<Value = String> {
            prop::collection::vec(
                prop::sample::select(vec![
                    "a", "A", "b", "e", "E", "\u{e9}", "\u{c9}", "\u{301}", "\u{df}", "ss", " ",
                    "2",
                ]),
                1..5,
            )
            .prop_map(|parts| parts.concat())
        }

        proptest! {
            /// However the stems are spelt, no two get the same path once
            /// case and Unicode form are ignored, and a stem nobody has taken
            /// keeps its name.
            #[test]
            fn paths_never_collide_by_form_or_case(stems in prop::collection::vec(stem(), 1..8)) {
                let mut used = HashSet::new();
                let dir = Path::new("x");
                let mut seen = HashSet::new();
                for stem in &stems {
                    let free = !seen.contains(&fold(stem));
                    let path = unique_path(dir, stem, &mut used);
                    let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
                    prop_assert!(seen.insert(fold(&name)), "{name:?} was already taken");
                    if free {
                        prop_assert_eq!(path, dir.join(format!("{stem}.md")));
                    }
                }
            }
        }
    }
}

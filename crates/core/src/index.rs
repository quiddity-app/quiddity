use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jiff::civil::Date;
use quiddity_syntax::{
    Block, Link, MetaProperty, Property, PropertyStyle, Qualifier, Value, is_broken_list,
    normalise_name, parse_block, parse_properties_block,
};
use rayon::prelude::*;

use crate::contact::ContactMapping;
use crate::effective::Effective;
use crate::schema::{PropertySchema, ValueType};
use crate::tags;
use crate::{BlockId, Day, Flag, Graph, PropertyAt, Result, Scanned};

/// What the index reads from one block's text.
#[derive(Debug)]
struct Read {
    /// Its properties and `##` lines, links and block references, with tags of
    /// either form among the properties.
    block: Block,
    /// Everything it links to: its links, and its tags, which are links.
    links: Vec<Link>,
    /// The lines of a properties block that it doesn't read.
    stray: Vec<String>,
    /// Which properties of a properties block have a value that was meant as a
    /// list and is read as text.
    broken_lists: Vec<usize>,
    /// Whether it was read as an entity's properties block.
    properties_block: bool,
}

/// Reads a block's text, as a properties block if it is an entity's first
/// child and starts like one.
fn read_block(text: &str, first_child: bool) -> Read {
    let found = first_child.then(|| parse_properties_block(text)).flatten();
    let properties_block = found.is_some();
    let (mut block, stray) = match found {
        Some(found) => {
            let stray = found
                .stray
                .iter()
                .map(|r| text[r.clone()].trim().to_owned())
                .collect();
            (found.block, stray)
        }
        None => (parse_block(text), Vec::new()),
    };
    let broken_lists = block
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| properties_block && is_broken_list(&text[p.span.clone()]))
        .map(|(i, _)| i)
        .collect();
    let mut links = block.links.clone();
    links.extend(
        block
            .properties
            .iter()
            .filter(|p| p.style == PropertyStyle::Inline)
            .map(|p| tags::link(&p.key)),
    );
    links.extend(tags::expand(&mut block));
    Read {
        block,
        links,
        stray,
        broken_lists,
        properties_block,
    }
}

/// What [`Index::from_scan_cached`] has read from each block's text, kept so
/// that building the index again parses only the text that has changed since.
/// Parsing every block is most of what a build costs, and an edit changes the
/// text of one.
#[derive(Debug, Default)]
pub struct ReadCache {
    reads: HashMap<BlockId, Cached>,
    /// Which build last used each entry, so that a block that has gone is
    /// forgotten at the end of the next.
    build: u64,
}

#[derive(Debug)]
struct Cached {
    text: String,
    first_child: bool,
    build: u64,
    read: Read,
}

impl Cached {
    fn new(text: &str, first_child: bool, build: u64) -> Self {
        Self {
            text: text.to_owned(),
            first_child,
            build,
            read: read_block(text, first_child),
        }
    }
}

impl ReadCache {
    /// `read_block` for `text`, from an earlier build if it was read from the
    /// same text in the same place.
    fn read(&mut self, block: BlockId, text: &str, first_child: bool) -> &Read {
        let build = self.build;
        match self.reads.entry(block) {
            Entry::Occupied(entry) => {
                let cached = entry.into_mut();
                if cached.first_child != first_child || cached.text != text {
                    *cached = Cached::new(text, first_child, build);
                }
                cached.build = build;
                &cached.read
            }
            Entry::Vacant(entry) => &entry.insert(Cached::new(text, first_child, build)).read,
        }
    }

    fn start(&mut self) {
        self.build += 1;
    }

    /// Parses, in parallel, whatever of `blocks` a build will ask for and
    /// hasn't been parsed already, so that it then finds everything here.
    /// Returns how many it parsed.
    fn fill(&mut self, blocks: &[Scanned]) -> usize {
        let build = self.build;
        let reads = &self.reads;
        let parsed: Vec<_> = blocks
            .par_iter()
            .enumerate()
            .with_min_len(crate::SPLIT)
            .filter_map(|(at, block)| {
                // An entity itself is never parsed: only its first line is
                // read, as its name.
                block.parent?;
                // An entity's first child comes straight after it.
                let before = at.checked_sub(1).and_then(|before| blocks.get(before));
                let first_child = before.is_some_and(|before| before.parent.is_none());
                let held = reads.get(&block.id).is_some_and(|cached| {
                    cached.first_child == first_child && cached.text == block.text
                });
                (!held).then(|| (block.id, Cached::new(&block.text, first_child, build)))
            })
            .collect();
        let count = parsed.len();
        self.reads.extend(parsed);
        count
    }

    /// Forgets the blocks the build that has just finished didn't read.
    fn finish(&mut self) {
        let build = self.build;
        self.reads.retain(|_, cached| cached.build == build);
    }
}

/// A block that links to a name no entity has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub source: BlockId,
    /// The name as that block wrote it, trimmed. The first in document order
    /// is the one an entity made for the name would take.
    pub name: String,
}

impl Mention {
    fn of(source: BlockId, link: &Link) -> Self {
        Self {
            source,
            name: link.name.trim().to_owned(),
        }
    }
}

/// An entity with a property whose key no entity has as a name: the property
/// has no entity to define it, and so a virtual one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyUse {
    pub entity: BlockId,
    /// The key as that entity wrote it.
    pub key: String,
}

/// What the index knows about one entity.
#[derive(Debug, Clone)]
pub struct EntityInfo {
    pub id: BlockId,
    pub name: String,
    pub properties: Vec<Property>,
    /// Meta-property lines in its properties block. They mean something
    /// only on a property entity.
    pub meta: Vec<MetaProperty>,
    /// Lines of its properties block that are no property, tag or `##` line,
    /// as written. They are read as nothing, and flagged.
    pub stray: Vec<String>,
    /// Which of its properties have a value that was meant as a list and is
    /// read as text, since something in it isn't closed.
    pub broken_lists: Vec<usize>,
}

impl EntityInfo {
    /// The property at `i` in `properties`, as a flag names it.
    pub(crate) fn written(&self, i: usize) -> PropertyAt {
        let key = self.properties[i].key.clone();
        let same = normalise_name(&key);
        let before = self.properties[..i].iter();
        let nth = before.filter(|p| normalise_name(&p.key) == same).count();
        PropertyAt { key, nth }
    }

    /// The other names it answers to: the items of every `alias` property,
    /// which may each be a single name or a list of them.
    #[must_use]
    pub fn aliases(&self) -> Vec<&Value> {
        self.values("alias")
            .flat_map(|v| match v {
                Value::List(items) => items.iter().collect(),
                v => vec![v],
            })
            .collect()
    }

    /// Values of every instance of the property `key`.
    pub fn values<'a>(&'a self, key: &str) -> impl Iterator<Item = &'a Value> + 'a {
        let key = normalise_name(key);
        self.properties
            .iter()
            .filter(move |p| normalise_name(&p.key) == key)
            .filter_map(|p| p.value.as_ref())
    }

    /// For entities fully identified by their properties, that identity.
    ///
    /// A journal is identified by its day only if it is also named for it.
    /// Any other page with a `##journal` line (a diary, say) keeps its own
    /// name, rather than being folded into the day's journal and losing it.
    /// The index's flags say so.
    pub fn identity(&self) -> Option<Identity> {
        crate::journal::date(&self.meta)
            .filter(|day| crate::journal::is_named_for(&self.name, *day))
            .map(Identity::Journal)
    }

    /// Whether one of the entity's properties satisfies the qualifier.
    #[must_use]
    pub fn matches(&self, q: &Qualifier) -> bool {
        let key = normalise_name(&q.key);
        self.properties
            .iter()
            .filter(|p| normalise_name(&p.key) == key)
            .any(|p| match (&q.value, &p.value) {
                (None, _) => true,
                (Some(want), Some(have)) => value_matches(have, want),
                (Some(_), None) => false,
            })
    }
}

/// Whether a link's qualifiers are being counted or uncounted.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Count {
    Add,
    Remove,
}

/// Moves a count by one, dropping it from the map at zero.
fn bump<K: std::hash::Hash + Eq>(entry: Entry<'_, K, usize>, how: Count) {
    match (entry, how) {
        (entry, Count::Add) => *entry.or_insert(0) += 1,
        (Entry::Occupied(mut e), Count::Remove) => {
            if *e.get() <= 1 {
                e.remove();
            } else {
                *e.get_mut() -= 1;
            }
        }
        (Entry::Vacant(_), Count::Remove) => {}
    }
}

/// An identity that at most one entity should have. Entities that share one
/// are duplicates, typically created concurrently on different devices.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Identity {
    /// A journal page, identified by its date.
    Journal(Date),
}

/// The longest alias format, in bytes, that is used. A day is written in a
/// handful of characters, and formatting repeats for every journal on every
/// build of the index, so a longer one is a mistake that mustn't slow it.
const MAX_ALIAS_FORMAT: usize = 64;

/// The outcome of following a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Unique(BlockId),
    /// Several entities match; the UI shows a disambiguation page.
    Ambiguous(Vec<BlockId>),
    Missing,
}

/// A block that links to an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backlink {
    pub source: BlockId,
    /// The link matches other entities too.
    pub ambiguous: bool,
}

/// Everything derived from a graph's text: names, properties, links and
/// backlinks. Rebuilt from the graph, never synced.
#[derive(Debug, Default)]
pub struct Index {
    entities: BTreeMap<BlockId, EntityInfo>,
    by_name: HashMap<String, BTreeSet<BlockId>>,
    /// The journal each name made from a day in the graph's alias formats
    /// leads to. Apart from `by_name` because they are for following links
    /// and nothing else: not what a property key is, nor what makes a name
    /// taken.
    journal_names: HashMap<String, BlockId>,
    by_identity: BTreeMap<Identity, Vec<BlockId>>,
    /// Duplicates, mapped to the entity they are merged into.
    canonical: HashMap<BlockId, BlockId>,
    /// The blocks with each `##id`, in document order. There should be one.
    by_ref_id: HashMap<String, Vec<BlockId>>,
    /// The blocks that are blobs, in document order.
    blobs: Vec<(BlockId, crate::Asset)>,
    /// Names that are linked to and that no entity has, by normalised name.
    mentions: BTreeMap<String, Vec<Mention>>,
    /// Property keys that no entity has as a name, by normalised key, with the
    /// entities that use each in document order. Read from properties blocks,
    /// which `update_text` leaves to a rebuild, so it never has to maintain it.
    undefined_keys: BTreeMap<String, Vec<KeyUse>>,
    /// The `##blob` line of every block that starts with one, as written,
    /// whether or not it can be read.
    blob_lines: Vec<String>,
    backlinks: HashMap<BlockId, Vec<Backlink>>,
    /// How many links that reach an entity are qualified by a key, by the
    /// entity and the normalised key. It is what shows which properties
    /// people use to tell that entity from others of its name.
    qualifier_uses: HashMap<(BlockId, String), usize>,
    /// How many links, to anything, are qualified by each normalised key.
    key_qualifier_uses: HashMap<String, usize>,
    /// The blocks that are an entity's properties block. `update_text` declines
    /// them either side of an edit, so this never needs maintaining.
    properties_blocks: HashSet<BlockId>,
    /// The entity (root block) each block is in, itself for a root.
    root_of: HashMap<BlockId, BlockId>,
    /// Where each block is in document order, which is the order of every
    /// list of backlinks.
    position: HashMap<BlockId, usize>,
    /// Schemas of built-in properties and of those with a property entity,
    /// by normalised key.
    pub(crate) schemas: HashMap<String, PropertySchema>,
    /// What couldn't be read of each property entity's meta-properties.
    pub(crate) meta_flags: HashMap<BlockId, Vec<Flag>>,
    /// The properties that fill a contact's fields, by key as the property
    /// entity is named, in key order.
    contact_keys: Vec<(String, ContactMapping)>,
    pub(crate) effective: HashMap<BlockId, Effective>,
    /// For each inverse label and entity, the entities whose property
    /// refers to it, and whether directly (as written).
    pub(crate) inverse: HashMap<(String, BlockId), Vec<(BlockId, bool)>>,
    /// For each property with `##through` and entity, the entities that
    /// have it as a value of the property it goes through, as written: the
    /// subclasses of a class, say. See [`Index::through_children`].
    pub(crate) through: HashMap<(String, BlockId), Vec<BlockId>>,
}

/// How a graph's blocks are to be read, where there is a choice: what an
/// index is built with besides the text. Building one looks up none of it, so
/// what is chosen is settled in one place ([`Reading::of`]).
///
/// The default is to read what is written and nothing more.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// The formats a journal's day may be written in, besides its name, to
    /// find it: as [`crate::journal::format_day`] reads them. Those names only
    /// find the journal: they are not aliases it has and are not part of its
    /// identity.
    pub journal_aliases: Vec<String>,
}

impl Reading {
    /// How `graph` asks to be read, by its settings.
    #[must_use]
    pub fn of(graph: &Graph) -> Self {
        Self {
            journal_aliases: graph.settings().journal_aliases.unwrap_or_default(),
        }
    }
}

impl Index {
    /// An index of `graph` as it is now, read as it asks to be.
    pub fn build(graph: &Graph) -> Result<Self> {
        Ok(Self::from_scan_with(
            &graph.scan()?,
            &mut ReadCache::default(),
            &Reading::of(graph),
        ))
    }

    /// Builds the index from blocks read by [`Graph::scan`], or kept from an
    /// earlier one, so that a caller that already holds the text doesn't ask
    /// Loro for it again.
    #[must_use]
    pub fn from_scan(blocks: &[Scanned]) -> Self {
        Self::from_scan_cached(blocks, &mut ReadCache::default())
    }

    /// [`Index::from_scan`], parsing only the text that `cache` has not
    /// already parsed, and leaving it holding what this build read.
    #[must_use]
    pub fn from_scan_cached(blocks: &[Scanned], cache: &mut ReadCache) -> Self {
        Self::from_scan_with(blocks, cache, &Reading::default())
    }

    /// [`Index::from_scan_cached`], read as `reading` says.
    #[must_use]
    pub fn from_scan_with(blocks: &[Scanned], cache: &mut ReadCache, reading: &Reading) -> Self {
        cache.start();
        cache.fill(blocks);
        let mut index = Self::default();
        index.read_entities(blocks, cache);
        index.merge_duplicates();
        index.index_names();

        index.read_undefined_keys(blocks);
        // Before the links are read: which bare text is a link depends on
        // each property's type.
        index.read_schemas();
        index.add_journal_aliases(&reading.journal_aliases);

        let mut references = Vec::new();
        // Properties blocks and their entities, for the days that recur.
        let mut owners = Vec::new();
        for (at, scanned) in blocks.iter().enumerate() {
            if scanned.parent.is_none() {
                continue;
            }
            let block = scanned.id;
            // An entity's first child comes straight after it, and if it is a
            // properties block only its own lines are read.
            let owner = at
                .checked_sub(1)
                .and_then(|before| blocks.get(before))
                .filter(|before| before.parent.is_none())
                .map(|before| before.id);
            let first_child = owner.is_some();
            let read = cache.read(block, &scanned.text, first_child);
            if read.properties_block {
                index.properties_blocks.insert(block);
            }
            if let Some(line) = crate::Asset::line_of(&scanned.text) {
                index.blob_lines.push(line.unwrap_or_default());
                if let Some(Ok(asset)) = crate::Asset::in_block(&scanned.text) {
                    index.blobs.push((block, asset));
                }
            }
            if let Some(id) = crate::ref_id::of(&read.block.meta) {
                index
                    .by_ref_id
                    .entry(id.to_owned())
                    .or_default()
                    .push(block);
            }
            references.extend(read.links.iter().cloned().map(|link| (block, link)));
            // Only a properties block's lines are the entity's properties, so
            // for any other first child this finds nothing.
            if let Some(entity) = owner {
                references.extend(
                    index
                        .bare_references(entity)
                        .into_iter()
                        .map(|link| (block, link)),
                );
                owners.push((block, entity));
            }
        }
        // Before the backlinks, which resolve links by what entities inherit.
        index.compute_effective();
        // After the effective properties, which a link's qualifiers may use.
        let annual: Vec<_> = owners
            .par_iter()
            .with_min_len(crate::SPLIT)
            .flat_map_iter(|&(block, entity)| {
                index
                    .dated_journals(entity)
                    .into_iter()
                    .map(move |journal| (block, journal))
            })
            .collect();
        index.add_backlinks(references, annual);
        cache.finish();
        index
    }

    /// Reads each root block as an entity, and notes which entity every
    /// block belongs to.
    fn read_entities(&mut self, blocks: &[Scanned], cache: &mut ReadCache) {
        let mut root = None;
        for (at, block) in blocks.iter().enumerate() {
            let entity = *root.get_or_insert(block.id);
            self.position.insert(block.id, at);
            if block.parent.is_none() {
                root = Some(block.id);
                let entity = block.id;
                // The properties block is the first child, if it is one.
                let found = blocks
                    .get(at + 1)
                    .filter(|next| next.parent == Some(entity))
                    .map(|next| cache.read(next.id, &next.text, true))
                    .filter(|read| read.properties_block);
                let info = EntityInfo {
                    id: entity,
                    name: block.text.lines().next().unwrap_or("").trim().to_owned(),
                    properties: found.map_or_else(Vec::new, |r| r.block.properties.clone()),
                    meta: found.map_or_else(Vec::new, |r| r.block.meta.clone()),
                    stray: found.map_or_else(Vec::new, |r| r.stray.clone()),
                    broken_lists: found.map_or_else(Vec::new, |r| r.broken_lists.clone()),
                };
                if let Some(identity) = info.identity() {
                    self.by_identity.entry(identity).or_default().push(entity);
                }
                self.entities.insert(entity, info);
                self.root_of.insert(entity, entity);
            } else {
                self.root_of.insert(block.id, entity);
            }
        }
    }

    /// Points each duplicate of an identity at the lowest block id with it.
    fn merge_duplicates(&mut self) {
        for group in self.by_identity.values_mut() {
            group.sort();
            for &dup in &group[1..] {
                self.canonical.insert(dup, group[0]);
            }
        }
    }

    /// Looks each canonical entity up by its name and its aliases.
    fn index_names(&mut self) {
        for info in self.entities.values() {
            if self.canonical.contains_key(&info.id) {
                continue;
            }
            let names = std::iter::once(normalise_name(&info.name))
                .chain(info.aliases().into_iter().map(canonical_value));
            for name in names.filter(|n| !n.is_empty()) {
                self.by_name.entry(name).or_default().insert(info.id);
            }
        }
    }

    /// Lets each journal be found by its day written in each of `formats` (see
    /// [`crate::journal::format_day`]), as if they were its aliases: links
    /// from software that wrote days another way then still arrive.
    ///
    /// These names are only for finding a journal. They aren't aliases the
    /// entity has, so they are never written, never part of its
    /// [`crate::Identity`] (which is what makes duplicates, so they can't
    /// merge anything) and never seen by anything but a link. A name yields
    /// to anything that has it already, and is given up if two days write
    /// it, so a format that leaves out the year doesn't make every link
    /// ambiguous. A name that reads as a day on its own is never given: it
    /// means that day.
    fn add_journal_aliases(&mut self, formats: &[String]) {
        let mut claims: BTreeMap<String, BTreeSet<BlockId>> = BTreeMap::new();
        for (identity, group) in &self.by_identity {
            let Identity::Journal(day) = identity;
            let journal = group[0];
            for format in formats.iter().filter(|f| f.len() <= MAX_ALIAS_FORMAT) {
                let name = normalise_name(&crate::journal::format_day(*day, format));
                // A day written as `2026-10-25` is that day, which is what
                // the journal's name says: a format can't move it to another.
                if !name.is_empty()
                    && !self.by_name.contains_key(&name)
                    && name.parse::<Date>().is_err()
                {
                    claims.entry(name).or_default().insert(journal);
                }
            }
        }
        for (name, journals) in claims {
            if let [journal] = journals.into_iter().collect::<Vec<_>>()[..] {
                self.journal_names.insert(name, journal);
            }
        }
    }

    /// Records each link as a backlink and a mention of what it points at,
    /// then adds the journals of annual days.
    fn add_backlinks(&mut self, references: Vec<(BlockId, Link)>, annual: Vec<(BlockId, BlockId)>) {
        // Resolving only reads the index, so the links are resolved together,
        // and then recorded in the order they came.
        let found: Vec<_> = references
            .par_iter()
            .with_min_len(crate::SPLIT)
            .map(|(_, link)| self.targets(link))
            .collect();
        for ((source, link), found) in references.into_iter().zip(found) {
            let Some((targets, ambiguous)) = found else {
                if link.qualifiers.is_empty() {
                    self.mention_list(&link).push(Mention::of(source, &link));
                }
                continue;
            };
            if !ambiguous {
                self.count_qualifiers(&link, &targets, Count::Add);
            }
            for target in targets {
                self.backlinks
                    .entry(target)
                    .or_default()
                    .push(Backlink { source, ambiguous });
            }
        }
        // Each list stays in document order, with these where they belong.
        for (source, journal) in annual {
            let links = self.backlinks.entry(journal).or_default();
            if !links.iter().any(|b| b.source == source) {
                links.push(Backlink {
                    source,
                    ambiguous: false,
                });
            }
            links.sort_by_key(|b| self.position[&b.source]);
        }
    }

    /// The journals an entity's date-valued properties lead to. A `date` or
    /// `datetime` is on its own day's journal, as if it were written as a link
    /// to it. A `day` or `anniversary` has no year, or marks every year, so it
    /// is a backlink from each year's journal there is.
    fn dated_journals(&self, entity: BlockId) -> Vec<BlockId> {
        let Some(info) = self.entities.get(&entity) else {
            return Vec::new();
        };
        let mut days = BTreeSet::new();
        let mut dates = BTreeSet::new();
        for property in &info.properties {
            let Some(value) = &property.value else {
                continue;
            };
            // Each item is of the first type in a union that reads it.
            let schema = self.schema(&property.key);
            for item in schema.items(value) {
                let item = self.read_days(&item);
                match schema.member(&item) {
                    Some(t @ (ValueType::Day | ValueType::Anniversary)) => {
                        collect_days(&item, t, &mut days);
                    }
                    Some(t @ (ValueType::Date | ValueType::DateTime)) => {
                        collect_dates(&item, t, &mut dates);
                    }
                    _ => {}
                }
            }
        }
        if days.is_empty() && dates.is_empty() {
            return Vec::new();
        }
        self.by_identity
            .iter()
            .filter_map(|(identity, ids)| match identity {
                Identity::Journal(date) => (dates.contains(date)
                    || days.iter().any(|d| d.falls_on(*date)))
                .then_some(ids[0]),
            })
            .collect()
    }

    /// The links an entity's properties make without brackets: the names in
    /// the text of a `ref` property, which mean what `[[name]]` would. They
    /// are links like any other, so they are backlinks and mentions too.
    fn bare_references(&self, entity: BlockId) -> Vec<Link> {
        let Some(info) = self.entities.get(&entity) else {
            return Vec::new();
        };
        let mut links = Vec::new();
        for property in &info.properties {
            let Some(value) = &property.value else {
                continue;
            };
            let schema = self.schema(&property.key);
            for item in schema.items(value) {
                if schema.member(&item) == Some(ValueType::Ref)
                    && let Value::Text(name) = item
                    && !name.trim().is_empty()
                {
                    links.push(Link {
                        name,
                        qualifiers: Vec::new(),
                    });
                }
            }
        }
        links
    }

    /// Notes each property key, written as a line in an entity's properties
    /// block, that no entity is named for, in document order. A tag is a link
    /// and a `##` line is a meta-property: neither is a key.
    fn read_undefined_keys(&mut self, blocks: &[Scanned]) {
        for block in blocks.iter().filter(|b| b.parent.is_none()) {
            if self.canonical.contains_key(&block.id) {
                continue;
            }
            let info = &self.entities[&block.id];
            for property in info
                .properties
                .iter()
                .filter(|p| p.style == PropertyStyle::Line)
            {
                let key = normalise_name(&property.key);
                if key.is_empty() || self.by_name.contains_key(&key) {
                    continue;
                }
                let uses = self.undefined_keys.entry(key).or_default();
                if uses.last().is_none_or(|u| u.entity != block.id) {
                    uses.push(KeyUse {
                        entity: block.id,
                        key: property.key.trim().to_owned(),
                    });
                }
            }
        }
    }

    /// The property keys that no entity has as a name, with who uses each, in
    /// document order. Like [`Index::mentions`], they are entities in all but
    /// being written: see `quiddity-view`.
    pub fn undefined_keys(&self) -> impl Iterator<Item = (&str, &[KeyUse])> {
        self.undefined_keys
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// Who uses the property `key`, if no entity is named for it.
    pub fn undefined_key(&self, key: &str) -> &[KeyUse] {
        self.undefined_keys
            .get(&normalise_name(key))
            .map_or(&[], Vec::as_slice)
    }

    /// Notes a link to a name nobody has made, if `link` is one: no qualifiers,
    /// since qualifiers have to be written on an entity of their own, and no
    /// entity of that name. `at` is where the block is in document order, when
    /// the index is being kept up to date and so the list has to stay in it.
    fn add_mention(&mut self, source: BlockId, link: &Link, at: Option<usize>) {
        if !link.qualifiers.is_empty() || !matches!(self.resolve(link), Resolution::Missing) {
            return;
        }
        let mention = Mention::of(source, link);
        let position = &self.position;
        let list = self.mentions.entry(normalise_name(&link.name)).or_default();
        match at {
            None => list.push(mention),
            Some(at) => {
                let after = list.partition_point(|m| position[&m.source] <= at);
                list.insert(after, mention);
            }
        }
    }

    /// The mentions of the name `link` is to.
    fn mention_list(&mut self, link: &Link) -> &mut Vec<Mention> {
        self.mentions.entry(normalise_name(&link.name)).or_default()
    }

    /// The names that are linked to and that no entity has, with where each is
    /// linked from, in document order. They are entities in all but being
    /// written: see `quiddity-view`.
    pub fn mentions(&self) -> impl Iterator<Item = (&str, &[Mention])> {
        self.mentions
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// Where the name `name` is linked from, if no entity has it.
    pub fn mention(&self, name: &str) -> &[Mention] {
        self.mentions
            .get(&normalise_name(name))
            .map_or(&[], Vec::as_slice)
    }

    /// Counts (or uncounts) the keys a link is qualified by, once for each
    /// entity it reaches and once overall. Callers pass only links that reach
    /// one entity: a qualifier that leaves a link ambiguous told nothing apart. A key written twice counts twice:
    /// it was used twice.
    fn count_qualifiers(&mut self, link: &Link, targets: &[BlockId], how: Count) {
        for qualifier in &link.qualifiers {
            let key = normalise_name(&qualifier.key);
            let keys = targets.iter().map(|&t| (t, key.clone()));
            for entry in keys {
                bump(self.qualifier_uses.entry(entry), how);
            }
            if !targets.is_empty() {
                bump(self.key_qualifier_uses.entry(key), how);
            }
        }
    }

    /// How many links to `entity` are qualified by the property `key`.
    #[must_use]
    pub fn qualifier_uses(&self, entity: BlockId, key: &str) -> usize {
        let key = (self.canonical(entity), normalise_name(key));
        self.qualifier_uses.get(&key).copied().unwrap_or(0)
    }

    /// How many links, to any entity, are qualified by the property `key`.
    #[must_use]
    pub fn key_qualifier_uses(&self, key: &str) -> usize {
        self.key_qualifier_uses
            .get(&normalise_name(key))
            .copied()
            .unwrap_or(0)
    }

    /// What a link refers to, and whether it is ambiguous. `None` if nothing.
    fn targets(&self, link: &Link) -> Option<(Vec<BlockId>, bool)> {
        match self.resolve(link) {
            Resolution::Unique(id) => Some((vec![id], false)),
            Resolution::Ambiguous(ids) => Some((ids, true)),
            Resolution::Missing => None,
        }
    }

    /// Whether `blocks` are the ones this was built from, in the same order,
    /// whatever their text says now. It looks at every block, so it is for
    /// checking code that updates an index rather than building it again.
    #[must_use]
    pub fn is_in_order_of(&self, blocks: &[Scanned]) -> bool {
        blocks.len() == self.position.len()
            && (blocks.iter().enumerate()).all(|(at, b)| self.position.get(&b.id) == Some(&at))
    }

    /// Brings the index up to date with a block's text changing from `old`
    /// to `new`, without building it again, and says whether it could.
    ///
    /// Only an ordinary block's backlinks can change this way: entities,
    /// names, properties, schemas and effective properties are all read from
    /// roots and properties blocks. So this declines (and the caller builds
    /// the index again) for a root, for a properties block either side of the
    /// edit, and for a block with an `id` property either side, which would
    /// change which block `((id))` refers to. It also declines a block it
    /// doesn't know, which is one made since the index was built.
    ///
    /// The blocks must be where they were when the index was built: it relies
    /// on that for their order. [`Index::is_in_order_of`] checks.
    pub fn update_text(&mut self, block: BlockId, old: &str, new: &str) -> bool {
        let Some((old, new)) = self.ordinary_edit(block, old, new) else {
            return false;
        };

        // Where this block's backlinks go: after those of blocks before it.
        let at = self.position[&block];
        for link in &old.links {
            let (targets, ambiguous) = self.targets(link).unwrap_or_default();
            if !ambiguous {
                self.count_qualifiers(link, &targets, Count::Remove);
            }
            for target in targets {
                if let Some(links) = self.backlinks.get_mut(&target) {
                    links.retain(|b| b.source != block);
                }
            }
        }
        // A block is only ever in the mentions of the names its links write.
        for link in &old.links {
            let name = normalise_name(&link.name);
            if let Some(list) = self.mentions.get_mut(&name) {
                list.retain(|m| m.source != block);
                if list.is_empty() {
                    self.mentions.remove(&name);
                }
            }
        }
        for link in &new.links {
            self.add_mention(block, link, Some(at));
            let Some((targets, ambiguous)) = self.targets(link) else {
                continue;
            };
            if !ambiguous {
                self.count_qualifiers(link, &targets, Count::Add);
            }
            for target in targets {
                let position = &self.position;
                let links = self.backlinks.entry(target).or_default();
                // After this block's own earlier links, so they keep their order.
                let after = links.partition_point(|b| position[&b.source] <= at);
                links.insert(
                    after,
                    Backlink {
                        source: block,
                        ambiguous,
                    },
                );
            }
        }
        true
    }

    /// What an edit of an ordinary block's text from `old` to `new` reads as,
    /// or `None` for the edits [`Index::update_text`] declines.
    fn ordinary_edit(&self, block: BlockId, old: &str, new: &str) -> Option<(Read, Read)> {
        let known = self.root_of.get(&block).is_some_and(|&root| root != block);
        let properties_block = |text| parse_properties_block(text).is_some();
        // A blob is listed by what its first line says.
        let blob = |text: &str| crate::Asset::in_block(text).is_some();
        if !known || properties_block(old) || properties_block(new) || blob(old) || blob(new) {
            return None;
        }
        let (old, new) = (read_block(old, false), read_block(new, false));
        if [&old, &new]
            .iter()
            .any(|read| crate::ref_id::of(&read.block.meta).is_some())
        {
            return None;
        }
        Some((old, new))
    }

    /// Whether an edit of a block's text from `old` to `new` leaves every
    /// entity as it was: which there are, their names and properties, and so
    /// what lists of them say. It is an ordinary block that [`update_text`]
    /// can take, and it has the same links without qualifiers, as written and
    /// in the same order, before and after (tags and inline properties are
    /// links). Only those can make a virtual entity for a name nobody has, and
    /// the first written is what it is called, so none is made, lost or
    /// renamed. What the block says, and so its backlinks, the words it counts
    /// and what is found in it, can change.
    ///
    /// [`update_text`]: Index::update_text
    #[must_use]
    pub fn text_edit_keeps_entities(&self, block: BlockId, old: &str, new: &str) -> bool {
        let Some((old, new)) = self.ordinary_edit(block, old, new) else {
            return false;
        };
        let written = |read: &Read| -> Vec<String> {
            read.links
                .iter()
                .filter(|l| l.qualifiers.is_empty())
                .map(|l| l.name.trim().to_owned())
                .collect()
        };
        written(&old) == written(&new)
    }

    /// Reads each property entity's meta-properties over the built-in
    /// schemas. An entity defines the property of its name, and of each alias,
    /// when it is the only one with that name ([`Index::property_entity`]).
    fn read_schemas(&mut self) {
        let mut schemas = HashMap::new();
        let mut flags = HashMap::new();
        let mut contact_keys = Vec::new();
        for (&id, info) in &self.entities {
            // `##tag` is for any entity, and isn't about the property.
            let meta: Vec<_> = info
                .meta
                .iter()
                .filter(|m| {
                    !tags::is_tag(m) && !crate::journal::is_journal(m) && !crate::ref_id::is_id(m)
                })
                .cloned()
                .collect();
            if meta.is_empty() || !self.defines_property(id) {
                continue;
            }
            let names = std::iter::once(normalise_name(&info.name))
                .chain(info.aliases().into_iter().map(canonical_value));
            for key in names.filter(|k| !k.is_empty()) {
                let base = PropertySchema::builtin(&key).unwrap_or_default();
                let (schema, problems) = base.with_meta(&meta);
                if key == normalise_name(&info.name) {
                    flags.insert(id, problems);
                    if let Some(mapping) = &schema.contact {
                        contact_keys.push((info.name.clone(), mapping.clone()));
                    }
                }
                schemas.insert(key, schema);
            }
        }
        contact_keys.sort();
        self.schemas = schemas;
        self.meta_flags = flags;
        self.contact_keys = contact_keys;
    }

    /// The properties that fill a contact's fields, as their entities are
    /// named, in name order: what `##contact` says, for every property
    /// entity that defines one.
    #[must_use]
    pub fn contact_keys(&self) -> &[(String, ContactMapping)] {
        &self.contact_keys
    }

    /// The schema for the property `key`.
    #[must_use]
    pub fn schema(&self, key: &str) -> Cow<'_, PropertySchema> {
        let key = normalise_name(key);
        match self.schemas.get(&key) {
            Some(schema) => Cow::Borrowed(schema),
            None => Cow::Owned(PropertySchema::builtin(&key).unwrap_or_default()),
        }
    }

    /// The entity a block is in, before duplicates are merged: the block
    /// itself if it is one. `None` for a block the index has not seen.
    #[must_use]
    pub fn entity_of(&self, block: BlockId) -> Option<BlockId> {
        self.root_of.get(&block).copied()
    }

    #[must_use]
    pub fn entity(&self, id: BlockId) -> Option<&EntityInfo> {
        self.entities.get(&id)
    }

    /// The blobs in the graph, in document order: the blocks whose first line
    /// is a `##blob` line, with what it says. A line that can't be read is
    /// not listed: the view flags it on its chip.
    pub fn assets(&self) -> impl Iterator<Item = (BlockId, crate::Asset)> + '_ {
        self.blobs.iter().cloned()
    }

    /// The parameter of every `##blob` line, as written, including the ones
    /// that can't be read, so that a damaged line can still be told from no
    /// line at all.
    pub fn blob_lines(&self) -> impl Iterator<Item = &str> {
        self.blob_lines.iter().map(String::as_str)
    }

    /// All entities, duplicates excluded.
    pub fn entities(&self) -> impl Iterator<Item = &EntityInfo> {
        self.entities
            .values()
            .filter(|e| !self.canonical.contains_key(&e.id))
    }

    /// The entity a duplicate has been merged into, or `id` itself.
    #[must_use]
    pub fn canonical(&self, id: BlockId) -> BlockId {
        self.canonical.get(&id).copied().unwrap_or(id)
    }

    /// Entities with this name or alias.
    #[must_use]
    pub fn named(&self, name: &str) -> Vec<BlockId> {
        self.named_as(&normalise_name(name))
    }

    /// [`Index::named`] for a name that has been normalised already.
    fn named_as(&self, key: &str) -> Vec<BlockId> {
        self.by_name
            .get(key)
            .map_or_default(|ids| ids.iter().copied().collect())
    }

    /// Follows a link: entities with the link's name or alias whose
    /// properties match all of the link's qualifiers. A qualifier is matched
    /// by what an entity writes or what it inherits.
    #[must_use]
    pub fn resolve(&self, link: &Link) -> Resolution {
        self.resolve_with(link, true)
    }

    /// Follows a link as [`Index::resolve`] does, but matching qualifiers
    /// against written properties only. Effective properties are made from
    /// the references that links resolve, so those links can't wait for them.
    pub(crate) fn resolve_written(&self, link: &Link) -> Resolution {
        self.resolve_with(link, false)
    }

    fn resolve_with(&self, link: &Link, inherited: bool) -> Resolution {
        let key = normalise_name(&link.name);
        let mut found = self.named_as(&key);
        if found.is_empty() {
            found.extend(self.journal_names.get(&key));
        }
        let mut matches: Vec<_> = found
            .into_iter()
            .filter(|&id| {
                link.qualifiers
                    .iter()
                    .all(|q| self.entities[&id].matches(q) || (inherited && self.inherits(id, q)))
            })
            .collect();
        match matches.len() {
            0 => Resolution::Missing,
            1 => Resolution::Unique(matches[0]),
            _ => {
                matches.sort();
                Resolution::Ambiguous(matches)
            }
        }
    }

    /// Whether a value the entity has by inheritance, or another effective
    /// route, satisfies the qualifier. Written values are
    /// [`EntityInfo::matches`]'s, which compares a list as one value.
    fn inherits(&self, id: BlockId, q: &Qualifier) -> bool {
        let key = normalise_name(&q.key);
        let Some(items) = self.effective.get(&id).and_then(|eff| eff.get(&key)) else {
            return false;
        };
        items
            .iter()
            .filter(|item| item.from.is_some())
            .any(|item| match (&q.value, &item.value) {
                (None, _) => true,
                (Some(want), Some(have)) => value_matches(have, want),
                (Some(_), None) => false,
            })
    }

    /// The block that `((id))` refers to: the first in document order of
    /// those with this `##id`, so that a copy pasted after the original
    /// doesn't take its references.
    #[must_use]
    pub fn resolve_block_ref(&self, id: &str) -> Option<BlockId> {
        self.blocks_with_ref_id(id).first().copied()
    }

    /// Every block with this `##id`, in document order. More than one is a
    /// mistake (a block copied as text, say) for the view to flag.
    #[must_use]
    pub fn blocks_with_ref_id(&self, id: &str) -> &[BlockId] {
        self.by_ref_id.get(id).map_or(&[], Vec::as_slice)
    }

    /// Blocks linking to `target`.
    pub fn backlinks(&self, target: BlockId) -> &[Backlink] {
        self.backlinks.get(&target).map_or(&[], Vec::as_slice)
    }

    /// Whether `block` is an entity's properties block, whose links are its
    /// properties' rather than something written in the page.
    #[must_use]
    pub fn is_properties_block(&self, block: BlockId) -> bool {
        self.properties_blocks.contains(&block)
    }

    /// The entity with this identity.
    #[must_use]
    pub fn by_identity(&self, identity: &Identity) -> Option<BlockId> {
        self.by_identity.get(identity).map(|ids| ids[0])
    }

    /// The journal page for `date`.
    #[must_use]
    pub fn journal(&self, date: Date) -> Option<BlockId> {
        self.by_identity(&Identity::Journal(date))
    }

    /// The day a link names, if it leads to a journal.
    #[must_use]
    pub fn link_day(&self, link: &Link) -> Option<Date> {
        let Resolution::Unique(id) = self.resolve(link) else {
            return None;
        };
        match self.entity(self.canonical(id))?.identity()? {
            Identity::Journal(day) => Some(day),
        }
    }

    /// A date property's value with each link to a journal read as its day,
    /// so that `[[2026-10-25]]` and `2026-10-25` mean the same. Anything else
    /// is left as it was.
    #[must_use]
    pub fn read_days(&self, value: &Value) -> Value {
        match value {
            Value::Link(link) => self
                .link_day(link)
                .map_or_else(|| value.clone(), |day| Value::Text(day.to_string())),
            Value::List(items) => Value::List(items.iter().map(|v| self.read_days(v)).collect()),
            _ => value.clone(),
        }
    }

    /// The entity that defines the property `key`: the only entity with that
    /// name or alias, found as a link to the name alone would. With none, or
    /// several, the property has no entity to define it.
    #[must_use]
    pub fn property_entity(&self, key: &str) -> Option<BlockId> {
        let found = self.named(key);
        match found.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// Whether `id` is the entity that defines the property of its own name.
    #[must_use]
    pub fn defines_property(&self, id: BlockId) -> bool {
        self.entities
            .get(&id)
            .is_some_and(|info| self.property_entity(&info.name) == Some(id))
    }

    /// Groups of entities sharing an identity, lowest ID (the one kept) first.
    pub fn duplicates(&self) -> impl Iterator<Item = &[BlockId]> {
        self.by_identity
            .values()
            .filter(|g| g.len() > 1)
            .map(Vec::as_slice)
    }
}

/// The day a `day` or `anniversary` item gives, ignoring what can't be read,
/// which is flagged elsewhere.
fn collect_days(item: &Value, value_type: ValueType, days: &mut BTreeSet<Day>) {
    if let Value::Text(text) = item {
        days.extend(match value_type {
            ValueType::Day => text.parse().ok(),
            _ => text.trim().parse().ok().map(Day::of),
        });
    }
}

/// The date a `date` or `datetime` item gives. A `datetime` is on the day it
/// is written with, whatever its offset.
fn collect_dates(item: &Value, value_type: ValueType, dates: &mut BTreeSet<Date>) {
    if let Value::Text(text) = item {
        let text = text.trim();
        dates.extend(match value_type {
            ValueType::DateTime => text
                .parse::<jiff::Timestamp>()
                .ok()
                .and_then(|_| text.split(['T', 't', ' ']).next())
                .and_then(|day| day.parse::<Date>().ok()),
            _ => text.parse::<Date>().ok(),
        });
    }
}

/// A value's comparison form: names and text compare like names, ignoring
/// case and repeated whitespace.
pub fn canonical_value(value: &Value) -> String {
    match value {
        Value::Text(s) => normalise_name(s),
        Value::Link(link) => normalise_name(&link.name),
        Value::BlockRef(id) => format!("(({id}))"),
        Value::List(items) => {
            let items: Vec<_> = items.iter().map(canonical_value).collect();
            format!("[{}]", items.join(", "))
        }
    }
}

fn value_matches(have: &Value, want: &Value) -> bool {
    match have {
        Value::List(items) if !matches!(want, Value::List(_)) => {
            items.iter().any(|i| value_matches(i, want))
        }
        _ => canonical_value(have) == canonical_value(want),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Option<Value> {
        Some(Value::Text(s.to_owned()))
    }

    // Resolution and backlinks from prose are property-tested against an
    // oracle in tests/index.rs.

    /// A build finds what `fill` parsed, so only its count shows that it
    /// parsed what a build would ask for, and only that.
    #[test]
    fn what_a_build_will_ask_for_is_parsed_once() {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Page").unwrap();
        graph.create_block(Some(page), None, "type:: note").unwrap();
        let second = graph.create_block(Some(page), None, "second").unwrap();
        let mut cache = ReadCache::default();
        let blocks = graph.scan().unwrap();

        assert_eq!(cache.fill(&blocks), 2, "every block but the entity");
        assert_eq!(cache.fill(&blocks), 0);

        graph.set_text(second, "changed").unwrap();
        assert_eq!(cache.fill(&graph.scan().unwrap()), 1);

        // The same text is read differently as the first child.
        graph.move_block(second, Some(page), Some(0)).unwrap();
        assert_eq!(cache.fill(&graph.scan().unwrap()), 2);
    }

    #[test]
    fn links_in_values_and_block_refs() -> Result<()> {
        let graph = Graph::new();
        let jane = graph.create_entity("Jane", &[])?;
        let notes = graph.create_entity(
            "Notes",
            &[(
                "about",
                Some(Value::Link(Link {
                    name: "Jane".into(),
                    qualifiers: vec![],
                })),
            )],
        )?;
        let props = graph.children(notes)[0];
        let inline = graph.create_block(Some(notes), None, "#with([ [[Jane]]])")?;
        let quoted = graph.create_block(Some(notes), None, "Quotable\n##id(abc-123)")?;
        // `id::` is an ordinary property: nothing is called by it.
        graph.create_block(Some(notes), None, "Old\nid:: old-1")?;
        let index = Index::build(&graph)?;

        let sources: Vec<_> = index.backlinks(jane).iter().map(|b| b.source).collect();
        assert_eq!(
            sources,
            [props, inline],
            "links in property values are backlinks"
        );
        assert_eq!(index.resolve_block_ref("abc-123"), Some(quoted));
        assert_eq!(index.resolve_block_ref("nope"), None);
        assert_eq!(index.blocks_with_ref_id("nope"), []);
        assert_eq!(index.resolve_block_ref("old-1"), None);
        Ok(())
    }

    /// The order blocks were made in says nothing about which is the copy.
    #[test]
    fn a_shared_id_is_the_first_block_in_the_documents() -> Result<()> {
        let graph = Graph::new();
        let page = graph.create_entity("Page", &[])?;
        let made_first = graph.create_block(Some(page), None, "a\n##id(x)")?;
        let shown_first = graph.create_block(Some(page), Some(0), "b\n##id(x)")?;
        let index = Index::build(&graph)?;
        assert_eq!(index.blocks_with_ref_id("x"), [shown_first, made_first]);
        assert_eq!(index.resolve_block_ref("x"), Some(shown_first));
        Ok(())
    }

    /// An entity's properties are those of its first child, and only if that
    /// is a properties block: the next block in reading order is not enough
    /// (it may belong to another entity), nor is a child that merely has an
    /// inline property in its prose.
    #[test]
    fn only_a_first_child_of_properties_gives_properties() -> Result<()> {
        let graph = Graph::new();
        let prose = graph.create_block(None, None, "Prose")?;
        graph.create_block(Some(prose), None, "done, #status(done)")?;
        // Childless, and followed by an entity named like a property line.
        let empty = graph.create_block(None, None, "Empty")?;
        graph.create_block(None, None, "key:: value")?;
        let real = graph.create_entity("Real", &[("key", text("value"))])?;
        let index = Index::build(&graph)?;

        let keys = |id| -> Vec<String> {
            index
                .entity(id)
                .unwrap()
                .properties
                .iter()
                .map(|p| p.key.clone())
                .collect()
        };
        assert!(keys(prose).is_empty(), "prose is not a properties block");
        assert!(
            keys(empty).is_empty(),
            "the next entity's name is not its properties"
        );
        assert_eq!(keys(real), ["key"]);
        Ok(())
    }

    /// A link to a journal is its day, and nothing else is.
    #[test]
    fn a_link_to_a_journal_reads_as_its_day() -> Result<()> {
        let graph = Graph::new();
        let on: Date = "2026-10-25".parse().unwrap();
        crate::create_journal(&graph, on)?;
        graph.create_entity("Elsewhere", &[])?;
        let index = Index::build(&graph)?;
        let link = |name: &str| Link {
            name: name.to_owned(),
            qualifiers: Vec::new(),
        };

        assert_eq!(index.link_day(&link("2026-10-25")), Some(on));
        assert_eq!(index.link_day(&link("Elsewhere")), None);
        assert_eq!(index.link_day(&link("2026-10-26")), None, "no journal");
        let read = |v: Value| index.read_days(&v);
        assert_eq!(
            read(Value::List(vec![
                Value::Link(link("2026-10-25")),
                Value::Link(link("Elsewhere")),
                text_value("2026-10-27"),
            ])),
            Value::List(vec![
                text_value("2026-10-25"),
                Value::Link(link("Elsewhere")),
                text_value("2026-10-27"),
            ])
        );
        Ok(())
    }

    /// An index of `graph` in which journals answer to `formats` too.
    fn with_formats(graph: &Graph, formats: &[&str]) -> Result<Index> {
        let journal_aliases = formats.iter().map(|f| (*f).to_owned()).collect();
        Ok(Index::from_scan_with(
            &graph.scan()?,
            &mut ReadCache::default(),
            &Reading { journal_aliases },
        ))
    }

    /// The journals a link to `name` leads to.
    fn reached(index: &Index, name: &str) -> Vec<BlockId> {
        match index.resolve(&Link {
            name: name.to_owned(),
            qualifiers: Vec::new(),
        }) {
            Resolution::Missing => Vec::new(),
            Resolution::Unique(id) => vec![id],
            Resolution::Ambiguous(ids) => ids,
        }
    }

    /// Whoever builds an index of a graph, without saying how to read it, gets
    /// the graph's own choice.
    #[test]
    fn a_graph_is_read_as_its_settings_ask() -> Result<()> {
        let graph = Graph::new();
        let day = "2026-10-25".parse().unwrap();
        let journal = crate::create_journal(&graph, day)?;
        assert!(reached(&Index::build(&graph)?, "25/10/2026").is_empty());
        graph.apply_settings(&crate::Settings {
            journal_aliases: Some(vec!["DD/MM/YYYY".to_owned()]),
            ..crate::Settings::default()
        })?;
        assert_eq!(reached(&Index::build(&graph)?, "25/10/2026"), [journal]);
        Ok(())
    }

    /// A journal answers to its day in each format, and to nothing that
    /// would make links to it unclear.
    #[test]
    fn a_journal_answers_to_its_day_in_each_alias_format() -> Result<()> {
        let graph = Graph::new();
        let day = crate::create_journal(&graph, "2026-10-25".parse().unwrap())?;
        let other = crate::create_journal(&graph, "2026-10-26".parse().unwrap())?;
        let taken = graph.create_entity("26/10/2026", &[])?;
        let index = with_formats(&graph, &["DD/MM/YYYY", "MMMM D, YYYY", "MMM"])?;
        assert_eq!(reached(&index, "25/10/2026"), [day]);
        assert_eq!(reached(&index, "october 25, 2026"), [day], "as names are");
        assert_eq!(reached(&index, "2026-10-25"), [day]);
        assert_eq!(reached(&index, "26/10/2026"), [taken], "a real name wins");
        assert_eq!(reached(&index, "Oct"), [], "two days write it: no one's");
        assert_eq!(reached(&index, "October 26, 2026"), [other]);
        assert_eq!(reached(&index, "25/10/2025"), []);
        let link = Link {
            name: "25/10/2026".to_owned(),
            qualifiers: Vec::new(),
        };
        assert_eq!(index.link_day(&link), Some("2026-10-25".parse().unwrap()));
        assert!(index.mentions().next().is_none());
        Ok(())
    }

    /// The names are for links alone: nobody has them as a name or an alias,
    /// nothing is duplicated, and a page called one stays a page of its own.
    #[test]
    fn alias_formats_make_no_aliases_and_merge_nothing() -> Result<()> {
        let graph = Graph::new();
        let on: Date = "2026-10-25".parse().unwrap();
        let day = crate::create_journal(&graph, on)?;
        let page = graph.create_entity("25/10/2026", &[])?;
        let with = with_formats(&graph, &["DD/MM/YYYY", "M/D"])?;
        assert_eq!(with.duplicates().count(), 0);
        assert_eq!(with.canonical(page), page);
        assert_eq!(with.journal(on), Some(day));
        assert!(with.entity(day).unwrap().aliases().is_empty());
        assert_eq!(reached(&with, "25/10/2026"), [page]);
        assert_eq!(with.named("10/25"), [], "not a name, so not a property");
        assert_eq!(with.property_entity("10/25"), None);
        assert_eq!(reached(&with, "10/25"), [day]);

        // Two journals of one day are duplicates whatever the formats say,
        // and the one kept is the one the name leads to.
        let twin = crate::create_journal(&graph, on)?;
        let with = with_formats(&graph, &["M/D"])?;
        assert_eq!(with.duplicates().collect::<Vec<_>>(), [[day, twin]]);
        assert_eq!(reached(&with, "10/25"), [day]);
        Ok(())
    }

    /// A format that is too long to be a day is not used.
    #[test]
    fn a_very_long_format_is_ignored() -> Result<()> {
        let graph = Graph::new();
        let day = crate::create_journal(&graph, "2026-10-25".parse().unwrap())?;
        let fits = format!("{}D", "x".repeat(MAX_ALIAS_FORMAT - 1));
        let too_long = format!("{}M", "y".repeat(MAX_ALIAS_FORMAT));
        let index = with_formats(&graph, &[&fits, &too_long])?;
        assert_eq!(
            reached(&index, &format!("{}25", "x".repeat(MAX_ALIAS_FORMAT - 1))),
            [day]
        );
        assert_eq!(
            reached(&index, &format!("{}10", "y".repeat(MAX_ALIAS_FORMAT))),
            []
        );
        Ok(())
    }

    /// A format can't make one day's journal answer to another day's name.
    #[test]
    fn a_format_does_not_move_a_day_to_another() -> Result<()> {
        let graph = Graph::new();
        let day = crate::create_journal(&graph, "2026-10-12".parse().unwrap())?;
        let index = with_formats(&graph, &["YYYY-DD-MM"])?;
        assert_eq!(reached(&index, "2026-12-10"), [], "that day has no journal");
        assert_eq!(reached(&index, "2026-10-12"), [day]);
        Ok(())
    }

    fn text_value(s: &str) -> Value {
        Value::Text(s.to_owned())
    }

    #[test]
    fn identities() -> Result<()> {
        let graph = Graph::new();
        let on = "2026-10-25".parse().unwrap();
        let day = crate::create_journal(&graph, on)?;
        let dup = crate::create_journal(&graph, on)?;
        let status = graph.create_entity("Status", &[("type", text("property"))])?;
        let broken = graph.create_entity("Not a date", &[])?;
        graph.create_block(Some(broken), None, "##journal(soon)")?;
        // `type:: journal` and `date::` mean nothing now.
        graph.create_entity(
            "Old style",
            &[("type", text("journal")), ("date", text("2026-10-25"))],
        )?;
        let index = Index::build(&graph)?;

        let date: Date = "2026-10-25".parse().unwrap();
        assert_eq!(index.journal(date), Some(day));
        assert_eq!(index.canonical(dup), day);
        assert_eq!(index.named("2026-10-25"), vec![day]);
        assert_eq!(index.property_entity("status"), Some(status));
        assert_eq!(
            index.duplicates().collect::<Vec<_>>(),
            vec![&[day, dup][..]]
        );
        Ok(())
    }
}

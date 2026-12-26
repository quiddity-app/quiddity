//! The read side: entities, journals, favourites and references.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use jiff::Timestamp;
use jiff::civil::Date;
use quiddity_core::schema::{Typed, ValueType, coerce};
use quiddity_core::syntax::{
    Link, MetaProperty, Property as Prop, PropertyStyle, Value, format_link, format_value,
    is_properties_block, natural_key, normalise_name, parse_block, parse_properties_block,
    text_with_links,
};
use quiddity_core::{BlockId, Day, Home, Identity, Index, Resolution, Scanned, ensure_journal};
use serde::Serialize;

use crate::virtual_entity::Named;

use crate::meta::{Inherited, Inverse};
use crate::{Error, Facts, Result, TextFacts, View};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntityRef {
    pub id: String,
    pub title: String,
}

/// A device that has recorded itself in the graph: one that holds it, or is
/// let in to.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    /// Its endpoint ID, which another device needs to let it in.
    pub id: String,
    /// When it last recorded itself, as an RFC 3339 timestamp in UTC.
    pub seen: String,
    /// What a person calls it, if anyone has said.
    pub name: Option<String>,
}

/// The entities, and which of them link to which, for drawing as a graph.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Connections {
    /// As [`View::entities`], with whether each is a journal page.
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

/// An entity as the graph draws it.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub title: String,
    /// Whether it is a journal page, which the graph can leave out.
    pub journal: bool,
    /// Whether it has no content: no words outside its title and its
    /// properties block. A name nobody has made is empty.
    pub empty: bool,
}

/// What in the rest of the graph depends on some entities, for the question
/// before they are deleted.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Dependents {
    /// How many of them there is something to delete of: a name that is only
    /// linked to has nothing.
    pub entities: usize,
    /// Blocks in other entities with a link or a tag that will go nowhere. One
    /// that also matches an entity that stays will go there.
    pub links: usize,
    /// Other entities with a property that one of them defines. A tag is a
    /// link, so isn't counted here.
    pub properties: usize,
}

/// An entity in the trash.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    pub id: String,
    pub title: String,
    /// When it was deleted, in seconds since the epoch, if that is known.
    pub deleted: Option<i64>,
    /// Whether another device has changed it since.
    pub changed: bool,
    /// Whether nobody deleted it: it was written on one device in or under what
    /// another had deleted.
    pub rescued: bool,
}

/// One row of the list of every entity.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub title: String,
    /// Enough of the entity's tags to tell it from the others with the same
    /// title. Empty when the title is unique.
    pub tags: Vec<String>,
    /// Words in its blocks, not counting its title or its property lines.
    pub words: usize,
    /// Blocks in other entities that link to it.
    pub incoming: usize,
    /// When it was made, in seconds since the Unix epoch. `None` if that
    /// wasn't recorded or the history that says has been compacted away.
    pub created: Option<i64>,
    /// When a block of it was last added, moved or edited, in the same units.
    pub modified: Option<i64>,
    /// Whether it is a journal page, so the list can leave the days out.
    pub journal: bool,
}

/// Where the UI opens: the graph's `home` setting, with an entity found.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Start {
    Journals,
    All,
    Graph,
    Entity { id: String },
}

/// One entity linking to another, from anywhere in its blocks. However many
/// links there are, there is one edge.
#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub source: String,
    pub target: String,
    /// A link made by a property rather than written: from each end of a
    /// property to the entity that defines it. Drawn lighter, and not a
    /// reference. A pair that is also linked outright is one strong edge.
    pub weak: bool,
    /// Whether at least one of the links is written outside a properties
    /// block, in the page's own text. A property's value links too, but says
    /// less about what a page is near, so a view choosing what to show can
    /// leave those out. Always false for a weak edge.
    pub written: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub id: String,
    pub text: String,
    /// The properties written in `text`, in order, for rendering as chips.
    pub properties: Vec<Property>,
    /// The file this block is, if its first line is a `##blob` line that can
    /// be read. The rest of `text` is its caption.
    pub blob: Option<BlobInfo>,
    /// Whether this is its entity's properties block, which the UI draws and
    /// edits differently.
    pub properties_block: bool,
    /// Whether `children` leaves some of the block's children out: it is
    /// shown only as the way to a reference. The UI draws no side bar beside
    /// children that are not all there.
    pub partial: bool,
    /// Whether it has children that `children` leaves out because they are
    /// nested deeper than [`MAX_DEPTH`].
    pub cut: bool,
    pub children: Vec<Block>,
}

/// One property written in a block's text.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Property {
    pub key: String,
    pub value: Option<PropertyValue>,
    /// `#key(value)` within the text, rather than `key:: value` on a line.
    pub inline: bool,
    /// Where it is written, in UTF-16 units of `text`, which is what
    /// JavaScript counts in. For a line property, the whole line.
    pub start: usize,
    pub end: usize,
    /// The entity that defines the property, if there is one.
    pub definition: Option<String>,
    /// A `##key(parameter)` line, whose parameter is its value as text.
    pub meta: bool,
    /// What doesn't fit the property's schema here, in words. Only the
    /// properties an entity writes for itself, and its meta-properties, are
    /// checked.
    pub flags: Vec<String>,
}

/// A property's value, as written.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PropertyValue {
    Text {
        text: String,
    },
    /// `key` is how the link is written between its brackets, to look it up in
    /// the `links` of the entity or reference it is in.
    Link {
        name: String,
        key: String,
    },
    Ref {
        id: String,
    },
    List {
        items: Vec<PropertyValue>,
    },
    /// Text with links or block references written in it, in order.
    Parts {
        items: Vec<PropertyValue>,
    },
}

/// Records where a link goes, under its [`link_key`].
pub(crate) fn add_link(index: &Index, link: &Link, links: &mut BTreeMap<String, ResolvedLink>) {
    let target = match index.resolve(link) {
        Resolution::Unique(id) => LinkTarget::Entity {
            id: index.canonical(id).to_string(),
        },
        Resolution::Ambiguous(ids) => LinkTarget::Ambiguous {
            ids: ids.iter().map(ToString::to_string).collect(),
        },
        // A name nobody has made is an entity all the same, until it is
        // written to. One with qualifiers has nothing to carry them.
        Resolution::Missing if link.qualifiers.is_empty() => LinkTarget::Entity {
            id: crate::virtual_entity::id_of(&link.name),
        },
        Resolution::Missing => LinkTarget::Missing,
    };
    links.insert(
        link_key(link),
        ResolvedLink {
            name: link.name.clone(),
            qualifiers: link_qualifiers(link),
            target,
        },
    );
}

/// A link as written between its brackets: the key of [`Entity::links`].
pub(crate) fn link_key(link: &Link) -> String {
    let written = format_link(link);
    written
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
        .unwrap_or(&written)
        .to_owned()
}

/// The qualifiers of a link as written, which follow its name in [`link_key`].
pub(crate) fn link_qualifiers(link: &Link) -> String {
    let bare = Link {
        name: link.name.clone(),
        qualifiers: Vec::new(),
    };
    link_key(link)[link_key(&bare).len()..].to_owned()
}

/// The day a date property's value is written as, and the journal for it, if
/// there is one.
fn day_journal(index: &Index, value: &Value) -> Option<(String, BlockId)> {
    let Value::Text(text) = value else {
        return None;
    };
    let day: Date = text.trim().parse().ok()?;
    Some((day.to_string(), index.journal(day)?))
}

/// Records where the names written without brackets in a reference property's
/// value go, and the journals that the days in a date property's value go to,
/// as [`typed_property_value`] shows them as links. Each item of a union is
/// read as the first member that reads it.
pub(crate) fn add_ref_links(
    index: &Index,
    key: &str,
    value: &Value,
    links: &mut BTreeMap<String, ResolvedLink>,
) {
    let schema = index.schema(key);
    for item in schema.items(value) {
        match schema.member(&item) {
            Some(ValueType::Date | ValueType::Anniversary) => {
                if let Some((day, journal)) = day_journal(index, &item) {
                    // A link written in the block, if there is one, is as good.
                    links.entry(day.clone()).or_insert(ResolvedLink {
                        name: day,
                        qualifiers: String::new(),
                        target: LinkTarget::Entity {
                            id: index.canonical(journal).to_string(),
                        },
                    });
                }
            }
            // A link written in brackets is one of its block's links already.
            Some(ValueType::Ref) => {
                if let Value::Text(name) = item {
                    let link = Link {
                        name,
                        qualifiers: Vec::new(),
                    };
                    add_link(index, &link, links);
                }
            }
            _ => {}
        }
    }
}

/// A property's value as `key`'s schema reads it: a reference's items are
/// links whether or not they were written in brackets, a date is a link to
/// its journal, a day is shown in its canonical form, and any other text
/// shows the links written in it. In a union each item is read as the first
/// member that reads it.
pub(crate) fn typed_property_value(index: &Index, key: &str, value: &Value) -> PropertyValue {
    let schema = index.schema(key);
    let item = |v: Value| match (schema.member(&v), v) {
        (Some(ValueType::Ref), Value::Text(name)) => {
            let link = Link {
                name,
                qualifiers: Vec::new(),
            };
            PropertyValue::Link {
                key: link_key(&link),
                name: link.name,
            }
        }
        (Some(ValueType::Date | ValueType::Anniversary), v) => match day_journal(index, &v) {
            Some((day, _)) => PropertyValue::Link {
                key: day.clone(),
                name: day,
            },
            None => property_value(&v),
        },
        // Shown in its canonical form, whichever way it was written.
        (Some(ValueType::Day), Value::Text(text)) => PropertyValue::Text {
            text: text.parse::<Day>().map_or(text, |day| day.to_string()),
        },
        (_, v) => property_value(&v),
    };
    let mut items: Vec<PropertyValue> = schema.items(value).into_iter().map(item).collect();
    match value {
        Value::List(_) => PropertyValue::List { items },
        _ if items.len() == 1 => items.remove(0),
        // Names split out of one piece of text.
        _ => PropertyValue::List { items },
    }
}

pub(crate) fn property_value(value: &Value) -> PropertyValue {
    match value {
        Value::Text(text) => match text_with_links(text).as_slice() {
            [Value::Text(_)] | [] => PropertyValue::Text { text: text.clone() },
            parts => PropertyValue::Parts {
                items: parts.iter().map(property_value).collect(),
            },
        },
        Value::Link(link) => PropertyValue::Link {
            name: link.name.clone(),
            key: link_key(link),
        },
        Value::BlockRef(id) => PropertyValue::Ref { id: id.clone() },
        Value::List(items) => PropertyValue::List {
            items: items.iter().map(property_value).collect(),
        },
    }
}

/// UTF-16 units in the first `byte` bytes of `text`.
fn utf16_at(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn property(text: &str, p: &Prop, index: &Index) -> Property {
    // A property's key goes to the entity that defines it, and a tag to the
    // entity it names.
    let definition = if p.style == PropertyStyle::Inline {
        match index.resolve(&quiddity_core::tags::link(&p.key)) {
            Resolution::Unique(id) => Some(index.canonical(id).to_string()),
            _ => None,
        }
    } else {
        index
            .property_entity(&p.key)
            .map(|id| index.canonical(id).to_string())
    };
    // A key that no entity is named for goes to its virtual entity, so long as
    // some properties block uses it (one in a prose block is flagged, and
    // doesn't make an entity).
    let definition = definition.or_else(|| {
        (p.style != PropertyStyle::Inline && !index.undefined_key(&p.key).is_empty())
            .then(|| crate::virtual_entity::id_of(&p.key))
    });
    Property {
        definition,
        key: p.key.clone(),
        value: p
            .value
            .as_ref()
            .map(|v| typed_property_value(index, &p.key, v)),
        inline: p.style == PropertyStyle::Inline,
        start: utf16_at(text, p.span.start),
        end: utf16_at(text, p.span.end),
        meta: false,
        flags: Vec::new(),
    }
}

fn meta_property(text: &str, m: &MetaProperty) -> Property {
    Property {
        definition: None,
        key: m.key.clone(),
        value: match (&m.value, &m.parameter) {
            (Some(v), _) => Some(property_value(v)),
            (None, p) => p.as_ref().map(|p| PropertyValue::Text { text: p.clone() }),
        },
        inline: false,
        start: utf16_at(text, m.span.start),
        end: utf16_at(text, m.span.end),
        meta: true,
        flags: Vec::new(),
    }
}

/// Where a `[[link]]` goes.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LinkTarget {
    Entity { id: String },
    Ambiguous { ids: Vec<String> },
    Missing,
}

/// A link in a block, as the UI draws it.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedLink {
    /// What the link is called, which is all that is shown of it.
    pub name: String,
    /// The `#key(value)` qualifiers that narrow it, written out; empty if
    /// there are none. Shown on hover rather than in the text.
    pub qualifiers: String,
    #[serde(flatten)]
    pub target: LinkTarget,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entity {
    pub id: String,
    pub title: String,
    /// False for journals and property entities, which are identified by
    /// their date or name.
    pub renamable: bool,
    pub blocks: Vec<Block>,
    /// Every link in the entity's blocks, and in its inherited values,
    /// keyed by the text between the brackets as the syntax crate writes it.
    /// Links written some other way are not found here and render as
    /// unresolved.
    pub links: BTreeMap<String, ResolvedLink>,
    /// Values it has from other entities, through a property with
    /// `##inherits` or `##transitive`.
    pub inherited: Vec<Inherited>,
    /// For each inverse label that has any, the entities related to it the
    /// other way round, as a tree.
    pub inverses: Vec<Inverse>,
    /// What doesn't fit a schema and has no chip of its own to show on, in
    /// words.
    pub flags: Vec<String>,
}

/// A binary kept in the graph: what its block says about it.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlobInfo {
    /// The BLAKE3 hash of the bytes, in hex: what to ask the shell for.
    pub hash: String,
    pub mime: String,
    /// In bytes.
    pub size: u64,
    pub name: Option<String>,
}

/// How many levels of blocks a page is given with. Nobody nests this deep on
/// purpose, but another device or an import can, and a [`Block`] holds its
/// children, so working through one takes stack for every level. In the
/// browser that runs out at about a thousand, which stops the whole replica.
pub const MAX_DEPTH: usize = 100;

impl From<quiddity_core::Asset> for BlobInfo {
    fn from(asset: quiddity_core::Asset) -> Self {
        Self {
            hash: asset.hash,
            mime: asset.mime,
            size: asset.size,
            name: asset.name,
        }
    }
}

/// A file in the graph and where it came from, for saying what isn't here.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileItem {
    /// The block that is the file.
    pub block: String,
    /// The entity it is in.
    pub entity: EntityRef,
    pub blob: BlobInfo,
    /// The device it was added on, if the graph lists it: the likeliest to have
    /// it.
    pub device: Option<DeviceInfo>,
}

/// Which of a block's children [`View::block_shown`] includes.
#[derive(Debug, Clone, Copy)]
enum Shown<'a> {
    /// All of them, all the way down.
    Whole,
    /// A way to the blocks in `found`: for a block in `ways`, only the
    /// children that are in `found` or in `ways`. Any other block is whole.
    Path {
        found: &'a BTreeSet<BlockId>,
        ways: &'a BTreeSet<BlockId>,
    },
}

/// The blocks of one entity that mention another.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    pub source: EntityRef,
    /// The day the source is of, as `YYYY-MM-DD`: a journal's own, or the one
    /// day a `##date-for` property gives it. References with a day come
    /// first, latest first.
    pub date: Option<String>,
    /// Each with its children, for context, under the ancestors that lead to
    /// it (but not their other children), in the order they are written.
    pub blocks: Vec<Block>,
    /// As [`Entity::links`], for the links in these blocks.
    pub links: BTreeMap<String, ResolvedLink>,
}

/// One entity that has a property, with the values it has it with.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Use {
    pub entity: EntityRef,
    /// Each instance's value as written, in order. An instance with none
    /// (a tag, say) is an empty string.
    pub values: Vec<String>,
}

/// The links a property's value makes: those written in brackets, and for a
/// reference the names written without, and for a date the journal of its
/// day, as [`typed_property_value`] reads them. Each item of a union is read
/// as the first member that reads it.
fn value_links(index: &Index, key: &str, value: &Value) -> Vec<Link> {
    let schema = index.schema(key);
    schema
        .items(value)
        .into_iter()
        .filter_map(|item| match (schema.member(&item), item) {
            (_, Value::Link(link)) => Some(link),
            (Some(ValueType::Ref), Value::Text(name)) => Some(Link {
                name,
                qualifiers: Vec::new(),
            }),
            (Some(ValueType::Date | ValueType::Anniversary), item) => day_journal(index, &item)
                .map(|(day, _)| Link {
                    name: day,
                    qualifiers: Vec::new(),
                }),
            _ => None,
        })
        .collect()
}

impl View {
    pub(crate) fn entity_id(&self, id: &str) -> Result<BlockId> {
        let bad = || Error::NotAnEntity(id.to_owned());
        let id: BlockId = id.parse().map_err(|_| bad())?;
        if !self.graph.contains(id) || self.graph.parent(id).is_some() || self.graph.is_trashed(id)
        {
            return Err(bad());
        }
        Ok(self.index()?.canonical(id))
    }

    pub(crate) fn entity_ref(&self, id: BlockId) -> Result<EntityRef> {
        Ok(EntityRef {
            id: id.to_string(),
            title: self.graph.entity_name(id)?,
        })
    }

    /// Entities that are not merged into another, by name, and the names that
    /// are linked to and have none, which are entities in all but being
    /// written (a virtual entity).
    pub fn entities(&self) -> Result<Vec<EntityRef>> {
        let mut refs: Vec<_> = {
            let index = self.index()?;
            index
                .entities()
                .map(|e| EntityRef {
                    id: e.id.to_string(),
                    title: e.name.clone(),
                })
                .collect()
        };
        refs.extend(self.virtuals()?.into_iter().map(|v| EntityRef {
            id: v.id,
            title: v.title,
        }));
        Ok(self
            .title_keys
            .borrow_mut()
            .sort(refs, |e| &e.title, |e| &e.id))
    }

    /// What outside `ids` depends on them. Links between them don't count.
    pub fn dependents(&self, ids: &[String]) -> Result<Dependents> {
        let index = self.index()?;
        let ids = self.deletable(ids)?;
        let outside = |entity: BlockId| !ids.contains(&index.canonical(entity));
        let mut links = BTreeSet::new();
        for link in ids.iter().flat_map(|&id| index.backlinks(id)) {
            if index.entity_of(link.source).is_some_and(outside)
                && (!link.ambiguous || self.links_only_to(&index, link.source, &ids)?)
            {
                links.insert(link.source);
            }
        }
        let properties = index
            .entities()
            .filter(|entity| {
                outside(entity.id)
                    && entity.properties.iter().any(|p| {
                        p.style == PropertyStyle::Line
                            && index
                                .property_entity(&p.key)
                                .is_some_and(|property| ids.contains(&property))
                    })
            })
            .count();
        Ok(Dependents {
            entities: ids.len(),
            links: links.len(),
            properties,
        })
    }

    /// What is in the trash, the latest deleted first.
    pub fn trash(&self) -> Result<Vec<TrashItem>> {
        Ok(self
            .graph
            .trashed()?
            .into_iter()
            .map(|item| TrashItem {
                id: item.entity.to_string(),
                title: item.name,
                deleted: item.at.map(Timestamp::as_second),
                changed: item.changed,
                rescued: item.origin == quiddity_core::Origin::Rescued,
            })
            .collect())
    }

    /// The files in the graph, in document order. One that is in several blocks
    /// is listed for each.
    pub fn files(&self) -> Result<Vec<FileItem>> {
        let index = self.index()?;
        let devices = self.devices();
        index
            .assets()
            .filter_map(|(block, asset)| Some((block, index.entity_of(block)?, asset)))
            .map(|(block, entity, asset)| {
                let device = self.graph.device_of(block.node());
                Ok(FileItem {
                    block: block.to_string(),
                    entity: self.entity_ref(index.canonical(entity))?,
                    blob: asset.into(),
                    device: device.and_then(|id| devices.iter().find(|d| d.id == id).cloned()),
                })
            })
            .collect()
    }

    /// Every entity with what is needed to choose between them, in the order
    /// of [`View::entities`].
    pub fn summaries(&self) -> Result<Vec<Summary>> {
        self.refresh_activity()?;
        let activity = self.activity.borrow();
        let mut modified: BTreeMap<BlockId, Timestamp> = BTreeMap::new();
        let mut words: BTreeMap<BlockId, usize> = BTreeMap::new();
        let mut tags: BTreeMap<BlockId, BTreeSet<String>> = BTreeMap::new();
        let index = self.index()?;
        let corpus = self.corpus()?;
        let mut facts = self.facts.borrow_mut();
        let Facts {
            text: texts,
            placed,
        } = &mut *facts;
        let placed = placed.get_or_insert_with(|| {
            self.count(|w| w.placements_read += 1);
            corpus
                .iter()
                .filter_map(|b| Some((b.id, self.graph.placed_at(b.id)?)))
                .collect()
        });
        let mut current = None;
        for scanned in corpus.iter() {
            let block = scanned.id;
            if scanned.parent.is_none() {
                current = Some(index.canonical(block));
                // The tags of its properties block, in either form.
                if let (Some(entity), Some(info)) = (current, index.entity(block)) {
                    tags.entry(entity).or_default().extend(
                        info.properties
                            .iter()
                            .filter(|p| p.style == PropertyStyle::Inline && p.value.is_none())
                            .map(|p| normalise_name(&p.key)),
                    );
                }
            }
            let Some(entity) = current else {
                continue;
            };
            let touched = [
                placed.get(&block).copied(),
                activity.edited.get(&block).copied(),
            ];
            if let Some(at) = touched.into_iter().flatten().max() {
                let latest = modified.entry(entity).or_insert(at);
                *latest = (*latest).max(at);
            }
            if scanned.parent.is_none() {
                continue;
            }
            let text = self.text_facts(texts, scanned);
            if text.words > 0 {
                *words.entry(entity).or_default() += text.words;
            }
            if !text.tags.is_empty() {
                tags.entry(entity)
                    .or_default()
                    .extend(text.tags.iter().cloned());
            }
        }
        drop(facts);
        drop(corpus);
        let (named, listed): (Vec<_>, Vec<_>) = self
            .entities()?
            .into_iter()
            .partition(|e| crate::virtual_entity::name_of(&e.id).is_some());
        let rows = listed
            .into_iter()
            .map(|e| Ok((self.entity_id(&e.id)?, e)))
            .collect::<Result<Vec<_>>>()?;
        let mut same_title: BTreeMap<String, Vec<BlockId>> = BTreeMap::new();
        for (id, e) in &rows {
            same_title
                .entry(e.title.to_lowercase())
                .or_default()
                .push(*id);
        }
        let none = BTreeSet::new();
        let tags_of = |id: &BlockId| tags.get(id).unwrap_or(&none);
        // A duplicate that merged into another keeps its own ID in the records.
        let mut commit_dates: BTreeMap<BlockId, (Timestamp, Timestamp)> = BTreeMap::new();
        for (entity, (first, last)) in self.graph.commit_dates() {
            let range = commit_dates
                .entry(index.canonical(entity))
                .or_insert((first, last));
            range.0 = range.0.min(first);
            range.1 = range.1.max(last);
        }
        let mut summaries = Vec::new();
        for (id, e) in &rows {
            // Dates given to an entity are the whole answer. Otherwise the
            // commit records, which outlast compaction, widen what Loro
            // still remembers of the changes.
            let given = self.graph.modified_at(*id);
            let kept = commit_dates.get(id).filter(|_| given.is_none());
            let rivals: Vec<_> = same_title[&e.title.to_lowercase()]
                .iter()
                .filter(|j| *j != id)
                .map(tags_of)
                .collect();
            let incoming = index
                .backlinks(*id)
                .iter()
                .filter(|b| index.entity_of(b.source).map(|e| index.canonical(e)) != Some(*id))
                .count();
            summaries.push(Summary {
                id: e.id.clone(),
                title: e.title.clone(),
                tags: distinguishing(tags_of(id), &rivals),
                words: words.get(id).copied().unwrap_or(0),
                incoming,
                created: self
                    .graph
                    .created_at(*id)
                    .into_iter()
                    .chain(kept.map(|(first, _)| *first))
                    .min()
                    .map(Timestamp::as_second),
                modified: given
                    .or_else(|| {
                        modified
                            .get(id)
                            .copied()
                            .into_iter()
                            .chain(kept.map(|(_, last)| *last))
                            .max()
                    })
                    .map(Timestamp::as_second),
                journal: matches!(
                    index
                        .entity(*id)
                        .and_then(quiddity_core::EntityInfo::identity),
                    Some(Identity::Journal(_))
                ),
            });
        }
        // A name nobody has made is a row like an empty entity's.
        let virtuals: BTreeMap<_, _> = self
            .virtuals()?
            .into_iter()
            .map(|v| (v.id.clone(), v))
            .collect();
        summaries.extend(named.into_iter().filter_map(|e| {
            let v = virtuals.get(&e.id)?;
            Some(Summary {
                id: e.id,
                title: e.title,
                tags: Vec::new(),
                words: 0,
                incoming: v.sources.len(),
                created: None,
                modified: None,
                journal: false,
            })
        }));
        Ok(self
            .title_keys
            .borrow_mut()
            .sort(summaries, |s| &s.title, |s| &s.id))
    }

    /// Every entity, and the links between them, those to a name nobody has
    /// made included. An entity's links to itself are left out.
    pub fn connections(&self) -> Result<Connections> {
        // Each pair, and whether any of its links is written outside a
        // properties block.
        let mut strong: BTreeMap<(String, String), bool> = BTreeMap::new();
        for v in self.virtuals()? {
            let index = self.index()?;
            for &block in &v.sources {
                if let Some(source) = index.entity_of(block).map(|e| index.canonical(e)) {
                    *strong
                        .entry((source.to_string(), v.id.clone()))
                        .or_default() |= !index.is_properties_block(block);
                }
            }
        }
        {
            let index = self.index()?;
            for target in index.entities() {
                for backlink in index.backlinks(target.id) {
                    let Some(source) = index.entity_of(backlink.source).map(|e| index.canonical(e))
                    else {
                        continue;
                    };
                    if source != target.id {
                        *strong
                            .entry((source.to_string(), target.id.to_string()))
                            .or_default() |= !index.is_properties_block(backlink.source);
                    }
                }
            }
        }
        let mut edges: BTreeSet<Edge> = strong
            .iter()
            .map(|((source, target), &written)| Edge {
                source: source.clone(),
                target: target.clone(),
                weak: false,
                written,
            })
            .collect();
        self.add_weak_edges(&strong, &mut edges)?;
        let journals: BTreeSet<String> = {
            let index = self.index()?;
            index
                .entities()
                .filter(|e| matches!(e.identity(), Some(Identity::Journal(_))))
                .map(|e| e.id.to_string())
                .collect()
        };
        let written = self.written()?;
        // A name nobody has made isn't in the index: it isn't a journal, and
        // it is empty.
        let nodes = self
            .entities()?
            .into_iter()
            .map(|EntityRef { id, title }| Node {
                journal: journals.contains(&id),
                empty: !written.contains(&id),
                id,
                title,
            })
            .collect();
        Ok(Connections {
            nodes,
            edges: edges.into_iter().collect(),
        })
    }

    /// Who has the property that the entity `id` defines, grouped by entity
    /// and ordered by title: the property's own page lists these where an
    /// ordinary entity lists its references. Empty for an entity that defines
    /// no property. A property key nobody has made an entity for has a virtual
    /// one, and its page lists its uses the same way.
    pub fn uses(&self, id: &str) -> Result<Vec<Use>> {
        let found: Vec<(BlockId, Vec<String>)> = {
            let named = self.named(id)?;
            let definition = match &named {
                Some(Named::Virtual(_)) => None,
                Some(Named::Real(entity)) => Some(*entity),
                None => Some(self.entity_id(id)?),
            };
            let index = self.index()?;
            let key = match (&named, definition) {
                (_, Some(definition)) => {
                    if !index.defines_property(definition) {
                        return Ok(Vec::new());
                    }
                    normalise_name(index.entity(definition).map_or("", |e| e.name.as_str()))
                }
                (Some(Named::Virtual(v)), None) => normalise_name(&v.title),
                (_, None) => return Ok(Vec::new()),
            };
            index
                .entities()
                .filter(|e| index.canonical(e.id) == e.id)
                .filter_map(|e| {
                    let values: Vec<String> = e
                        .properties
                        .iter()
                        .filter(|p| normalise_name(&p.key) == key)
                        .map(|p| p.value.as_ref().map_or_else(String::new, format_value))
                        .collect();
                    (!values.is_empty()).then_some((e.id, values))
                })
                .collect()
        };
        let mut uses = Vec::new();
        for (entity, values) in found {
            uses.push(Use {
                entity: self.entity_ref(entity)?,
                values,
            });
        }
        uses.sort_by_cached_key(|u| (natural_key(&u.entity.title), u.entity.id.clone()));
        Ok(uses)
    }

    /// Adds the weak edges: for each property with a value, one from the
    /// entity that has it, and one from each entity it links to, to the entity
    /// that defines the property, or its virtual one if nobody does. A pair already joined by
    /// a strong edge, in either direction, gets none.
    fn add_weak_edges(
        &self,
        strong: &BTreeMap<(String, String), bool>,
        edges: &mut BTreeSet<Edge>,
    ) -> Result<()> {
        let index = self.index()?;
        let mut weak = BTreeSet::new();
        for entity in index.entities() {
            let owner = index.canonical(entity.id);
            if owner != entity.id {
                continue;
            }
            for property in &entity.properties {
                let Some(value) = &property.value else {
                    continue;
                };
                // The entity that defines the key, or the virtual one a key
                // nobody has made an entity for stands in with.
                let definition = match index.property_entity(&property.key) {
                    Some(id) => index.canonical(id).to_string(),
                    None if !index.undefined_key(&property.key).is_empty() => {
                        crate::virtual_entity::id_of(&property.key)
                    }
                    None => continue,
                };
                let mut ends = vec![owner.to_string()];
                for link in &value_links(&index, &property.key, value) {
                    if let Resolution::Unique(id) = index.resolve(link) {
                        ends.push(index.canonical(id).to_string());
                    }
                }
                for end in ends.into_iter().filter(|end| *end != definition) {
                    weak.insert((end, definition.clone()));
                }
            }
        }
        for (source, target) in weak {
            let joined = |a: &str, b: &str| strong.contains_key(&(a.to_owned(), b.to_owned()));
            if !joined(&source, &target) && !joined(&target, &source) {
                edges.insert(Edge {
                    source,
                    target,
                    weak: true,
                    written: false,
                });
            }
        }
        Ok(())
    }

    /// The devices the graph lists, most recently seen first. They are sync
    /// metadata, not entities: the graph keeps them beside the blocks.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let mut devices = self.graph.devices();
        devices.sort_by(|a, b| b.seen.cmp(&a.seen).then_with(|| a.id.cmp(&b.id)));
        devices
            .into_iter()
            .map(|d| DeviceInfo {
                id: d.id,
                seen: d.seen.to_string(),
                name: d.name,
            })
            .collect()
    }

    /// Lists the device `id` as one that has stored nothing yet, seen at
    /// `seen`, unless it is listed already, even if it had been removed. It is what a device does for a
    /// newcomer it lets in; the UI's test backend uses it to play that.
    pub fn list_device(&self, id: &str, seen: Timestamp) -> Result<()> {
        self.structural();
        Ok(self.graph.admit_device(id, seen)?)
    }

    /// Names the listed device `id`, or clears its name if `name` is blank.
    /// False if no such device is listed. The index doesn't read devices, so
    /// nothing is marked stale.
    pub fn name_device(&self, id: &str, name: &str) -> Result<bool> {
        self.structural();
        Ok(self.graph.name_device(id, name)?)
    }

    /// Takes the device `id` out of the list, so that it no longer holds back
    /// compaction or, once the others have the edit, connects, until somebody
    /// lets it in again. False if it wasn't listed.
    pub fn remove_device(&self, id: &str) -> Result<bool> {
        self.structural();
        Ok(self.graph.remove_device(id)?)
    }

    /// Entities whose `favourite` property is true.
    pub fn favourites(&self) -> Result<Vec<EntityRef>> {
        let index = self.index()?;
        let schema = index.schema("favourite");
        let mut favourites = Vec::new();
        for entity in index.entities() {
            let favourite = entity
                .values("favourite")
                .any(|v| matches!(coerce(v, &schema), Ok(Typed::Boolean(true))));
            if favourite && index.canonical(entity.id) == entity.id {
                favourites.push(self.entity_ref(entity.id)?);
            }
        }
        favourites.sort_by_cached_key(|e| (natural_key(&e.title), e.id.clone()));
        Ok(favourites)
    }

    /// Where the UI opens, as the graph's settings say. A link that finds no
    /// entity, or several, opens the journals instead: there is nowhere
    /// better to go, and the journals are always there.
    pub fn start(&self) -> Result<Start> {
        Ok(match self.graph.settings().home.unwrap_or(Home::Journals) {
            Home::Journals => Start::Journals,
            Home::All => Start::All,
            Home::Graph => Start::Graph,
            Home::Entity(link) => {
                let index = self.index()?;
                match index.resolve(&link) {
                    Resolution::Unique(id) => Start::Entity {
                        id: index.canonical(id).to_string(),
                    },
                    _ => Start::Journals,
                }
            }
        })
    }

    /// What `scanned`'s text says, read once and remembered until it may
    /// have changed.
    fn text_facts<'a>(
        &self,
        texts: &'a mut HashMap<BlockId, TextFacts>,
        scanned: &Scanned,
    ) -> &'a TextFacts {
        texts.entry(scanned.id).or_insert_with(|| {
            self.count(|w| w.blocks_summed += 1);
            TextFacts {
                words: if is_properties_block(&scanned.text) {
                    0
                } else {
                    scanned.text.split_whitespace().count()
                },
                tags: tags_in(&scanned.text),
            }
        })
    }

    /// The entities with a block of words that isn't a properties block.
    fn written(&self) -> Result<BTreeSet<String>> {
        let index = self.index()?;
        let corpus = self.corpus()?;
        let mut facts = self.facts.borrow_mut();
        let mut current = None;
        let mut written = BTreeSet::new();
        for scanned in corpus.iter() {
            if scanned.parent.is_none() {
                current = Some(index.canonical(scanned.id));
            } else if let Some(entity) = current
                && self.text_facts(&mut facts.text, scanned).words > 0
            {
                written.insert(entity.to_string());
            }
        }
        Ok(written)
    }

    /// Journal pages from `today` back, newest first. A day to come isn't
    /// listed, since it is only there to be linked to, and nor is an earlier
    /// day with nothing written in it: today's is always there, to write in.
    pub fn journals(&self, today: Date) -> Result<Vec<EntityRef>> {
        let written = self.written()?;
        let index = self.index()?;
        let mut days: Vec<_> = index
            .entities()
            .filter_map(|e| match e.identity() {
                Some(Identity::Journal(date))
                    if date <= today && (date == today || written.contains(&e.id.to_string())) =>
                {
                    Some((date, e))
                }
                _ => None,
            })
            .collect();
        days.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
        Ok(days
            .into_iter()
            .map(|(_, e)| EntityRef {
                id: e.id.to_string(),
                title: e.name.clone(),
            })
            .collect())
    }

    /// The days that have a journal with something written in it, as
    /// `YYYY-MM-DD`, oldest first: past or to come, since a day that has been
    /// written to is worth finding wherever it falls. A journal with nothing
    /// in it, or a day with none, is left out.
    pub fn journal_days(&self) -> Result<Vec<String>> {
        let written = self.written()?;
        let index = self.index()?;
        let mut days: Vec<Date> = index
            .entities()
            .filter_map(|e| match e.identity() {
                Some(Identity::Journal(date)) if written.contains(&e.id.to_string()) => Some(date),
                _ => None,
            })
            .collect();
        days.sort();
        days.dedup();
        Ok(days.into_iter().map(|d| d.to_string()).collect())
    }

    /// The day `id` is the journal of, if it is one: a journal, or a name that
    /// is a day and has no page yet, which writing to makes a journal. An ID
    /// that is no entity's is of no day, rather than an error: the UI asks
    /// about whatever page is open, which can be one that has just gone.
    pub fn journal_day(&self, id: &str) -> Result<Option<String>> {
        let entity = match self.named(id) {
            Ok(Some(Named::Virtual(v))) => {
                return Ok(crate::virtual_entity::day_of(&v.title).map(|d| d.to_string()));
            }
            Ok(Some(Named::Real(entity))) => entity,
            Ok(None) => match self.entity_id(id) {
                Ok(entity) => entity,
                Err(_) => return Ok(None),
            },
            Err(_) => return Ok(None),
        };
        let index = self.index()?;
        Ok(index
            .entity(index.canonical(entity))
            .and_then(quiddity_core::EntityInfo::identity)
            .map(|Identity::Journal(day)| day.to_string()))
    }

    /// The journal page for `day`, created if there isn't one: today's, when
    /// the app opens, or any other that someone asks for.
    pub fn ensure_journal(&self, day: Date) -> Result<EntityRef> {
        let existing = self.index()?.journal(day);
        let id = if let Some(id) = existing {
            id
        } else {
            let id = ensure_journal(&self.graph, &*self.index()?, day)?;
            self.graph.commit();
            self.changed();
            id
        };
        let id = self.index()?.canonical(id);
        self.entity_ref(id)
    }

    pub fn entity(&self, id: &str) -> Result<Entity> {
        match self.named(id)? {
            Some(Named::Real(entity)) => return self.entity(&entity.to_string()),
            Some(Named::Virtual(v)) => {
                return Ok(Entity {
                    id: v.id,
                    // A day is a journal when it is written to.
                    renamable: crate::virtual_entity::day_of(&v.title).is_none(),
                    title: v.title,
                    blocks: Vec::new(),
                    links: BTreeMap::new(),
                    inherited: Vec::new(),
                    inverses: Vec::new(),
                    flags: Vec::new(),
                });
            }
            None => {}
        }
        let id = self.entity_id(id)?;
        let mut links = BTreeMap::new();
        let blocks = self
            .graph
            .children(id)
            .into_iter()
            .map(|child| self.block_shown(child, &mut links, Shown::Whole, MAX_DEPTH))
            .collect::<Result<_>>()?;
        let mut blocks: Vec<Block> = blocks;
        let renamable = self
            .index()?
            .entity(id)
            .is_some_and(|e| e.identity().is_none());
        let props_block = self.graph.properties_block(id)?.map(|b| b.to_string());
        let chips = blocks
            .first_mut()
            .filter(|b| Some(&b.id) == props_block.as_ref())
            .map(|b| &mut b.properties);
        let flags = self.flag(id, chips)?;
        let inherited = self.inherited(id, &mut links)?;
        let inverses = self.inverses(id)?;
        Ok(Entity {
            id: id.to_string(),
            title: self.graph.entity_name(id)?,
            renamable,
            blocks,
            links,
            inherited,
            inverses,
            flags,
        })
    }

    /// A block and what is under it, with only the children that `shown` lets
    /// through, and `levels` of blocks at most, this one's included.
    fn block_shown(
        &self,
        id: BlockId,
        links: &mut BTreeMap<String, ResolvedLink>,
        shown: Shown<'_>,
        levels: usize,
    ) -> Result<Block> {
        let text = self.graph.text(id)?;
        // A properties block is its entity's first child, if it starts like
        // one; only its property, tag and `##` lines are read.
        let is_first_child = self.graph.parent(id).is_some_and(|p| {
            self.graph.parent(p).is_none() && self.graph.children(p).first() == Some(&id)
        });
        let props_block = if is_first_child {
            parse_properties_block(&text)
        } else {
            None
        };
        let here = props_block.is_some();
        let blob = quiddity_core::Asset::in_block(&text);
        let parsed = match props_block {
            Some(found) => found.block,
            None => parse_block(&text),
        };
        let index = self.index()?;
        for link in &parsed.links {
            add_link(&index, link, links);
        }
        for p in &parsed.properties {
            if let Some(value) = &p.value {
                add_ref_links(&index, &p.key, value, links);
            }
        }
        let mut properties: Vec<Property> = parsed
            .properties
            .iter()
            .map(|p| {
                let mut chip = property(&text, p, &index);
                // A property says something about an entity, so it goes in the
                // entity's properties block.
                if !here && p.style == PropertyStyle::Line {
                    chip.flags
                        .push("Has no effect outside an entity's properties block".into());
                }
                chip
            })
            .collect();
        if !parsed.meta.is_empty() {
            properties.extend(parsed.meta.iter().map(|m| {
                let mut chip = meta_property(&text, m);
                // `##id` and `##blob` belong to the block they are in, so they
                // go anywhere, and a blob's line goes first.
                if quiddity_core::ref_id::is_id(m) {
                    match &m.parameter {
                        None => chip.flags.push("Needs an ID: ##id(abc)".into()),
                        Some(own) => {
                            let same = index.blocks_with_ref_id(own);
                            if same.len() > 1 && same.contains(&id) {
                                chip.flags.push(format!(
                                    "Another block has this ID, and (({own})) means the first"
                                ));
                            }
                        }
                    }
                } else if normalise_name(&m.key) == quiddity_core::BLOB_KEY {
                    if text[..m.span.start].contains('\n') {
                        chip.flags
                            .push("A blob's line has to be the first line of its block".into());
                    } else if let Some(Err(e)) = &blob {
                        chip.flags.push(e.to_string());
                    }
                } else if !here {
                    chip.flags
                        .push("Has no effect outside a property's properties block".into());
                }
                chip
            }));
            properties.sort_by_key(|p| p.start);
        }
        drop(index);
        let (partial, wanted) = match shown {
            Shown::Path { found, ways } if ways.contains(&id) => (true, Some((found, ways))),
            Shown::Path { .. } | Shown::Whole => (false, None),
        };
        let mut children = self.graph.children(id);
        children.retain(|child| {
            wanted.is_none_or(|(found, ways)| found.contains(child) || ways.contains(child))
        });
        let below = levels - 1;
        let cut = below == 0 && !children.is_empty();
        if cut {
            children.clear();
        }
        let children = children
            .into_iter()
            .map(|child| self.block_shown(child, links, shown, below))
            .collect::<Result<_>>()?;
        let blob = blob.and_then(std::result::Result::ok).map(BlobInfo::from);
        Ok(Block {
            id: id.to_string(),
            text,
            properties,
            blob,
            properties_block: here,
            partial,
            cut,
            children,
        })
    }

    /// Blocks that link to the entity, by the entity they are in.
    pub fn references(&self, id: &str) -> Result<Vec<Reference>> {
        match self.named(id)? {
            Some(Named::Real(entity)) => return self.references(&entity.to_string()),
            Some(Named::Virtual(v)) => return self.grouped(None, View::sources_of(&v)),
            None => {}
        }
        let target = self.entity_id(id)?;
        let sources = self
            .index()?
            .backlinks(target)
            .iter()
            .map(|b| b.source)
            .collect();
        self.grouped(Some(target), sources)
    }

    /// Blocks that mention the entity's name or an alias in plain text,
    /// without linking to it.
    pub fn unlinked_references(&self, id: &str) -> Result<Vec<Reference>> {
        match self.named(id)? {
            Some(Named::Real(entity)) => return self.unlinked_references(&entity.to_string()),
            Some(Named::Virtual(v)) => {
                return self.unlinked(
                    vec![v.title.trim().to_lowercase()],
                    View::sources_of(&v),
                    None,
                );
            }
            None => {}
        }
        let target = self.entity_id(id)?;
        let (names, linked) = {
            let index = self.index()?;
            let Some(info) = index.entity(target) else {
                return Ok(Vec::new());
            };
            if matches!(info.identity(), Some(Identity::Journal(_))) {
                return Ok(Vec::new());
            }
            let names: Vec<String> = std::iter::once(info.name.clone())
                .chain(
                    info.values("alias")
                        .flat_map(|v| match v {
                            Value::List(items) => items.iter().collect(),
                            v => vec![v],
                        })
                        .filter_map(|v| match v {
                            Value::Text(s) => Some(s.clone()),
                            Value::Link(link) => Some(link.name.clone()),
                            _ => None,
                        }),
                )
                .map(|n| n.trim().to_lowercase())
                .filter(|n| !n.is_empty())
                .collect();
            let linked: BTreeSet<_> = index.backlinks(target).iter().map(|b| b.source).collect();
            (names, linked)
        };
        self.unlinked(names, linked, Some(target))
    }

    /// Blocks that have one of `names`, lower-cased, as a word of their prose
    /// and are not in `linked`, grouped as references are.
    fn unlinked(
        &self,
        names: Vec<String>,
        linked: BTreeSet<BlockId>,
        target: Option<BlockId>,
    ) -> Result<Vec<Reference>> {
        let mut found = BTreeSet::new();
        {
            // The corpus has every block's text already: asking Loro for
            // each of them costs several times what reading them does.
            let corpus = self.corpus()?;
            for scanned in corpus.iter() {
                // Entity names aren't prose, and property values are structured.
                if scanned.parent.is_none()
                    || linked.contains(&scanned.id)
                    || is_properties_block(&scanned.text)
                {
                    continue;
                }
                let prose = without_links(&scanned.text).to_lowercase();
                if names.iter().any(|n| contains_word(&prose, n)) {
                    found.insert(scanned.id);
                }
            }
        }
        self.grouped(target, found)
    }

    /// Groups blocks by entity, leaving out the target's own and any block
    /// already shown inside another. A target that is nobody's has none.
    fn grouped(
        &self,
        target: Option<BlockId>,
        blocks: BTreeSet<BlockId>,
    ) -> Result<Vec<Reference>> {
        let mut by_entity: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
        for &block in &blocks {
            let root = self.graph.entity_of(block);
            let entity = self.index()?.canonical(root);
            let nested = std::iter::successors(self.graph.parent(block), |&p| self.graph.parent(p))
                .any(|ancestor| blocks.contains(&ancestor));
            if Some(entity) != target && block != root && !nested {
                by_entity.entry(entity).or_default().insert(block);
            }
        }
        let mut groups = Vec::new();
        for (entity, found) in by_entity {
            // The blocks between each one found and its entity, so that it is
            // seen in place. Their other children are left out.
            let ways: BTreeSet<BlockId> = found
                .iter()
                .flat_map(|&b| {
                    std::iter::successors(self.graph.parent(b), |&p| self.graph.parent(p))
                })
                .filter(|&p| self.graph.parent(p).is_some())
                .collect();
            let roots: BTreeSet<BlockId> = found.iter().map(|&b| self.graph.entity_of(b)).collect();
            let shown = Shown::Path {
                found: &found,
                ways: &ways,
            };
            let mut links = BTreeMap::new();
            let blocks = roots
                .into_iter()
                .flat_map(|root| self.graph.children(root))
                .filter(|child| found.contains(child) || ways.contains(child))
                .map(|b| self.block_shown(b, &mut links, shown, MAX_DEPTH))
                .collect::<Result<_>>()?;
            let date = self.index()?.effective_date(entity);
            let source = self.entity_ref(entity)?;
            groups.push((
                date,
                Reference {
                    source,
                    date: date.map(|d| d.to_string()),
                    blocks,
                    links,
                },
            ));
        }
        // Those with a day first, latest first, then the rest by name.
        groups.sort_by_cached_key(|(date, g)| {
            (
                date.is_none(),
                std::cmp::Reverse(*date),
                natural_key(&g.source.title),
                g.source.id.clone(),
            )
        });
        Ok(groups.into_iter().map(|(_, g)| g).collect())
    }
}

/// `text` with `[[links]]` and `((block refs))` blanked out, so a name inside
/// one doesn't count as a plain mention.
pub(crate) fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let skipped = ["[[", "(("].iter().find_map(|open| {
            let close = if *open == "[[" { "]]" } else { "))" };
            let inner = rest.strip_prefix(open)?;
            inner.find(close).map(|end| &inner[end + 2..])
        });
        if let Some(after) = skipped {
            out.push(' ');
            rest = after;
        } else {
            let c = rest.chars().next().expect("rest is not empty");
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Whether `name` occurs in `text` as whole words.
pub(crate) fn contains_word(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// The tags written in a block's text, as `#tag`. A tag in a properties block's
/// `##tag` line is read from the index instead, which knows which block that
/// is.
fn tags_in(text: &str) -> Vec<String> {
    parse_block(text)
        .properties
        .iter()
        .filter(|p| p.style == PropertyStyle::Inline)
        .map(|p| normalise_name(&p.key))
        .collect()
}

/// Some of `own` that tell it from every one of `rivals`: each rival lacks at
/// least one of them. Greedy, taking the tag that rules out most rivals first
/// (ties to the alphabetically first). If a rival has all of `own`, nothing
/// can tell them apart, and it is left out of the reckoning.
pub(crate) fn distinguishing(own: &BTreeSet<String>, rivals: &[&BTreeSet<String>]) -> Vec<String> {
    let mut remaining: Vec<_> = rivals.to_vec();
    let mut chosen = Vec::new();
    while !remaining.is_empty() {
        let best = own
            .iter()
            .filter(|t| !chosen.contains(*t))
            .map(|t| (remaining.iter().filter(|r| !r.contains(t)).count(), t))
            .filter(|(n, _)| *n > 0)
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(a.1)));
        let Some((_, tag)) = best else { break };
        remaining.retain(|r| r.contains(tag));
        chosen.push(tag.clone());
    }
    chosen.sort();
    chosen
}

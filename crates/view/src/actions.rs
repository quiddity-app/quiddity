//! What the editor's actions menu offers for the text at the caret: other
//! ways to write the link it is in, and the properties a properties block
//! probably lacks.
//!
//! Like completion, these come from what the graph holds, so they follow its
//! habits, and are read from the index.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use quiddity_core::syntax::{
    Link, PropertyStyle, format_property_line, natural_key, normalise_name, parse_properties_block,
    parse_property_line,
};
use quiddity_core::{Resolution, canonical_value};
use serde::Serialize;

use crate::links::parse_link_key;
use crate::query::{EntityRef, link_key, link_qualifiers};
use crate::rank;
use crate::search::{
    HitProperty, MAX_OPTIONS, picked_keys, plain, properties_of, qualifier_options,
};
use crate::{Result, View};

/// One way of writing a link to an entity a link reaches.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkChoice {
    pub entity: EntityRef,
    /// The name the link is written with: the entity's title or one alias.
    pub name: String,
    /// Whether `name` is an alias, not the title.
    pub alias: bool,
    /// Whether `name` is the name the link already has, so that the choice
    /// only adds (or changes) qualifiers.
    pub written: bool,
    /// The `#key(value)` qualifiers that make the link reach this entity and
    /// no other that shares the name. Empty when it needs none.
    pub qualifiers: String,
    /// What to write between the brackets: `name`, escaped, and `qualifiers`.
    pub link: String,
    /// What picking this says of how the person tells pages apart: the keys of
    /// its qualifiers, as names are compared, or none where this is the only
    /// way to qualify the name.
    pub keys: Vec<String>,
    /// The entity's properties, which tell it from others of the same name.
    pub properties: Vec<HitProperty>,
}

/// The names an entity could take from the `alias` line a caret is on.
#[derive(Debug, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AliasChoices {
    /// The entity the properties block belongs to; empty if the caret is on no
    /// alias line.
    pub entity: String,
    /// The aliases on that line that are not the entity's title, as names.
    pub names: Vec<String>,
}

/// A property key a properties block might want.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KeySuggestion {
    /// As the first entity to use it wrote it.
    pub key: String,
    /// How many entities write it.
    pub uses: usize,
    /// The start of a line that adds it, `key::`, with the key bracketed if
    /// a bare line couldn't hold it (`[[x:y]]::`).
    pub line: String,
}

/// What an entity counts for when working out what a block is likely to be
/// missing: everything counts a little, so a block with no properties is
/// offered the keys most used, and an entity sharing a key counts for more
/// than one that doesn't, and sharing the key's value for most.
const BASE: usize = 1;
const SAME_KEY: usize = 10;
const SAME_VALUE: usize = 20;

impl View {
    /// Every way of writing the link `key` (the text between its brackets,
    /// as [`View::follow_link`] has it) so that it reaches one of the
    /// entities it reaches now: for each, its title and its aliases, each
    /// with the qualifiers needed to tell it from other entities of that
    /// name. Entities are in a stable order, the title first. Nothing for a
    /// link that goes nowhere.
    pub fn link_choices(&self, key: &str) -> Result<Vec<LinkChoice>> {
        let link = parse_link_key(key)?;
        let index = self.index()?;
        let picked = self.picked.borrow();
        let ids = match index.resolve(&link) {
            Resolution::Unique(id) => vec![id],
            Resolution::Ambiguous(ids) => ids,
            Resolution::Missing => return Ok(Vec::new()),
        };
        let own = normalise_name(&link.name);
        let mut out = Vec::new();
        let mut done = Vec::new();
        for id in ids {
            let id = index.canonical(id);
            if done.contains(&id) {
                continue;
            }
            done.push(id);
            let Some(info) = index.entity(id) else {
                continue;
            };
            let entity = EntityRef {
                id: id.to_string(),
                title: info.name.clone(),
            };
            let properties = properties_of(&index, id);
            let mut names = vec![(info.name.clone(), false)];
            names.extend(info.aliases().into_iter().map(|a| (plain(a), true)));
            let mut seen = Vec::new();
            for (name, alias) in names {
                let normal = normalise_name(&name);
                if normal.is_empty() || seen.contains(&normal) {
                    continue;
                }
                seen.push(normal.clone());
                // One line, as a link is: an alias may be written with a
                // line break in it, which names the same entity as a space.
                let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
                // Each key that tells it apart is a choice, the likeliest
                // first, and a name no other entity shares has the one.
                let mut ways = qualifier_options(&index, &picked, id, &name, MAX_OPTIONS);
                if ways.is_empty() {
                    ways.push(Vec::new());
                }
                let count = ways.len();
                for qualifiers in ways {
                    let keys = picked_keys(&qualifiers, count);
                    let made = Link {
                        qualifiers,
                        name: name.clone(),
                    };
                    // Qualifiers are worked out from what entities write, and
                    // a link also matches what they inherit, so check that the
                    // link reaches this entity and no other before offering
                    // it. None is offered where nothing tells the entities
                    // apart.
                    match index.resolve(&made) {
                        Resolution::Unique(found) if index.canonical(found) == id => {}
                        _ => continue,
                    }
                    out.push(LinkChoice {
                        entity: entity.clone(),
                        alias,
                        written: normal == own,
                        qualifiers: link_qualifiers(&made),
                        link: link_key(&made),
                        keys,
                        properties: properties.clone(),
                        name: name.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// The aliases on the `alias::` line at `pos` (a UTF-16 offset into the
    /// text of properties block `block`), which renaming the entity could
    /// take as its title. None where the caret is on no such line.
    pub fn alias_choices(&self, block: &str, pos: usize) -> Result<AliasChoices> {
        let block = self.block_id(block)?;
        let index = self.index()?;
        let (Some(owner), true) = (index.entity_of(block), index.is_properties_block(block)) else {
            return Ok(AliasChoices::default());
        };
        // A journal or property entity is identified by its date or name.
        if index.entity(owner).is_none_or(|e| e.identity().is_some()) {
            return Ok(AliasChoices::default());
        }
        let text = self.graph.text(block)?;
        let Some(parsed) = parse_properties_block(&text) else {
            return Ok(AliasChoices::default());
        };
        let utf16 = |byte: usize| text[..byte].encode_utf16().count();
        let on_line = parsed.block.properties.iter().find(|p| {
            p.style == PropertyStyle::Line
                && normalise_name(&p.key) == "alias"
                && (utf16(p.span.start)..=utf16(p.span.end)).contains(&pos)
        });
        let Some(value) = on_line.and_then(|p| p.value.as_ref()) else {
            return Ok(AliasChoices::default());
        };
        let title = index
            .entity(owner)
            .map(|e| normalise_name(&e.name))
            .unwrap_or_default();
        let items = match value {
            quiddity_core::syntax::Value::List(items) => items.iter().collect(),
            single => vec![single],
        };
        let mut seen = vec![title];
        let mut names = Vec::new();
        for name in items.into_iter().filter(|v| names_an_entity(v)).map(plain) {
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let key = normalise_name(&name);
            if !key.is_empty() && !seen.contains(&key) {
                seen.push(key);
                names.push(name);
            }
        }
        Ok(AliasChoices {
            entity: index.canonical(owner).to_string(),
            names,
        })
    }

    /// The names an entity answers to besides its title, one each, in the
    /// order they are written.
    pub fn alias_names(&self, entity: &str) -> Result<Vec<String>> {
        // A page nobody has written yet has no aliases; one that has since
        // been written does. Neither makes anything.
        let entity = match self.named(entity)? {
            Some(crate::virtual_entity::Named::Virtual(_)) => return Ok(Vec::new()),
            Some(crate::virtual_entity::Named::Real(real)) => real,
            None => self.entity_id(entity)?,
        };
        let index = self.index()?;
        let Some(info) = index.entity(entity) else {
            return Ok(Vec::new());
        };
        let mut seen = vec![normalise_name(&info.name)];
        if info.identity().is_some() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for name in info
            .aliases()
            .into_iter()
            .filter(|v| names_an_entity(v))
            .map(plain)
        {
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let key = normalise_name(&name);
            if !key.is_empty() && !seen.contains(&key) {
                seen.push(key);
                names.push(name);
            }
        }
        Ok(names)
    }

    /// The property keys the properties block `block` probably lacks, most
    /// likely first and at most `limit`. Each other entity votes for the keys
    /// it has, as much as it resembles the block: one that has a key the
    /// block has counts for more, and one that has the same value under it
    /// for more again. So a block that says `type:: person` is offered what
    /// people have, and one with nothing yet is offered what everything has.
    /// Nothing for a block that is not an entity's properties block.
    pub fn suggest_properties(&self, block: &str, limit: usize) -> Result<Vec<KeySuggestion>> {
        let block = self.block_id(block)?;
        let index = self.index()?;
        // The empty block that "Add properties" offers is not yet a properties
        // block as far as the index can tell, but it is where one will start.
        let text = self.graph.text(block)?;
        let offered = text.trim().is_empty()
            && index
                .entity_of(block)
                .is_some_and(|owner| self.graph.children(owner).first() == Some(&block));
        if !index.is_properties_block(block) && !offered {
            return Ok(Vec::new());
        }
        if !appending_adds_a_property(&text) {
            return Ok(Vec::new());
        }
        let Some(me) = index.entity_of(block) else {
            return Ok(Vec::new());
        };
        let Some(mine) = index.entity(me) else {
            return Ok(Vec::new());
        };
        // What the block says: each key, with the values it has.
        let mut said: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in mine
            .properties
            .iter()
            .filter(|p| p.style == PropertyStyle::Line)
        {
            let values = said.entry(normalise_name(&p.key)).or_default();
            values.extend(p.value.iter().map(canonical_value));
        }

        // The key as first written, how many entities write it, and how
        // much the entities that do resemble the block.
        let mut keys: BTreeMap<String, (String, usize, usize)> = BTreeMap::new();
        for entity in index.entities() {
            // The block's own entity has every key it says, which are skipped
            // below, so it needs no separate check.
            if index.canonical(entity.id) != entity.id {
                continue;
            }
            let mut theirs: BTreeMap<String, (&str, Vec<String>)> = BTreeMap::new();
            for p in entity
                .properties
                .iter()
                .filter(|p| p.style == PropertyStyle::Line)
            {
                let key = normalise_name(&p.key);
                if key.is_empty() {
                    continue;
                }
                let slot = theirs.entry(key).or_insert((p.key.trim(), Vec::new()));
                slot.1.extend(p.value.iter().map(canonical_value));
            }
            let mut weight = BASE;
            for (key, values) in &said {
                if let Some((_, have)) = theirs.get(key) {
                    weight += SAME_KEY;
                    if values.iter().any(|v| have.contains(v)) {
                        weight += SAME_VALUE;
                    }
                }
            }
            for (key, (written, _)) in theirs {
                if said.contains_key(&key) {
                    continue;
                }
                let slot = keys
                    .entry(key)
                    .or_insert_with(|| (written.to_owned(), 0, 0));
                slot.1 += 1;
                slot.2 += weight;
            }
        }
        let hits: Vec<(usize, KeySuggestion)> = keys
            .into_values()
            .filter_map(|(key, uses, weight)| {
                // The editor would split a key with a line break into lines.
                if key.contains(['\n', '\r']) {
                    return None;
                }
                let line = format_property_line(&key, None);
                // A key that doesn't read back as itself (one with a bracket in
                // it, say) can't be added by a line.
                let (read, _) = parse_property_line(&line)?;
                (read == key).then_some((weight, KeySuggestion { key, uses, line }))
            })
            .collect();
        let hits = rank::best_pruned(
            hits,
            limit,
            |(weight, hit)| (Reverse(*weight), Reverse(hit.uses)),
            |(weight, hit)| (Reverse(*weight), Reverse(hit.uses), natural_key(&hit.key)),
        );
        Ok(hits.into_iter().map(|(_, hit)| hit).collect())
    }
}

/// Whether an alias is a name the entity could take: a block reference
/// isn't a name.
fn names_an_entity(value: &quiddity_core::syntax::Value) -> bool {
    !matches!(value, quiddity_core::syntax::Value::BlockRef(_))
}

/// Whether a property line added at the end of `text`, as the editor adds
/// one, is read as a property. It isn't when the block ends inside a fenced
/// code section, which makes what is written there stray.
fn appending_adds_a_property(text: &str) -> bool {
    let probe = format!("{text}\nz:: 1");
    parse_properties_block(&probe)
        .is_some_and(|read| read.stray.last().is_none_or(|last| last.end != probe.len()))
}

#[cfg(test)]
mod tests;

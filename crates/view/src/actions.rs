//! What the editor's actions menu offers for the text at the caret: other
//! ways to write the link it is in.
//!
//! Like completion, these come from what the graph holds, so they follow its
//! habits, and are read from the index.

use quiddity_core::Resolution;
use quiddity_core::syntax::{Link, normalise_name};
use serde::Serialize;

use crate::links::parse_link_key;
use crate::query::{EntityRef, link_key, link_qualifiers};
use crate::search::{HitProperty, plain, properties_of, qualifiers_for};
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
    /// The entity's properties, which tell it from others of the same name.
    pub properties: Vec<HitProperty>,
}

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
                let made = Link {
                    qualifiers: qualifiers_for(&index, id, &name),
                    name: name.clone(),
                };
                // Qualifiers are worked out from what entities write, and a
                // link also matches what they inherit, so check that the link
                // reaches this entity and no other before offering it. None
                // is offered where nothing tells the entities apart.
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
                    properties: properties.clone(),
                    name,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;

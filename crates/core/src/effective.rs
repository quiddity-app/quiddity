//! Effective properties: what an entity has once meta-properties are taken
//! into account. Its own values, values a transitive property reaches,
//! properties it inherits, and the other side of symmetric relations.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use jiff::Timestamp;
use jiff::civil::Date;
use quiddity_syntax::{Link, Value, normalise_name, ref_items};

use crate::schema::ValueType;
use crate::{BlockId, Index, Resolution, canonical_value};

/// One value of a property, as an entity effectively has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// As written: one value, never a list. `None` for a property written
    /// without one, such as a tag.
    pub value: Option<Value>,
    /// The entity it refers to, if it is a reference that resolves to one.
    pub target: Option<BlockId>,
    /// The entity it is written on, if not this one: where an inherited or
    /// transitive value comes from.
    pub from: Option<BlockId>,
}

impl Item {
    /// What makes two items the same value: the entity a reference refers
    /// to, or the text compared as names are.
    fn identity(&self) -> Identity {
        match self.target {
            Some(t) => (Some(t), None),
            None => (None, self.value.as_ref().map(canonical_value)),
        }
    }
}

/// What makes two values of a property the same: see [`Item::identity`].
type Identity = (Option<BlockId>, Option<String>);

/// Properties never inherited: what identifies an entity.
const NOT_INHERITED: &[&str] = &["title", "alias"];

/// An entity's effective properties, by normalised key.
pub(crate) type Effective = BTreeMap<String, Vec<Item>>;

impl Index {
    /// An entity's own values, by normalised key, with lists split into
    /// their items.
    pub(crate) fn own_items(&self, id: BlockId) -> Effective {
        let mut own = Effective::new();
        let Some(info) = self.entity(id) else {
            return own;
        };
        for p in &info.properties {
            let key = normalise_name(&p.key);
            let schema = self.schema(&key);
            let items = own.entry(key).or_default();
            let values: Vec<Option<Value>> = match &p.value {
                None => vec![None],
                // A reference property's text is a list of names, written
                // with or without brackets.
                Some(v) if schema.has(ValueType::Ref) => {
                    ref_items(v).into_iter().map(Some).collect()
                }
                Some(Value::List(list)) => list.iter().cloned().map(Some).collect(),
                Some(v) => vec![Some(v.clone())],
            };
            for value in values {
                // In a union, only an item that reads as a `ref` is a name.
                items.push(Item {
                    target: value
                        .as_ref()
                        .and_then(|v| self.target(v, schema.member(v) == Some(ValueType::Ref))),
                    value,
                    from: None,
                });
            }
        }
        own
    }

    /// The entity a value refers to. A link always refers; bare text only in
    /// a reference property, where `type:: person` means `[[person]]`. An
    /// ambiguous or missing link refers to nothing.
    fn target(&self, value: &Value, reference: bool) -> Option<BlockId> {
        let link = match value {
            Value::Link(link) => link.clone(),
            Value::Text(name) if reference => Link {
                name: name.clone(),
                qualifiers: Vec::new(),
            },
            _ => return None,
        };
        match self.resolve_written(&link) {
            Resolution::Unique(id) => Some(self.canonical(id)),
            _ => None,
        }
    }

    /// Works out every entity's effective properties, repeating until
    /// nothing changes, so that chains of any length and cycles are fine.
    pub(crate) fn compute_effective(&mut self) {
        let ids: Vec<BlockId> = self.entities().map(|e| e.id).collect();
        let mut effective: HashMap<BlockId, Effective> =
            ids.iter().map(|&id| (id, self.own_items(id))).collect();
        let own_keys: HashMap<BlockId, BTreeSet<String>> = effective
            .iter()
            .map(|(&id, eff)| (id, eff.keys().cloned().collect()))
            .collect();
        let mut seen: HashMap<(BlockId, String), HashSet<Identity>> = HashMap::new();
        for (&id, eff) in &effective {
            for (key, items) in eff {
                seen.insert(
                    (id, key.clone()),
                    items.iter().map(Item::identity).collect(),
                );
            }
        }

        // Each round derives only from what the last one added: a value
        // reaches a row (an entity's property) either because the row has a
        // new value to follow, or because something it follows has one. Any
        // other derivation was made, and found to be there already, in an
        // earlier round. So a chain costs what it holds, not what it holds
        // for each link of it.
        let mut referrers: HashMap<BlockId, BTreeSet<(BlockId, String)>> = HashMap::new();
        for (&id, eff) in &effective {
            for (key, items) in eff {
                for t in items.iter().filter_map(|i| i.target) {
                    referrers.entry(t).or_default().insert((id, key.clone()));
                }
            }
        }
        let mut delta: HashMap<BlockId, Effective> = effective.clone();
        while !delta.is_empty() {
            // What to derive from: a value to follow and the entity it goes
            // to, and whether that value is itself new. In the order of the
            // entity, then the property, then what it goes to.
            let mut follows: BTreeMap<(BlockId, String, BlockId), bool> = BTreeMap::new();
            for (&id, eff) in &delta {
                for (key, items) in eff {
                    for t in items.iter().filter_map(|i| i.target) {
                        follows.insert((id, key.clone(), t), true);
                    }
                }
                for (row, key) in referrers.get(&id).into_iter().flatten() {
                    follows.entry((*row, key.clone(), id)).or_insert(false);
                }
            }
            let mut additions: Vec<(BlockId, String, Item)> = Vec::new();
            for ((id, key, t), new_link) in follows {
                let schema = self.schema(&key);
                let key = &key;
                let Some(full) = effective.get(&t) else {
                    continue;
                };
                // A value newly followed brings all of what is there; one
                // followed before brings what is new there.
                let theirs = if new_link {
                    full
                } else if let Some(new) = delta.get(&t) {
                    new
                } else {
                    continue;
                };
                if schema.transitive {
                    for item in theirs.get(key).into_iter().flatten() {
                        additions.push((
                            id,
                            key.clone(),
                            Item {
                                from: item.from.or(Some(t)),
                                ..item.clone()
                            },
                        ));
                    }
                }
                if let Some(through) = &schema.through {
                    for item in theirs.get(&normalise_name(through)).into_iter().flatten() {
                        additions.push((
                            id,
                            key.clone(),
                            Item {
                                from: item.from.or(Some(t)),
                                ..item.clone()
                            },
                        ));
                    }
                }
                if schema.inherits {
                    for (k, their_items) in theirs {
                        if k == key
                            || NOT_INHERITED.contains(&k.as_str())
                            || own_keys[&id].contains(k)
                        {
                            continue;
                        }
                        for item in their_items {
                            additions.push((
                                id,
                                k.clone(),
                                Item {
                                    from: item.from.or(Some(t)),
                                    ..item.clone()
                                },
                            ));
                        }
                    }
                }
                if schema.symmetric && new_link {
                    let name = self.entity(id).map(|e| e.name.clone()).unwrap_or_default();
                    additions.push((
                        t,
                        key.clone(),
                        Item {
                            value: Some(Value::Link(Link {
                                name,
                                qualifiers: Vec::new(),
                            })),
                            target: Some(id),
                            from: Some(id),
                        },
                    ));
                }
            }
            delta.clear();
            for (id, key, item) in additions {
                let new = seen
                    .entry((id, key.clone()))
                    .or_default()
                    .insert(item.identity());
                if new {
                    if let Some(t) = item.target {
                        referrers.entry(t).or_default().insert((id, key.clone()));
                    }
                    delta
                        .entry(id)
                        .or_default()
                        .entry(key.clone())
                        .or_default()
                        .push(item.clone());
                    effective
                        .entry(id)
                        .or_default()
                        .entry(key)
                        .or_default()
                        .push(item);
                }
            }
        }

        // The other way round: for each inverse label, who refers to whom,
        // and whether directly by any of the properties with that label.
        let mut inverse: HashMap<(String, BlockId), BTreeMap<BlockId, bool>> = HashMap::new();
        for (&id, eff) in &effective {
            for (key, items) in eff {
                let Some(label) = self.schema(key).inverse.as_deref().map(normalise_name) else {
                    continue;
                };
                for item in items {
                    if let Some(t) = item.target {
                        *inverse
                            .entry((label.clone(), t))
                            .or_default()
                            .entry(id)
                            .or_default() |= item.from.is_none();
                    }
                }
            }
        }

        // What a `##through` property's values are written as the values of:
        // the subclasses of a class, for a page to nest under it.
        let mut through: HashMap<(String, BlockId), Vec<BlockId>> = HashMap::new();
        for (key, schema) in &self.schemas {
            let Some(via) = schema.through.as_deref().map(normalise_name) else {
                continue;
            };
            for &id in &ids {
                let written = effective[&id].get(&via).into_iter().flatten();
                for t in written
                    .filter(|i| i.from.is_none())
                    .filter_map(|i| i.target)
                {
                    let list = through.entry((key.clone(), t)).or_default();
                    // An entity's values are read together, so its repeats are
                    // side by side.
                    if list.last() != Some(&id) {
                        list.push(id);
                    }
                }
            }
        }
        for list in through.values_mut() {
            list.sort();
        }
        self.through = through;
        self.effective = effective;
        self.inverse = inverse
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
    }

    /// The values of `key` an entity effectively has: its own, those a
    /// transitive property reaches, inherited ones, and, for an inverse
    /// label, the entities whose property refers to it.
    #[must_use]
    pub fn effective_values(&self, id: BlockId, key: &str) -> Vec<Item> {
        let key = normalise_name(key);
        let id = self.canonical(id);
        let mut items: Vec<Item> = self
            .effective
            .get(&id)
            .and_then(|eff| eff.get(&key))
            .cloned()
            .unwrap_or_default();
        for &(e, _) in self.inverse.get(&(key, id)).into_iter().flatten() {
            items.push(Item {
                value: self.entity(e).map(|info| {
                    Value::Link(Link {
                        name: info.name.clone(),
                        qualifiers: Vec::new(),
                    })
                }),
                target: Some(e),
                from: Some(e),
            });
        }
        items
    }

    /// The day an entity is of: a journal's own, or else the one day its
    /// properties give it through a `##date-for` that finds it. `None` if
    /// there is no such day, or more than one, since there is then no saying
    /// which is meant. A date-time counts as the day it is written with.
    #[must_use]
    pub fn effective_date(&self, id: BlockId) -> Option<Date> {
        let id = self.canonical(id);
        if let Some(crate::Identity::Journal(day)) = self.entity(id)?.identity() {
            return Some(day);
        }
        let mut days = BTreeSet::new();
        for (key, schema) in &self.schemas {
            let Some(query) = &schema.date_for else {
                continue;
            };
            if !self.matches_query(id, query) {
                continue;
            }
            for item in self.effective_values(id, key) {
                let value = item.value.map(|v| self.read_days(&v));
                if let Some(Value::Text(text)) = value
                    && let Some(day) = written_day(&text)
                {
                    days.insert(day);
                }
            }
        }
        let mut days = days.into_iter();
        days.next().filter(|_| days.next().is_none())
    }

    /// Every property an entity effectively has, by normalised key, not
    /// counting inverse labels.
    #[must_use]
    pub fn effective_properties(&self, id: BlockId) -> Effective {
        self.effective
            .get(&self.canonical(id))
            .cloned()
            .unwrap_or_default()
    }

    /// The entities on the other side of the relation `label` names, as an
    /// inverse: with `##inverse(children)` on `parent`, `inverse("children",
    /// scotland)` is everything with Scotland as a parent. `direct` leaves
    /// out those reached only through a transitive or inherited value.
    #[must_use]
    pub fn inverse(&self, label: &str, id: BlockId, direct: bool) -> Vec<BlockId> {
        self.inverse
            .get(&(normalise_name(label), self.canonical(id)))
            .into_iter()
            .flatten()
            .filter(|(_, d)| *d || !direct)
            .map(|&(e, _)| e)
            .collect()
    }

    /// The entities that have `id` as a written value of the property
    /// `key`'s `##through` names, in order of ID: with
    /// `##through(parent)` on `type`, the subclasses of a class. Empty for a
    /// property with no `##through`.
    #[must_use]
    pub fn through_children(&self, key: &str, id: BlockId) -> Vec<BlockId> {
        self.through
            .get(&(normalise_name(key), self.canonical(id)))
            .cloned()
            .unwrap_or_default()
    }

    /// The inverse labels of every property, with the property each belongs
    /// to, by normalised label.
    #[must_use]
    pub fn inverse_labels(&self) -> BTreeMap<String, String> {
        self.schemas
            .iter()
            .filter_map(|(key, s)| Some((normalise_name(s.inverse.as_deref()?), key.clone())))
            .collect()
    }
}

/// The day a date or date-time is written with.
fn written_day(text: &str) -> Option<Date> {
    let text = text.trim();
    text.parse().ok().or_else(|| {
        text.parse::<Timestamp>().ok()?;
        text.get(..10)?.parse().ok()
    })
}

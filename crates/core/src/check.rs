//! Flags: what doesn't fit a schema. Nothing is rejected; the text is what
//! it is, and these say where it disagrees with what its properties say.

use std::collections::BTreeMap;

use quiddity_syntax::{Value, normalise_name};

use crate::effective::Effective;
use crate::index::EntityInfo;
use crate::schema::{Cardinality, Mismatch, ValueType, coerce};
use crate::tags;
use crate::{BlockId, Index};

/// Which of an entity's own properties a flag is about, where that is one of
/// them and not a key, which may be written more than once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyAt {
    pub key: String,
    /// How many properties with the same key come before it.
    pub nth: usize,
}

/// Something about an entity that doesn't fit the schema of a property.
/// Keys are as written, so the UI can find what to mark.
#[derive(Debug, Clone, PartialEq)]
pub enum Flag {
    /// A value that isn't of the property's `##value-type`.
    Mismatch { at: PropertyAt, mismatch: Mismatch },
    /// A reference to an entity that the property's `##values` doesn't find.
    NotInValues { key: String, target: BlockId },
    /// A property on an entity its `##applies-to` doesn't find.
    NotApplicable { key: String },
    /// More values written than `##cardinality` allows, or fewer had, whether
    /// written or from another entity. A property with
    /// `##applies-to` is counted on every entity it applies to, so one that
    /// is missing is flagged too.
    Cardinality {
        key: String,
        count: usize,
        allowed: Cardinality,
    },
    /// An entity among its own values of a transitive property.
    Cycle { key: String },
    /// A `##key` Quiddity doesn't know.
    UnknownMeta { key: String },
    /// A meta-property whose parameter can't be read, or that has one when
    /// it shouldn't, or none when it should.
    BadMeta { key: String, message: String },
    /// Meta-properties on an entity that doesn't define a property, where
    /// they mean nothing.
    MetaOutsideProperty,
    /// A line of a properties block that is no property, tag or `##` line,
    /// which is read as nothing.
    StrayLine { text: String },
    /// A value that was meant as a list, `[a, b (c]`, and is read as text.
    BrokenList { at: PropertyAt },
    /// Text on a property that takes references, which is read as the name of
    /// an entity and doesn't look like one: `#person`, or `see [[Jane]]`.
    OddName { at: PropertyAt, name: String },
    /// A property entity named for another property's inverse label, which
    /// it would be confused with in queries.
    InverseClash { label: String, property: String },
}

impl Index {
    /// What doesn't fit about an entity's own properties and meta-properties.
    #[must_use]
    pub fn flags(&self, id: BlockId) -> Vec<Flag> {
        let id = self.canonical(id);
        let Some(info) = self.entity(id) else {
            return Vec::new();
        };
        let mut flags = Vec::new();

        let written = self.mismatch_flags(info, &mut flags);
        let own = self.own_items(id);

        self.key_flags(id, &written, &own, &mut flags);

        for (key, items) in self.effective.get(&id).into_iter().flatten() {
            if self.schema(key).transitive && items.iter().any(|i| i.target == Some(id)) {
                let key = written.get(key).map_or(key.as_str(), |w| w).to_owned();
                flags.push(Flag::Cycle { key });
            }
        }

        flags.extend(
            info.stray
                .iter()
                .map(|text| Flag::StrayLine { text: text.clone() }),
        );

        flags.extend(info.broken_lists.iter().map(|&i| Flag::BrokenList {
            at: info.written(i),
        }));

        flags.extend(
            info.meta
                .iter()
                .filter(|m| tags::is_tag(m) && m.value.is_none())
                .map(|_| Flag::BadMeta {
                    key: tags::KEY.to_owned(),
                    message: "needs a value: ##tag:: [a, b]".to_owned(),
                }),
        );

        flags.extend(
            crate::journal::problems(&info.meta)
                .into_iter()
                .map(|message| Flag::BadMeta {
                    key: crate::journal::KEY.to_owned(),
                    message: message.to_owned(),
                }),
        );

        flags.extend(
            crate::journal::problems_named(&info.name, &info.meta).map(|message| Flag::BadMeta {
                key: crate::journal::KEY.to_owned(),
                message: message.to_owned(),
            }),
        );

        self.definition_flags(id, info, &mut flags);
        flags
    }

    /// Flags for property values that don't fit their schema, and the keys
    /// the entity writes (normalised, with the spelling first used).
    fn mismatch_flags<'a>(
        &self,
        info: &'a EntityInfo,
        flags: &mut Vec<Flag>,
    ) -> BTreeMap<String, &'a str> {
        let mut written: BTreeMap<String, &str> = BTreeMap::new();
        for (i, p) in info.properties.iter().enumerate() {
            let key = normalise_name(&p.key);
            let schema = self.schema(&key);
            let read = |v: &Value| {
                if schema.has(ValueType::Date) || schema.has(ValueType::Anniversary) {
                    coerce(&self.read_days(v), &schema)
                } else {
                    coerce(v, &schema)
                }
            };
            if let Some(Err(mismatch)) = p.value.as_ref().map(read) {
                flags.push(Flag::Mismatch {
                    at: info.written(i),
                    mismatch,
                });
            }
            for item in p.value.iter().flat_map(|v| schema.items(v)) {
                if let Value::Text(name) = item
                    && schema.member(&Value::Text(name.clone())) == Some(ValueType::Ref)
                    && (name.starts_with('#') || name.contains("[[") || name.contains("(("))
                {
                    flags.push(Flag::OddName {
                        at: info.written(i),
                        name,
                    });
                }
            }
            written.entry(key).or_insert(&p.key);
        }
        written
    }

    /// Flags for values outside a property's `##values`, properties that
    /// don't apply, and counts that break the cardinality.
    fn key_flags(
        &self,
        id: BlockId,
        written: &BTreeMap<String, &str>,
        own: &Effective,
        flags: &mut Vec<Flag>,
    ) {
        // Every property written, and every one whose `##applies-to` finds
        // the entity, for cardinality.
        let mut keys: BTreeMap<String, String> = written
            .iter()
            .map(|(k, &w)| (k.clone(), w.to_owned()))
            .collect();
        for (key, schema) in &self.schemas {
            if schema
                .applies_to
                .as_ref()
                .is_some_and(|q| self.matches_query(id, q))
            {
                keys.entry(key.clone()).or_insert_with(|| key.clone());
            }
        }
        for (key, as_written) in &keys {
            let schema = self.schema(key);
            let items = own.get(key).map(Vec::as_slice).unwrap_or_default();
            if let Some(values) = &schema.values {
                for t in items.iter().filter_map(|i| i.target) {
                    if !self.matches_query(t, values) {
                        flags.push(Flag::NotInValues {
                            key: as_written.clone(),
                            target: t,
                        });
                    }
                }
            }
            let applies = schema
                .applies_to
                .as_ref()
                .is_none_or(|q| self.matches_query(id, q));
            if !applies {
                flags.push(Flag::NotApplicable {
                    key: as_written.clone(),
                });
            }
            let has = self.effective.get(&id).and_then(|eff| eff.get(key));
            let has = has.map_or(0, Vec::len);
            if applies && let Some(count) = schema.cardinality.broken_by(items.len(), has) {
                flags.push(Flag::Cardinality {
                    key: as_written.clone(),
                    count,
                    allowed: schema.cardinality,
                });
            }
        }
    }

    /// Flags for meta-properties, which only a property entity may have.
    fn definition_flags(&self, id: BlockId, info: &EntityInfo, flags: &mut Vec<Flag>) {
        let defines = self.defines_property(id);
        if !defines
            && info.meta.iter().any(|m| {
                !tags::is_tag(m) && !crate::journal::is_journal(m) && !crate::ref_id::is_id(m)
            })
        {
            flags.push(Flag::MetaOutsideProperty);
        }
        if defines {
            flags.extend(self.meta_flags.get(&id).into_iter().flatten().cloned());
            let name = normalise_name(&info.name);
            if let Some(property) = self.inverse_labels().remove(&name)
                && property != name
            {
                flags.push(Flag::InverseClash {
                    label: info.name.clone(),
                    property,
                });
            }
        }
    }
}

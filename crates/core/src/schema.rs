//! Property schemas: how a property's values should be read, and how it
//! relates entities.
//!
//! A property's schema comes from the meta-properties (`##value-type(date)`,
//! `##transitive` and so on) in its property entity's properties block, over
//! a built-in schema for Quiddity's own properties. Schemas are advisory:
//! values that don't match are kept and flagged, never discarded.

use std::fmt;

use jiff::Timestamp;
use jiff::civil::Date;
use quiddity_syntax::{
    Link, MetaProperty, Query, Value, format_link, normalise_name, parse_query, ref_items,
};

use crate::contact::ContactMapping;
use crate::{Day, Flag};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Text,
    Number,
    Boolean,
    Date,
    DateTime,
    /// A day of the year with no year: `1st March`. See [`Day`].
    Day,
    /// A full date that is marked again every year, on the day it falls on:
    /// a birth, a wedding.
    Anniversary,
    /// A link to an entity, or a reference to a block.
    Ref,
}

/// What a property's values may be: one value type, or a union of several,
/// tried in order. A value is the first member it reads as, so
/// `boolean | day | anniversary` takes `yes`, `1st March` and `1984-03-01`
/// each as the member that reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueTypes {
    first: ValueType,
    rest: Vec<ValueType>,
}

impl ValueTypes {
    /// Just `value_type`.
    #[must_use]
    pub const fn one(value_type: ValueType) -> Self {
        Self {
            first: value_type,
            rest: Vec::new(),
        }
    }

    /// The members, in the order they are tried.
    pub fn iter(&self) -> impl Iterator<Item = ValueType> + '_ {
        std::iter::once(self.first).chain(self.rest.iter().copied())
    }

    #[must_use]
    pub fn contains(&self, value_type: ValueType) -> bool {
        self.iter().any(|t| t == value_type)
    }

    /// Reads `day | anniversary`: names from [`VALUE_TYPES`] between bars.
    /// A name repeated is kept once, where it first appears.
    fn parse(s: &str) -> Option<Self> {
        let mut types: Vec<ValueType> = Vec::new();
        for name in s.split('|') {
            let t = lookup(&normalise_name(name), VALUE_TYPES)?;
            if !types.contains(&t) {
                types.push(t);
            }
        }
        let rest = types.split_off(1);
        Some(Self {
            first: types[0],
            rest,
        })
    }
}

impl fmt::Display for ValueTypes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self
            .iter()
            .map(|t| format!("{t:?}").to_lowercase())
            .collect();
        write!(f, "{}", names.join(" | "))
    }
}

/// How many values an entity may have of a property, counting each item of
/// a list and each instance: UML's multiplicity, `0..1` or `1..*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cardinality {
    pub min: usize,
    /// `None` for no limit.
    pub max: Option<usize>,
}

impl Cardinality {
    /// Any number, `*`.
    pub const ANY: Self = Self { min: 0, max: None };
    /// At most one, `0..1`.
    pub const OPTIONAL: Self = Self {
        min: 0,
        max: Some(1),
    };

    /// The count that breaks it, if either does. Too many is judged by how
    /// many values an entity has `written`, since those are what there is to
    /// take out; too few by how many it `has`, those it gets from another
    /// entity included, as a query would find them.
    #[must_use]
    pub fn broken_by(self, written: usize, has: usize) -> Option<usize> {
        if self.max.is_some_and(|max| written > max) {
            Some(written)
        } else {
            (has < self.min).then_some(has)
        }
    }

    /// Reads `*`, `2`, `0..1`, `1..*` or `2..5`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let bound = |b: &str| match b.trim() {
            "*" => Some(None),
            n => n.parse().ok().map(Some),
        };
        let (min, max) = match s.split_once("..") {
            Some((min, max)) => (min.trim().parse().ok()?, bound(max)?),
            None => match bound(s)? {
                None => (0, None),
                Some(n) => (n, Some(n)),
            },
        };
        max.is_none_or(|max| min <= max)
            .then_some(Self { min, max })
    }
}

impl fmt::Display for Cardinality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.min, self.max) {
            (0, None) => write!(f, "*"),
            (min, Some(max)) if min == max => write!(f, "{min}"),
            (min, Some(max)) => write!(f, "{min}..{max}"),
            (min, None) => write!(f, "{min}..*"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertySchema {
    pub value_types: ValueTypes,
    /// `##values`: which entities a reference may refer to.
    pub values: Option<Query>,
    /// `##applies-to`: which entities may have the property.
    pub applies_to: Option<Query>,
    pub cardinality: Cardinality,
    /// An entity has its values' values of the property too.
    pub transitive: bool,
    /// An entity has the other properties of the entities it refers to.
    pub inherits: bool,
    /// The name of the relation the other way round.
    pub inverse: Option<String>,
    /// The relation holds both ways.
    pub symmetric: bool,
    /// `##through`: the property to follow from a value to the values it
    /// has of that property, which this one then has too. A property chain:
    /// with `##through(parent)` on `type`, an entity of type Biblical
    /// figures, whose `parent` is Persons, is of type Persons too.
    pub through: Option<String>,
    /// `##date-for`: the entities this property gives an effective date
    /// to. With `##date-for(#class(Sermon))` on `on-date`, a sermon was
    /// preached on the day its `on-date` says.
    pub date_for: Option<Query>,
    /// `##contact`: the field of a contact the property's values fill.
    pub contact: Option<ContactMapping>,
}

impl Default for PropertySchema {
    /// The schema for a property nobody has described: anything goes.
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl PropertySchema {
    pub const DEFAULT: Self = Self::of(ValueType::Text, Cardinality::ANY);

    /// A schema that only says how values are read and how many there are.
    #[must_use]
    pub const fn of(value_type: ValueType, cardinality: Cardinality) -> Self {
        Self {
            value_types: ValueTypes::one(value_type),
            values: None,
            applies_to: None,
            cardinality,
            transitive: false,
            inherits: false,
            inverse: None,
            symmetric: false,
            through: None,
            date_for: None,
            contact: None,
        }
    }

    /// Whether `value_type` is one of the types a value may be.
    #[must_use]
    pub fn has(&self, value_type: ValueType) -> bool {
        self.value_types.contains(value_type)
    }

    /// The type a single value reads as: the first member that reads it.
    /// `None` if none does, which is a mismatch.
    #[must_use]
    pub fn member(&self, item: &Value) -> Option<ValueType> {
        self.value_types
            .iter()
            .find(|&t| coerce_scalar(item, t).is_ok())
    }

    /// A value's items, each of which has a type of its own: a list's
    /// elements, and for a property that may be a `ref`, the names its text
    /// is split into.
    #[must_use]
    pub fn items(&self, value: &Value) -> Vec<Value> {
        if self.has(ValueType::Ref) {
            return ref_items(value);
        }
        match value {
            Value::List(items) => items.iter().flat_map(|v| self.items(v)).collect(),
            v => vec![v.clone()],
        }
    }

    /// Schemas for the properties Quiddity itself relies on.
    #[must_use]
    pub fn builtin(key: &str) -> Option<Self> {
        let key = normalise_name(key);
        BUILTIN
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, schema)| schema.clone())
    }

    /// The schema `meta` makes of `base`, with what couldn't be read. Each
    /// meta-property written overrides what `base` says.
    #[must_use]
    pub fn with_meta(mut self, meta: &[MetaProperty]) -> (Self, Vec<Flag>) {
        let mut flags = Vec::new();
        let mut typed = false;
        for m in meta {
            let Some(which) = lookup(&normalise_name(&m.key), META) else {
                flags.push(Flag::UnknownMeta { key: m.key.clone() });
                continue;
            };
            let parameter = m.parameter.as_deref();
            let problem = match (which, parameter) {
                (Meta::Transitive | Meta::Inherits | Meta::Symmetric, Some(_)) => {
                    Some("takes no parameter".to_owned())
                }
                (Meta::Transitive, None) => {
                    self.transitive = true;
                    None
                }
                (Meta::Inherits, None) => {
                    self.inherits = true;
                    None
                }
                (Meta::Symmetric, None) => {
                    self.symmetric = true;
                    None
                }
                (_, None) => Some("needs a parameter".to_owned()),
                (Meta::ValueType, Some(p)) => match ValueTypes::parse(p) {
                    Some(t) => {
                        self.value_types = t;
                        typed = true;
                        None
                    }
                    None => Some(
                        "expected text, number, boolean, date, datetime, day, anniversary or ref, alone or as a union such as `day | anniversary`"
                            .to_owned(),
                    ),
                },
                (Meta::Values | Meta::AppliesTo | Meta::DateFor, Some(p)) => match parse_query(p) {
                    Ok(q) => {
                        let slot = match which {
                            Meta::Values => &mut self.values,
                            Meta::AppliesTo => &mut self.applies_to,
                            _ => &mut self.date_for,
                        };
                        *slot = Some(q);
                        None
                    }
                    Err(e) => Some(e.to_string()),
                },
                (Meta::Cardinality, Some(p)) => match Cardinality::parse(p) {
                    Some(c) => {
                        self.cardinality = c;
                        None
                    }
                    None => Some("expected a multiplicity such as 1, 0..1 or 1..*".to_owned()),
                },
                (Meta::Inverse, Some(p)) => {
                    self.inverse = Some(p.to_owned());
                    None
                }
                (Meta::Through, Some(p)) => {
                    self.through = Some(p.to_owned());
                    None
                }
                (Meta::Contact, Some(p)) => match ContactMapping::parse(p) {
                    Some(mapping) => {
                        self.contact = Some(mapping);
                        None
                    }
                    None => Some(
                        "expected a contact field, such as phone, email:work or address:home"
                            .to_owned(),
                    ),
                },
            };
            flags.extend(problem.map(|message| Flag::BadMeta {
                key: m.key.clone(),
                message,
            }));
        }
        let relates = self.values.is_some()
            || self.transitive
            || self.inherits
            || self.inverse.is_some()
            || self.symmetric
            || self.through.is_some();
        if !typed {
            if relates {
                self.value_types = ValueTypes::one(ValueType::Ref);
            } else if self.date_for.is_some() {
                self.value_types = ValueTypes::one(ValueType::Date);
            }
        }
        (self, flags)
    }
}

const BUILTIN: &[(&str, PropertySchema)] = {
    use {
        Cardinality as C,
        ValueType::{Boolean, Ref, Text},
    };
    &[
        ("type", PropertySchema::of(Ref, C::ANY)),
        ("alias", PropertySchema::of(Text, C::ANY)),
        ("favourite", PropertySchema::of(Boolean, C::OPTIONAL)),
        ("title", PropertySchema::of(Text, C::OPTIONAL)),
    ]
};

/// The meta-properties, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meta {
    ValueType,
    Values,
    AppliesTo,
    Cardinality,
    Transitive,
    Inherits,
    Inverse,
    Symmetric,
    Through,
    DateFor,
    Contact,
}

const META: &[(&str, Meta)] = &[
    ("value-type", Meta::ValueType),
    ("values", Meta::Values),
    ("applies-to", Meta::AppliesTo),
    ("cardinality", Meta::Cardinality),
    ("transitive", Meta::Transitive),
    ("inherits", Meta::Inherits),
    ("inverse", Meta::Inverse),
    ("symmetric", Meta::Symmetric),
    ("through", Meta::Through),
    ("date-for", Meta::DateFor),
    ("contact", Meta::Contact),
];

/// How `##value-type` is spelt.
const VALUE_TYPES: &[(&str, ValueType)] = &[
    ("text", ValueType::Text),
    ("number", ValueType::Number),
    ("boolean", ValueType::Boolean),
    ("date", ValueType::Date),
    ("datetime", ValueType::DateTime),
    ("day", ValueType::Day),
    ("anniversary", ValueType::Anniversary),
    ("ref", ValueType::Ref),
];

fn lookup<T: Copy>(name: &str, table: &[(&str, T)]) -> Option<T> {
    table.iter().find(|(n, _)| *n == name).map(|&(_, v)| v)
}

/// A value read according to its schema.
#[derive(Debug, Clone, PartialEq)]
pub enum Typed {
    Text(String),
    Number(f64),
    Boolean(bool),
    Date(Date),
    DateTime(Timestamp),
    Day(Day),
    Anniversary(Date),
    Link(Link),
    BlockRef(String),
    List(Vec<Typed>),
}

/// A value that doesn't fit its schema.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("expected {expected}, found {found:?}")]
pub struct Mismatch {
    pub expected: String,
    pub found: Value,
}

/// Reads a value according to a schema. A list is always allowed, and is
/// read item by item, each as the first member of a union that reads it.
pub fn coerce(value: &Value, schema: &PropertySchema) -> Result<Typed, Mismatch> {
    let types = &schema.value_types;
    if types.contains(ValueType::Ref) {
        return coerce_refs(value, types);
    }
    match value {
        Value::List(items) => items
            .iter()
            .map(|v| coerce_item(v, types))
            .collect::<Result<_, _>>()
            .map(Typed::List),
        _ => coerce_item(value, types),
    }
}

/// Reads one item as the first of `types` that reads it.
fn coerce_item(value: &Value, types: &ValueTypes) -> Result<Typed, Mismatch> {
    types
        .iter()
        .find_map(|t| coerce_scalar(value, t).ok())
        .ok_or_else(|| mismatch(&types.to_string(), value))
}

/// Reads the value of a property that may be a reference by its items, so
/// that bare text and links read alike (`a, b` is `[[a]], [[b]]`), and one
/// item is no list.
fn coerce_refs(value: &Value, types: &ValueTypes) -> Result<Typed, Mismatch> {
    let mut items = ref_items(value);
    let typed = items
        .iter()
        .map(|v| coerce_item(v, types))
        .collect::<Result<Vec<_>, _>>()?;
    match (value, typed.len()) {
        (Value::List(_), _) | (_, 2..) => Ok(Typed::List(typed)),
        (_, 1) => Ok(typed.into_iter().next().expect("one item")),
        // Nothing but commas and space.
        _ => Err(mismatch(
            &types.to_string(),
            &items.pop().unwrap_or_else(|| value.clone()),
        )),
    }
}

fn coerce_scalar(value: &Value, value_type: ValueType) -> Result<Typed, Mismatch> {
    let parsed = match (value_type, value) {
        (ValueType::Text, Value::Text(s)) => Some(Typed::Text(s.clone())),
        (ValueType::Text, Value::Link(link)) => Some(Typed::Text(format_link(link))),
        (ValueType::Text, Value::BlockRef(id)) => Some(Typed::Text(format!("(({id}))"))),
        (ValueType::Number, Value::Text(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Typed::Number),
        (ValueType::Boolean, Value::Text(s)) => match normalise_name(s).as_str() {
            "true" | "yes" => Some(Typed::Boolean(true)),
            "false" | "no" => Some(Typed::Boolean(false)),
            _ => None,
        },
        (ValueType::Date, Value::Text(s)) => s.trim().parse().ok().map(Typed::Date),
        (ValueType::Day, Value::Text(s)) => s.parse().ok().map(Typed::Day),
        (ValueType::Anniversary, Value::Text(s)) => s.trim().parse().ok().map(Typed::Anniversary),
        (ValueType::DateTime, Value::Text(s)) => s.trim().parse().ok().map(Typed::DateTime),
        (ValueType::Ref, Value::Link(link)) => Some(Typed::Link(link.clone())),
        (ValueType::Ref, Value::BlockRef(id)) => Some(Typed::BlockRef(id.clone())),
        // `type:: person` means the same as `type:: [[person]]`.
        (ValueType::Ref, Value::Text(s)) => Some(Typed::Link(Link {
            name: s.clone(),
            qualifiers: Vec::new(),
        })),
        _ => None,
    };
    parsed.ok_or_else(|| mismatch(&ValueTypes::one(value_type).to_string(), value))
}

fn mismatch(expected: &str, found: &Value) -> Mismatch {
    Mismatch {
        expected: expected.to_owned(),
        found: found.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quiddity_syntax::parse_block;

    fn t(s: &str) -> Value {
        Value::Text(s.to_owned())
    }

    /// The schema the meta-property lines in `text` make of the default.
    fn read(text: &str) -> (PropertySchema, Vec<Flag>) {
        PropertySchema::default().with_meta(&parse_block(text).meta)
    }

    #[test]
    fn meta_properties_are_read() {
        let (schema, flags) = read(
            "##value-type(Number)\n##applies-to(#type(film))\n##cardinality(0..1)\n##inverse(rated)",
        );
        assert_eq!(flags, []);
        assert_eq!(
            schema.value_types,
            ValueTypes::one(ValueType::Number),
            "an explicit type wins"
        );
        assert_eq!(schema.applies_to, parse_query("#type(film)").ok());
        assert_eq!(schema.cardinality, Cardinality::OPTIONAL);
        assert_eq!(schema.inverse.as_deref(), Some("rated"));
        assert_eq!(schema.through, None);

        let (schema, flags) = read("##date-for(#class(Sermon))");
        assert_eq!(flags, []);
        assert_eq!(schema.date_for, parse_query("#class(Sermon)").ok());
        assert_eq!(
            schema.value_types,
            ValueTypes::one(ValueType::Date),
            "a date is implied"
        );
        let (schema, _) = read("##date-for(x)\n##value-type(datetime)");
        assert_eq!(
            schema.value_types,
            ValueTypes::one(ValueType::DateTime),
            "unless it says"
        );

        let (schema, flags) = read("##through(parent)");
        assert_eq!(flags, []);
        assert_eq!(schema.through.as_deref(), Some("parent"));

        let (schema, flags) = read("##values(#type(place))\n##transitive\n##inherits\n##symmetric");
        assert_eq!(flags, []);
        assert_eq!(
            (schema.transitive, schema.inherits, schema.symmetric),
            (true, true, true)
        );
        assert_eq!(schema.values, parse_query("#type(place)").ok());
    }

    /// A property that relates entities is a reference unless it says
    /// otherwise.
    #[test]
    fn relating_implies_ref() {
        for meta in [
            "##values(x)",
            "##transitive",
            "##inherits",
            "##inverse(x)",
            "##symmetric",
            "##through(x)",
        ] {
            assert_eq!(
                read(meta).0.value_types,
                ValueTypes::one(ValueType::Ref),
                "{meta}"
            );
            let typed = format!("{meta}\n##value-type(text)");
            assert_eq!(
                read(&typed).0.value_types,
                ValueTypes::one(ValueType::Text),
                "{typed}"
            );
        }
        for meta in ["##applies-to(x)", "##cardinality(1)", "##nonsense"] {
            assert_eq!(
                read(meta).0.value_types,
                ValueTypes::one(ValueType::Text),
                "{meta}"
            );
        }
    }

    #[test]
    fn a_union_is_tried_in_order() {
        let (schema, flags) = read("##value-type(boolean | Day | anniversary | day)");
        assert_eq!(flags, []);
        assert_eq!(
            schema.value_types.to_string(),
            "boolean | day | anniversary",
            "a repeat is kept once"
        );
        let member = |s: &str| schema.member(&t(s));
        assert_eq!(member("yes"), Some(ValueType::Boolean));
        assert_eq!(member("1st March"), Some(ValueType::Day));
        assert_eq!(member("1984-03-01"), Some(ValueType::Anniversary));
        assert_eq!(member("soon"), None);
        assert_eq!(
            coerce(&Value::List(vec![t("no"), t("1st March")]), &schema),
            Ok(Typed::List(vec![
                Typed::Boolean(false),
                Typed::Day("1st March".parse().unwrap())
            ]))
        );
        assert_eq!(
            coerce(&t("soon"), &schema).unwrap_err().expected,
            "boolean | day | anniversary"
        );

        // The first member that reads a value wins, even if a later one would.
        let (schema, _) = read("##value-type(text | day)");
        assert_eq!(schema.member(&t("1st March")), Some(ValueType::Text));
    }

    #[test]
    fn unreadable_meta_properties_are_flagged() {
        let (schema, flags) = read(
            "##nonsense\n##transitive(yes)\n##values\n##values(a &)\n##value-type(colour)\n##cardinality(5..2)\n##through\n##date-for",
        );
        assert_eq!(
            schema,
            PropertySchema::default(),
            "nothing unreadable is used"
        );
        let keys: Vec<_> = flags
            .iter()
            .map(|f| match f {
                Flag::UnknownMeta { key } => format!("unknown {key}"),
                Flag::BadMeta { key, .. } => format!("bad {key}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            keys,
            [
                "unknown nonsense",
                "bad transitive",
                "bad values",
                "bad values",
                "bad value-type",
                "bad cardinality",
                "bad through",
                "bad date-for"
            ]
        );
    }

    #[test]
    fn builtin_types() {
        let date = PropertySchema::of(ValueType::Date, Cardinality::OPTIONAL);
        assert_eq!(
            coerce(&t("2026-10-25"), &date),
            Ok(Typed::Date("2026-10-25".parse().unwrap()))
        );
        assert!(coerce(&t("2026-02-30"), &date).is_err());

        let at = PropertySchema::of(ValueType::DateTime, Cardinality::OPTIONAL);
        assert!(coerce(&t("2026-10-25T21:04:00+01:00"), &at).is_ok());
        assert!(
            coerce(&t("2026-10-25T21:04:00"), &at).is_err(),
            "an offset is required"
        );

        let ty = PropertySchema::builtin("type").unwrap();
        assert!(matches!(coerce(&t("person"), &ty), Ok(Typed::Link(l)) if l.name == "person"));

        let flag = PropertySchema::of(ValueType::Boolean, Cardinality::OPTIONAL);
        assert_eq!(coerce(&t("Yes"), &flag), Ok(Typed::Boolean(true)));
        assert_eq!(PropertySchema::builtin("Favourite"), Some(flag));

        for (key, cardinality) in [
            ("title", Cardinality::OPTIONAL),
            ("alias", Cardinality::ANY),
        ] {
            assert_eq!(
                PropertySchema::builtin(key).unwrap().cardinality,
                cardinality
            );
        }
    }

    #[test]
    fn cardinalities() {
        for (written, min, max) in [
            ("*", 0, None),
            ("1", 1, Some(1)),
            ("0..1", 0, Some(1)),
            (" 1 .. * ", 1, None),
            ("2..5", 2, Some(5)),
            ("3..3", 3, Some(3)),
        ] {
            assert_eq!(
                Cardinality::parse(written),
                Some(Cardinality { min, max }),
                "{written}"
            );
        }
        for bad in ["", "x", "*..1", "5..2", "-1", "1..2..3", "1.."] {
            assert_eq!(Cardinality::parse(bad), None, "{bad}");
        }
        let written: Vec<_> = [(0, None), (1, Some(1)), (0, Some(1)), (1, None)]
            .map(|(min, max)| Cardinality { min, max }.to_string())
            .into();
        assert_eq!(
            written,
            ["*", "1", "0..1", "1..*"],
            "as briefly as it can be"
        );
        let c = Cardinality {
            min: 1,
            max: Some(2),
        };
        assert_eq!(
            (0..4).map(|n| c.broken_by(n, n)).collect::<Vec<_>>(),
            [Some(0), None, None, Some(3)]
        );
        assert_eq!(c.broken_by(0, 5), None, "what it is given is enough");
        assert_eq!(c.broken_by(3, 5), Some(3), "what it writes is too many");
        assert_eq!(Cardinality::ANY.broken_by(usize::MAX, usize::MAX), None);
    }

    use proptest::prelude::*;

    /// A typed value, and how a person might write it.
    fn typed() -> impl Strategy<Value = (ValueType, Typed, Value)> {
        let link = "[a-z ]{1,8}".prop_map(|name| Link {
            name: name.trim().to_owned() + "x",
            qualifiers: Vec::new(),
        });
        prop_oneof![
            any::<String>().prop_map(|s| (ValueType::Text, Typed::Text(s.clone()), t(&s))),
            link.clone().prop_map(|l| (
                ValueType::Text,
                Typed::Text(format_link(&l)),
                Value::Link(l)
            )),
            "[a-z0-9-]{1,8}".prop_map(|id| (
                ValueType::Text,
                Typed::Text(format!("(({id}))")),
                Value::BlockRef(id)
            )),
            any::<f64>()
                .prop_filter("finite", |n| n.is_finite())
                .prop_map(|n| (ValueType::Number, Typed::Number(n), t(&n.to_string()))),
            (any::<bool>(), any::<bool>()).prop_map(|(b, short)| {
                let word = match (b, short) {
                    (true, false) => "true",
                    (true, true) => "Yes",
                    (false, false) => "False",
                    (false, true) => "no",
                };
                (ValueType::Boolean, Typed::Boolean(b), t(word))
            }),
            (1i16..=9999, 1i8..=12, 1i8..=28).prop_map(|(y, m, d)| {
                let date = Date::new(y, m, d).unwrap();
                (ValueType::Date, Typed::Date(date), t(&date.to_string()))
            }),
            (Timestamp::MIN.as_second()..=Timestamp::MAX.as_second()).prop_map(|secs| {
                let at = Timestamp::from_second(secs).unwrap();
                (ValueType::DateTime, Typed::DateTime(at), t(&at.to_string()))
            }),
            (1i8..=12, 1i8..=31).prop_filter_map("a day", |(m, d)| {
                let day = Day::new(m, d)?;
                Some((ValueType::Day, Typed::Day(day), t(&day.to_string())))
            }),
            (1i16..=9999, 1i8..=12, 1i8..=28).prop_map(|(y, m, d)| {
                let date = Date::new(y, m, d).unwrap();
                (
                    ValueType::Anniversary,
                    Typed::Anniversary(date),
                    t(&date.to_string()),
                )
            }),
            link.prop_map(|l| (ValueType::Ref, Typed::Link(l.clone()), Value::Link(l))),
            "[a-z0-9-]{1,8}".prop_map(|id| (
                ValueType::Ref,
                Typed::BlockRef(id.clone()),
                Value::BlockRef(id)
            )),
        ]
    }

    proptest! {
        /// Whatever is written for a type reads back as that value, alone or
        /// in a list.
        #[test]
        fn coerce_reads_what_was_written(cases in proptest::collection::vec(typed(), 1..4)) {
            let (value_type, expected, written) = cases[0].clone();
            let schema = PropertySchema::of(value_type, Cardinality::ANY);
            prop_assert_eq!(coerce(&written, &schema), Ok(expected));

            let same: Vec<_> = cases.iter().filter(|c| c.0 == value_type).collect();
            prop_assert_eq!(
                coerce(&Value::List(same.iter().map(|c| c.2.clone()).collect()), &schema),
                Ok(Typed::List(same.iter().map(|c| c.1.clone()).collect()))
            );
        }

        /// A cardinality is written as it is read.
        #[test]
        fn cardinalities_round_trip(min in 0usize..4, extra in proptest::option::of(0usize..4)) {
            let c = Cardinality { min, max: extra.map(|e| min + e) };
            prop_assert_eq!(Cardinality::parse(&c.to_string()), Some(c), "{}", c);
        }
    }
}

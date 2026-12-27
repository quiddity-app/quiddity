//! Meta-properties: effective properties, inverses, queries and flags.
//!
//! Transitive closure and inverses are checked against reachability worked
//! out directly, queries against an evaluator over the written text, and
//! the rest by example.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use std::collections::BTreeSet;

use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::schema::{Cardinality, ValueType, ValueTypes};
use quiddity_core::syntax::{Query, Value, normalise_name, parse_query};
use quiddity_core::{BlockId, Flag, Graph, Index, PropertyAt, Result};

/// Makes an entity whose properties block is `props`, if it isn't empty.
fn entity(graph: &Graph, name: &str, props: &str) -> Result<BlockId> {
    let id = graph.create_block(None, None, name)?;
    if !props.is_empty() {
        graph.create_block(Some(id), None, props)?;
    }
    Ok(id)
}

fn q(src: &str) -> Query {
    parse_query(src).unwrap()
}

/// The entities a query finds, by name.
fn found(index: &Index, query: &str) -> Vec<String> {
    let mut names: Vec<_> = index
        .query(&q(query))
        .into_iter()
        .map(|id| index.entity(id).unwrap().name.clone())
        .collect();
    names.sort();
    names
}

fn targets(index: &Index, id: BlockId, key: &str) -> BTreeSet<BlockId> {
    index
        .effective_values(id, key)
        .iter()
        .filter_map(|i| i.target)
        .collect()
}

const N: usize = 5;

proptest! {
    /// A transitive property reaches what following it step by step does,
    /// cycles included; its inverse is the same relation the other way
    /// round, and a query sees both.
    #[test]
    fn transitive_closure(
        edges in vec(vec(0..N, 0..3), N),
        transitive in any::<bool>(),
    ) {
        let graph = Graph::new();
        let meta = if transitive { "##transitive\n" } else { "" };
        entity(&graph, "parent", &format!("type:: property\n{meta}##inverse(children)"))?;
        let ids: Vec<BlockId> = (0..N)
            .map(|i| {
                let list: Vec<_> = edges[i].iter().map(|j| format!("e{j}")).collect();
                let props = if list.is_empty() {
                    String::new()
                } else {
                    format!("parent:: [{}]", list.join(", "))
                };
                entity(&graph, &format!("e{i}"), &props)
            })
            .collect::<Result<_>>()?;
        let index = Index::build(&graph)?;

        let reach = |i: usize| -> BTreeSet<usize> {
            let mut seen = BTreeSet::new();
            let mut stack: Vec<usize> = edges[i].clone();
            while let Some(j) = stack.pop() {
                if seen.insert(j) && transitive {
                    stack.extend(&edges[j]);
                }
            }
            seen
        };
        for i in 0..N {
            let expected: BTreeSet<BlockId> = reach(i).iter().map(|&j| ids[j]).collect();
            prop_assert_eq!(targets(&index, ids[i], "parent"), expected.clone(), "e{}", i);

            let parents_of: BTreeSet<BlockId> =
                (0..N).filter(|&k| reach(k).contains(&i)).map(|k| ids[k]).collect();
            let all: BTreeSet<_> = index.inverse("children", ids[i], false).into_iter().collect();
            prop_assert_eq!(&all, &parents_of, "children of e{}", i);
            let direct: BTreeSet<_> = index.inverse("Children", ids[i], true).into_iter().collect();
            let written: BTreeSet<_> =
                (0..N).filter(|&k| edges[k].contains(&i)).map(|k| ids[k]).collect();
            prop_assert_eq!(direct, written, "direct children of e{}", i);

            let by_query: BTreeSet<_> =
                index.query(&q(&format!("#parent(e{i})"))).into_iter().collect();
            prop_assert_eq!(by_query, parents_of, "#parent(e{})", i);
            let by_inverse: BTreeSet<_> =
                index.query(&q(&format!("#children(e{i})"))).into_iter().collect();
            prop_assert_eq!(by_inverse, expected, "#children(e{})", i);

            let cycle = index.flags(ids[i]).iter().any(|f| matches!(f, Flag::Cycle { .. }));
            prop_assert_eq!(cycle, transitive && reach(i).contains(&i), "e{}", i);
        }
    }
}

proptest! {
    /// A property that goes `##through` another has the values the other
    /// has of each of its values, as far as they go, cycles included: what
    /// is of a class is of its superclasses too. Only what is written counts
    /// as direct, and the entities it goes through are those that have the
    /// value as written.
    #[test]
    fn through_follows_a_chain(
        supers in vec(vec(0..N, 0..3), N),
        types in vec(vec(0..N, 0..3), N),
        through in any::<bool>(),
    ) {
        let graph = Graph::new();
        entity(&graph, "parent", "type:: property\n##value-type(ref)")?;
        let meta = if through { "##through(parent)\n" } else { "" };
        entity(&graph, "type", &format!("type:: property\n{meta}##inverse(instances)"))?;
        let list = |edges: &[usize]| -> String {
            edges.iter().map(|j| format!("c{j}")).collect::<Vec<_>>().join(", ")
        };
        let classes: Vec<BlockId> = (0..N)
            .map(|i| {
                let props = if supers[i].is_empty() {
                    String::new()
                } else {
                    format!("parent:: [{}]", list(&supers[i]))
                };
                entity(&graph, &format!("c{i}"), &props)
            })
            .collect::<Result<_>>()?;
        let items: Vec<BlockId> = (0..N)
            .map(|i| {
                let props = if types[i].is_empty() {
                    String::new()
                } else {
                    format!("type:: [{}]", list(&types[i]))
                };
                entity(&graph, &format!("i{i}"), &props)
            })
            .collect::<Result<_>>()?;
        let index = Index::build(&graph)?;

        let reach = |i: usize| -> BTreeSet<usize> {
            let mut seen = BTreeSet::new();
            let mut stack: Vec<usize> = types[i].clone();
            while let Some(j) = stack.pop() {
                if seen.insert(j) && through {
                    stack.extend(&supers[j]);
                }
            }
            seen
        };
        for i in 0..N {
            let expected: BTreeSet<BlockId> = reach(i).iter().map(|&j| classes[j]).collect();
            prop_assert_eq!(targets(&index, items[i], "type"), expected, "i{}", i);

            let all: BTreeSet<_> = index.inverse("instances", classes[i], false).into_iter().collect();
            let of_class: BTreeSet<_> =
                (0..N).filter(|&k| reach(k).contains(&i)).map(|k| items[k]).collect();
            prop_assert_eq!(all, of_class, "instances of c{}", i);
            let direct: BTreeSet<_> = index.inverse("instances", classes[i], true).into_iter().collect();
            let written: BTreeSet<_> =
                (0..N).filter(|&k| types[k].contains(&i)).map(|k| items[k]).collect();
            prop_assert_eq!(direct, written, "direct instances of c{}", i);

            let subs: BTreeSet<_> = index.through_children("type", classes[i]).into_iter().collect();
            let subclasses: BTreeSet<_> = (0..N)
                .filter(|&k| through && supers[k].contains(&i))
                .map(|k| classes[k])
                .collect();
            prop_assert_eq!(subs, subclasses, "subclasses of c{}", i);
        }
    }
}

// Small pools, so that names and values collide. Values are text, so a
// query's meaning can be worked out from what is written alone.
const NAMES: [&str; 3] = ["Ann", "bob", "Cat"];
const KEYS: [&str; 2] = ["kind", "Size"];
const VALUES: [&str; 3] = ["a", "A ", "b"];

/// An entity: a name, and properties with text values, lists or none.
type Written = (usize, Vec<(usize, Option<Vec<usize>>)>);

fn written() -> impl Strategy<Value = Written> {
    (
        0..NAMES.len(),
        vec(
            (
                0..KEYS.len(),
                proptest::option::of(vec(0..VALUES.len(), 1..3)),
            ),
            0..4,
        ),
    )
}

fn query() -> impl Strategy<Value = Query> {
    let leaf = prop_oneof![
        (0..NAMES.len()).prop_map(|i| Query::Name(NAMES[i].to_uppercase())),
        (0..VALUES.len()).prop_map(|i| Query::Name(VALUES[i].to_owned())),
        (0..KEYS.len()).prop_map(|k| Query::Has {
            key: KEYS[k].to_lowercase(),
            value: None
        }),
    ];
    leaf.prop_recursive(3, 12, 2, |inner| {
        let pair = (inner.clone(), inner.clone()).prop_map(|(a, b)| (Box::new(a), Box::new(b)));
        prop_oneof![
            (0..KEYS.len(), inner.clone()).prop_map(|(k, v)| Query::Has {
                key: KEYS[k].to_owned(),
                value: Some(Box::new(v))
            }),
            inner.prop_map(|a| Query::Not(Box::new(a))),
            pair.clone().prop_map(|(a, b)| Query::And(a, b)),
            pair.clone().prop_map(|(a, b)| Query::Diff(a, b)),
            pair.prop_map(|(a, b)| Query::Or(a, b)),
        ]
    })
}

/// Whether a written entity matches a query, from the text alone.
fn oracle(entity: &Written, query: &Query) -> bool {
    let values = |key: &str| -> Vec<Option<String>> {
        entity
            .1
            .iter()
            .filter(|(k, _)| normalise_name(KEYS[*k]) == normalise_name(key))
            .flat_map(|(_, v)| match v {
                None => vec![None],
                Some(list) => list
                    .iter()
                    .map(|&i| Some(normalise_name(VALUES[i])))
                    .collect(),
            })
            .collect()
    };
    match query {
        Query::Name(n) => normalise_name(NAMES[entity.0]) == normalise_name(n),
        Query::Has { key, value: None } => !values(key).is_empty(),
        Query::Has {
            key,
            value: Some(v),
        } => values(key).iter().any(|item| item_oracle(item.as_ref(), v)),
        Query::Not(a) => !oracle(entity, a),
        Query::And(a, b) => oracle(entity, a) && oracle(entity, b),
        Query::Diff(a, b) => oracle(entity, a) && !oracle(entity, b),
        Query::Or(a, b) => oracle(entity, a) || oracle(entity, b),
        Query::Link(_) => unreachable!(),
    }
}

fn item_oracle(item: Option<&String>, query: &Query) -> bool {
    match query {
        Query::Name(n) => item.map(String::as_str) == Some(normalise_name(n).as_str()),
        Query::Has { .. } => false,
        Query::Not(a) => !item_oracle(item, a),
        Query::And(a, b) => item_oracle(item, a) && item_oracle(item, b),
        Query::Diff(a, b) => item_oracle(item, a) && !item_oracle(item, b),
        Query::Or(a, b) => item_oracle(item, a) || item_oracle(item, b),
        Query::Link(_) => unreachable!(),
    }
}

proptest! {
    /// Queries find what they say, in names, keys and values compared as
    /// names are, with `&`, `|` and `~` per entity and, inside `#key(…)`,
    /// per value.
    #[test]
    fn queries_find_what_they_say(entities in vec(written(), 1..5), query in query()) {
        let graph = Graph::new();
        let mut ids = Vec::new();
        for (name, props) in &entities {
            let lines: Vec<String> = props
                .iter()
                .map(|(k, v)| match v {
                    None => format!("#{}", KEYS[*k]),
                    Some(list) => {
                        let items: Vec<_> = list.iter().map(|&i| VALUES[i].trim()).collect();
                        format!("{}:: [{}]", KEYS[*k], items.join(", "))
                    }
                })
                .collect();
            ids.push(entity(&graph, NAMES[*name], &lines.join("\n"))?);
        }
        let index = Index::build(&graph)?;
        let found: BTreeSet<_> = index.query(&query).into_iter().collect();
        let expected: BTreeSet<_> = entities
            .iter()
            .zip(&ids)
            .filter(|(e, _)| oracle(e, &query))
            .map(|(_, &id)| id)
            .collect();
        prop_assert_eq!(found, expected, "{:?}", query);
    }
}

#[test]
fn transitive_types() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "Oak", "type:: tree")?;
    entity(&graph, "tree", "type:: plant")?;
    entity(&graph, "plant", "")?;
    let index = Index::build(&graph)?;
    assert_eq!(found(&index, "#type(plant)"), ["tree"]);

    entity(&graph, "type", "type:: property\n##transitive")?;
    let index = Index::build(&graph)?;
    assert_eq!(found(&index, "#type(plant)"), ["Oak", "tree"]);
    assert_eq!(
        index.schema("type").value_types,
        ValueTypes::one(ValueType::Ref),
        "the built-in type is still a reference"
    );
    Ok(())
}

#[test]
fn inheritance() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "supertype",
        "type:: property\n##transitive\n##inherits\n##inverse(subtypes)",
    )?;
    let living = entity(&graph, "living thing", "#alive\nkingdom:: any")?;
    let plant = entity(
        &graph,
        "plant",
        "supertype:: living thing\ncolour:: green\nalias:: flora\ntitle:: Plants",
    )?;
    let tree = entity(&graph, "tree", "supertype:: plant\ncolour:: brown")?;
    let index = Index::build(&graph)?;

    let props = index.effective_properties(tree);
    let keys: Vec<_> = props.keys().map(String::as_str).collect();
    assert_eq!(keys, ["alive", "colour", "kingdom", "supertype"]);
    let colours: Vec<_> = index
        .effective_values(tree, "colour")
        .into_iter()
        .map(|i| (i.value, i.from))
        .collect();
    assert_eq!(
        colours,
        [(Some(Value::Text("brown".into())), None)],
        "its own values come first"
    );
    let alive = index.effective_values(tree, "alive");
    assert_eq!(alive.len(), 1);
    assert_eq!(alive[0].from, Some(living), "from where it is written");
    assert_eq!(targets(&index, tree, "supertype"), [plant, living].into());
    assert_eq!(found(&index, "#alive"), ["living thing", "plant", "tree"]);
    assert_eq!(found(&index, "#subtypes(tree)"), ["living thing", "plant"]);
    assert_eq!(index.inverse("subtypes", living, true), [plant]);
    Ok(())
}

/// The example the meta-property is for: instances of a subclass are
/// instances of its class, but not as written.
#[test]
fn through_makes_subclass_instances_indirect() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "parent", "type:: property\n##inverse(children)")?;
    entity(
        &graph,
        "type",
        "type:: property\n##through(parent)\n##inverse(instances)",
    )?;
    let persons = entity(&graph, "Persons", "")?;
    let biblical = entity(&graph, "Biblical figures", "parent:: Persons")?;
    let ada = entity(&graph, "Ada", "type:: Persons")?;
    let moses = entity(&graph, "Moses", "type:: Biblical figures")?;
    let index = Index::build(&graph)?;

    assert_eq!(targets(&index, moses, "type"), [biblical, persons].into());
    let from: Vec<_> = index
        .effective_values(moses, "type")
        .into_iter()
        .map(|i| i.from)
        .collect();
    assert_eq!(from, [None, Some(biblical)], "written on the subclass");
    assert_eq!(index.inverse("instances", persons, true), [ada]);
    assert_eq!(
        index
            .inverse("instances", persons, false)
            .into_iter()
            .collect::<BTreeSet<_>>(),
        [ada, moses].into()
    );
    assert_eq!(
        found(&index, "#instances(Moses)"),
        ["Biblical figures", "Persons"]
    );
    assert_eq!(found(&index, "#type(Persons)"), ["Ada", "Moses"]);
    assert_eq!(index.through_children("type", persons), [biblical]);
    assert_eq!(index.through_children("Type", biblical), []);
    assert_eq!(index.through_children("parent", persons), []);
    Ok(())
}

/// A reference property's items are the same written with or without
/// brackets, and only a reference property is read that way.
#[test]
fn reference_items_need_no_brackets() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "knows", "##value-type(ref)")?;
    let jane = entity(&graph, "Jane", "")?;
    let smith = entity(&graph, "Smith, John", "")?;
    let bare = entity(&graph, "bare", "knows:: Jane, [[Smith, John]]")?;
    let listed = entity(&graph, "listed", "knows:: [Jane, [[Smith, John]]]")?;
    let bracketed = entity(&graph, "bracketed", "knows:: [[Jane]], [[Smith, John]]")?;
    let text = entity(&graph, "text", "note:: Jane, [[Smith, John]]")?;
    let index = Index::build(&graph)?;

    for who in [bare, listed, bracketed] {
        assert_eq!(index.effective_values(who, "knows").len(), 2);
        assert_eq!(targets(&index, who, "knows"), [jane, smith].into());
    }
    let one = index.effective_values(text, "note");
    assert_eq!(one.len(), 1, "text is not split: {one:?}");
    assert_eq!(one[0].target, None);
    Ok(())
}

/// A reference property's bare names are links like any other: they are
/// backlinks, and a name nobody has made is a mention, as with brackets.
#[test]
fn bare_reference_items_are_links() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "knows", "##value-type(ref)")?;
    let jane = entity(&graph, "Jane", "")?;
    let bare = entity(&graph, "bare", "knows:: Jane, Nobody")?;
    let bracketed = entity(&graph, "bracketed", "knows:: [[Jane]], [[Nobody]]")?;
    let text = entity(&graph, "text", "note:: Jane, Somebody")?;
    let index = Index::build(&graph)?;

    let from = |target| -> Vec<_> {
        index
            .backlinks(target)
            .iter()
            .map(|b| index.entity_of(b.source).unwrap())
            .collect()
    };
    assert_eq!(from(jane), [bare, bracketed], "{:?}", from(jane));
    let nobody: Vec<_> = index
        .mention("Nobody")
        .iter()
        .map(|m| index.entity_of(m.source).unwrap())
        .collect();
    assert_eq!(nobody, [bare, bracketed]);
    assert!(
        index.mention("Somebody").is_empty() && !from(jane).contains(&text),
        "only a reference property is read that way"
    );
    Ok(())
}

/// Inheriting doesn't carry the inheriting property itself unless it is
/// transitive, nor what identifies an entity.
#[test]
fn what_is_not_inherited() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "kind of", "type:: property\n##inherits")?;
    entity(
        &graph,
        "plant",
        "kind of:: living thing\nalias:: flora\ntitle:: Plants\nleaves:: yes\nfavourite:: true",
    )?;
    let tree = entity(&graph, "tree", "kind of:: plant")?;
    entity(&graph, "living thing", "")?;
    let index = Index::build(&graph)?;
    let keys: Vec<_> = index.effective_properties(tree).into_keys().collect();
    assert_eq!(keys, ["kind of", "leaves"]);
    Ok(())
}

/// A value an entity has from another is one it has: it isn't flagged as
/// lacking what a query finds it by. Only what it writes can be too many.
#[test]
fn inherited_values_count_towards_the_fewest_and_not_the_most() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "supertype", "##transitive\n##inherits")?;
    entity(
        &graph,
        "kingdom",
        "##applies-to(#species)\n##cardinality(1)",
    )?;
    entity(
        &graph,
        "tree",
        "supertype:: plant\n#species\nkingdom:: Plantae",
    )?;
    entity(&graph, "plant", "supertype:: thing")?;
    entity(&graph, "thing", "")?;
    let oak = entity(&graph, "Oak", "#species\nsupertype:: tree")?;
    let stray = entity(&graph, "Stray", "#species")?;
    let torn = entity(&graph, "Torn", "#species\nkingdom:: [Plantae, Fungi]")?;
    let index = Index::build(&graph)?;

    assert_eq!(found(&index, "#kingdom(Plantae)"), ["Oak", "Torn", "tree"]);
    assert_eq!(targets(&index, oak, "supertype").len(), 3);
    assert_eq!(index.flags(oak), []);
    let counts = |id| {
        let flags = index.flags(id).into_iter();
        flags
            .map(|flag| match flag {
                Flag::Cardinality { key, count, .. } => (key, count),
                flag => panic!("{flag:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(counts(stray), [("kingdom".to_owned(), 0)]);
    assert_eq!(counts(torn), [("kingdom".to_owned(), 2)]);
    Ok(())
}

/// An entity is a direct inverse if any property with the label refers to
/// it as written, even if another reaches it only transitively.
#[test]
fn inverse_labels_shared() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "parent",
        "type:: property\n##transitive\n##inverse(children)",
    )?;
    entity(&graph, "guardian", "type:: property\n##inverse(children)")?;
    let grandma = entity(&graph, "Grandma", "")?;
    let mum = entity(&graph, "Mum", "parent:: Grandma")?;
    let kid = entity(&graph, "Kid", "parent:: Mum\nguardian:: Grandma")?;
    let index = Index::build(&graph)?;
    assert_eq!(index.inverse("children", grandma, true), [mum, kid]);
    assert_eq!(index.inverse("children", mum, true), [kid]);
    Ok(())
}

#[test]
fn symmetric() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "sibling", "type:: property\n##symmetric")?;
    let ann = entity(&graph, "Ann", "sibling:: Bob")?;
    let bob = entity(&graph, "Bob", "")?;
    let index = Index::build(&graph)?;
    assert_eq!(targets(&index, bob, "sibling"), [ann].into());
    assert_eq!(found(&index, "#sibling(Ann)"), ["Bob"]);
    assert_eq!(found(&index, "#sibling(Bob)"), ["Ann"]);
    Ok(())
}

/// Values match by text, by the name or alias of the entity they refer to,
/// or by what a nested query finds of it.
#[test]
fn values_in_queries() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "Scotland", "type:: country\nalias:: Alba")?;
    entity(&graph, "Lothian", "type:: region")?;
    entity(&graph, "Edinburgh", "in:: [[Scotland]]\nrating:: 5")?;
    entity(&graph, "Leith", "in:: [[Lothian]]\nrating:: 4")?;
    entity(&graph, "Nowhere", "in:: [[Atlantis]]\nrating:: 3")?;
    entity(&graph, "Flag", "colour:: Scotland")?;
    entity(&graph, "Twin", "rating:: 1")?;
    entity(&graph, "Twin", "rating:: 2")?;
    let index = Index::build(&graph)?;
    assert_eq!(
        found(&index, "#colour(#type(country))"),
        [] as [&str; 0],
        "bare text refers to nothing in a text property"
    );
    assert_eq!(found(&index, "#colour(Scotland)"), ["Flag"]);
    assert_eq!(
        found(&index, "[[Twin]]"),
        ["Twin", "Twin"],
        "an ambiguous link finds all"
    );
    assert_eq!(found(&index, "#rating((4 | 5) ~ 4)"), ["Edinburgh"]);
    assert_eq!(
        found(&index, "#rating(4 & 5)"),
        [] as [&str; 0],
        "one value that is both"
    );
    assert_eq!(found(&index, "#rating(5)"), ["Edinburgh"]);
    assert_eq!(found(&index, "#rating(4 | 5)"), ["Edinburgh", "Leith"]);
    assert_eq!(
        found(&index, "#rating(~3)"),
        ["Edinburgh", "Leith", "Twin", "Twin"]
    );
    assert_eq!(found(&index, "#in(alba)"), ["Edinburgh"]);
    assert_eq!(
        found(&index, "#in([[Scotland#type(country)]])"),
        ["Edinburgh"]
    );
    assert_eq!(found(&index, "#in(#type(country))"), ["Edinburgh"]);
    assert_eq!(
        found(&index, "#in(#type(country) | #type(region))"),
        ["Edinburgh", "Leith"]
    );
    assert_eq!(
        found(&index, "#in(Atlantis)"),
        ["Nowhere"],
        "by text, with nothing to refer to"
    );
    assert_eq!(found(&index, "[[Alba]] | Leith"), ["Leith", "Scotland"]);
    Ok(())
}

#[test]
fn flags() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "born in",
        "type:: property\n##values(#type(place))\n##applies-to(#type(person))\n##cardinality(1)\n##inverse(births)",
    )?;
    entity(&graph, "rating", "type:: property\n##value-type(number)")?;
    entity(&graph, "Paris", "type:: place")?;
    entity(&graph, "Bob", "type:: dog")?;
    let ann = entity(
        &graph,
        "Ann",
        "type:: person\nborn in:: [Paris, Bob]\nrating:: lots",
    )?;
    let cat = entity(&graph, "Cat", "type:: person")?;
    let dog = entity(&graph, "Rex", "type:: dog\nborn in:: Paris")?;
    // Two of a name: neither defines a property, so the line means nothing.
    let stray = entity(&graph, "Stray", "##transitive")?;
    entity(&graph, "Stray", "")?;
    let births = entity(&graph, "births", "type:: property")?;
    let odd = entity(
        &graph,
        "odd",
        "type:: property\n##colour(red)\n##cardinality(lots)",
    )?;
    let index = Index::build(&graph)?;

    let bob = index.named("Bob")[0];
    let ann_flags = index.flags(ann);
    assert!(
        matches!(&ann_flags[0], Flag::Mismatch { at, .. } if at.key == "rating"),
        "{ann_flags:?}"
    );
    assert_eq!(
        ann_flags[1..],
        [
            Flag::NotInValues {
                key: "born in".into(),
                target: bob
            },
            Flag::Cardinality {
                key: "born in".into(),
                count: 2,
                allowed: Cardinality {
                    min: 1,
                    max: Some(1)
                }
            },
        ]
    );
    assert_eq!(
        index.flags(cat),
        [Flag::Cardinality {
            key: "born in".into(),
            count: 0,
            allowed: Cardinality {
                min: 1,
                max: Some(1)
            }
        }],
        "a property it applies to and doesn't have"
    );
    assert_eq!(
        index.flags(dog),
        [Flag::NotApplicable {
            key: "born in".into()
        }]
    );
    assert_eq!(index.flags(stray), [Flag::MetaOutsideProperty]);
    assert_eq!(
        index.flags(births),
        [Flag::InverseClash {
            label: "births".into(),
            property: "born in".into()
        }]
    );
    let odd_flags = index.flags(odd);
    assert!(
        matches!(&odd_flags[..], [Flag::UnknownMeta { key }, Flag::BadMeta { key: c, .. }] if key == "colour" && c == "cardinality"),
        "{odd_flags:?}"
    );
    Ok(())
}

/// A property entity's meta-properties override a built-in schema.
#[test]
fn builtins_can_be_overridden() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "title",
        "type:: property\n##value-type(number)\n##cardinality(*)",
    )?;
    let index = Index::build(&graph)?;
    let title = index.schema("Title");
    assert_eq!(
        (title.value_types.clone(), title.cardinality),
        (ValueTypes::one(ValueType::Number), Cardinality::ANY)
    );
    assert_eq!(
        index.schema("favourite").value_types,
        ValueTypes::one(ValueType::Boolean)
    );
    Ok(())
}

/// `##tag` is for any entity, a property's included, and says nothing about
/// the property. It needs a value.
#[test]
fn tag_lines_are_flagged_only_when_they_have_no_value() -> Result<()> {
    let graph = Graph::new();
    let tagged = entity(&graph, "Tagged", "##tag:: [a, b]")?;
    let bare = entity(&graph, "Bare", "##tag\n##tag(x)")?;
    let property = entity(
        &graph,
        "rating",
        "type:: property\n##tag:: [kind]\n##value-type(number)",
    )?;
    graph.commit();
    let index = Index::build(&graph)?;
    assert_eq!(index.flags(tagged), []);
    let missing = Flag::BadMeta {
        key: "tag".into(),
        message: "needs a value: ##tag:: [a, b]".into(),
    };
    assert_eq!(index.flags(bare), [missing.clone(), missing]);
    assert_eq!(index.flags(property), [], "not an unknown meta-property");
    assert_eq!(
        index.schema("rating").value_types,
        ValueTypes::one(ValueType::Number),
        "the rest of its schema is read"
    );
    Ok(())
}

/// `##journal` is for any entity, and is flagged when it can't be read, so
/// that what is flagged is exactly what isn't read as a day.
#[test]
fn journal_lines_are_flagged_when_they_are_not_a_day() -> Result<()> {
    let graph = Graph::new();
    let day = entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    let bare = entity(&graph, "Bare", "##journal")?;
    let soon = entity(&graph, "Soon", "##journal(soon)")?;
    let twice = entity(
        &graph,
        "2026-10-27",
        "##journal(2026-10-27)\n##journal(2026-10-28)",
    )?;
    let property = entity(
        &graph,
        "rating",
        "type:: property\n##journal(soon)\n##value-type(number)",
    )?;
    graph.commit();
    let index = Index::build(&graph)?;
    let bad = |message: &str| Flag::BadMeta {
        key: "journal".into(),
        message: message.into(),
    };
    assert_eq!(index.flags(day), []);
    assert_eq!(
        index.flags(bare),
        [bad("needs a day: ##journal(2026-10-25)")]
    );
    assert_eq!(
        index.flags(soon),
        [bad("must be a day written like 2026-10-25")]
    );
    assert_eq!(
        index.flags(twice),
        [bad("an entity is the journal of one day only")]
    );
    assert_eq!(
        index.flags(property),
        [bad("must be a day written like 2026-10-25")],
        "flagged for its date, not as an unknown meta-property"
    );
    assert_eq!(
        index.schema("rating").value_types,
        ValueTypes::one(ValueType::Number)
    );
    Ok(())
}

/// A page that isn't named for its day is not that day's journal, so it is
/// not folded into it: neither title is lost, and the page says why.
#[test]
fn a_page_not_named_for_its_day_is_not_merged_into_the_journal() -> Result<()> {
    let graph = Graph::new();
    let day = entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    let diary = entity(&graph, "Trip to Skye diary", "##journal(2026-10-25)")?;
    graph.commit();
    let index = Index::build(&graph)?;
    assert_eq!(index.journal("2026-10-25".parse().unwrap()), Some(day));
    assert_eq!(index.canonical(diary), diary);
    assert_eq!(index.named("Trip to Skye diary"), [diary]);
    assert_eq!(quiddity_core::merge_duplicates(&graph, &index, &[])?, 0);
    assert_eq!(
        index.flags(diary),
        [Flag::BadMeta {
            key: "journal".into(),
            message: "a journal is named for its day, so this page isn't merged into it".into(),
        }]
    );
    Ok(())
}

/// An entity is a property's entity because of its name and nothing else: no
/// `type`, and its `##` lines apply to the property of that name.
#[test]
fn an_entity_named_for_a_property_defines_it_by_name_alone() -> Result<()> {
    let graph = Graph::new();
    let rating = entity(&graph, "Rating", "##value-type(number)")?;
    let index = Index::build(&graph)?;
    assert_eq!(index.property_entity("rating"), Some(rating));
    assert_eq!(index.property_entity(" RATING "), Some(rating));
    assert!(index.defines_property(rating));
    assert_eq!(
        index.schema("rating").value_types,
        ValueTypes::one(ValueType::Number)
    );
    assert_eq!(
        index.schema("Rating").value_types,
        ValueTypes::one(ValueType::Number),
        "by key, however written"
    );
    assert!(index.flags(rating).is_empty());
    Ok(())
}

/// With two entities of a name there is no one entity to define the property,
/// and neither's `##` lines apply.
/// Some `##` lines say something of any entity, so are never out of place.
#[test]
fn tags_days_and_ids_belong_on_any_entity() -> Result<()> {
    let graph = Graph::new();
    let tagged = entity(&graph, "Tagged", "##tag(person)")?;
    let dated = entity(&graph, "Dated", "##journal(2026-01-02)")?;
    let named = entity(&graph, "Named", "##id(abc)")?;
    let index = Index::build(&graph)?;
    for id in [tagged, dated, named] {
        assert!(!index.flags(id).contains(&Flag::MetaOutsideProperty));
    }
    Ok(())
}

#[test]
fn a_name_two_entities_share_defines_nothing() -> Result<()> {
    let graph = Graph::new();
    let first = entity(&graph, "Twin", "##value-type(number)")?;
    entity(&graph, "Twin", "")?;
    let index = Index::build(&graph)?;
    assert_eq!(index.property_entity("twin"), None);
    assert!(!index.defines_property(first));
    assert_eq!(index.flags(first), [Flag::MetaOutsideProperty]);
    assert_ne!(
        index.schema("twin").value_types,
        ValueTypes::one(ValueType::Number)
    );
    Ok(())
}

/// An alias is a name too, so a renamed property entity keeps its key.
#[test]
fn a_property_entity_is_found_by_an_alias() -> Result<()> {
    let graph = Graph::new();
    let score = entity(&graph, "score", "alias:: rating")?;
    let index = Index::build(&graph)?;
    assert_eq!(index.property_entity("rating"), Some(score));
    assert_eq!(index.property_entity("score"), Some(score));
    assert!(index.defines_property(score));
    Ok(())
}

/// A link's qualifier is satisfied by an inherited value as a query is, so
/// `[[Job#class(Persons)]]` finds the Job that is a kind of person, and
/// not the one that isn't.
#[test]
fn qualifiers_see_inheritance() -> Result<()> {
    use quiddity_core::Resolution;
    use quiddity_core::syntax::{Link, Qualifier};

    let graph = Graph::new();
    entity(&graph, "parent", "type:: property\n##inherits")?;
    entity(&graph, "Persons", "class:: Persons")?;
    entity(&graph, "Biblical Figures", "parent:: Persons")?;
    let figure = entity(&graph, "Job", "parent:: Biblical Figures")?;
    let work = entity(&graph, "Job", "class:: Employment")?;
    let index = Index::build(&graph)?;

    let job = |key: &str, value: &str| Link {
        name: "Job".to_owned(),
        qualifiers: vec![Qualifier {
            key: key.to_owned(),
            value: Some(Value::Text(value.to_owned())),
        }],
    };
    assert_eq!(
        index.resolve(&job("class", "Persons")),
        Resolution::Unique(figure),
        "inherited through two levels"
    );
    assert_eq!(
        index.resolve(&job("class", "Employment")),
        Resolution::Unique(work),
        "written values still match"
    );
    assert_eq!(
        index.resolve(&job("class", "Places")),
        Resolution::Missing,
        "and an inherited value that isn't wanted doesn't"
    );
    Ok(())
}

/// The day an entity is of, by name.
fn date_of(index: &Index, name: &str) -> Option<String> {
    let id = index.named(name)[0];
    index.effective_date(id).map(|d| d.to_string())
}

#[test]
fn date_for_gives_an_entity_its_day() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "class", "type:: property")?;
    entity(
        &graph,
        "on-date",
        "type:: property\n##date-for(#class(Sermon))",
    )?;
    entity(&graph, "Sermon", "")?;
    entity(&graph, "Advent", "class:: Sermon\non-date:: 2026-11-27")?;
    entity(
        &graph,
        "Timed",
        "class:: Sermon\non-date:: 2026-11-28T09:30:00+01:00",
    )?;
    entity(
        &graph,
        "Both",
        "class:: Sermon\non-date:: [2026-11-27, 2026-12-04]",
    )?;
    entity(
        &graph,
        "Same",
        "class:: Sermon\non-date:: [2026-11-27, 2026-11-27]",
    )?;
    entity(&graph, "None", "class:: Sermon")?;
    entity(&graph, "Garbled", "class:: Sermon\non-date:: soon")?;
    entity(&graph, "Meeting", "on-date:: 2026-11-27")?;
    let index = Index::build(&graph)?;
    let day = |name| date_of(&index, name);
    assert_eq!(day("Advent").as_deref(), Some("2026-11-27"));
    assert_eq!(day("Timed").as_deref(), Some("2026-11-28"), "as written");
    assert_eq!(day("Same").as_deref(), Some("2026-11-27"), "one day, twice");
    assert_eq!(day("Both"), None, "two days is no day");
    assert_eq!(day("None"), None);
    assert_eq!(day("Garbled"), None);
    assert_eq!(day("Meeting"), None, "the query doesn't find it");
    Ok(())
}

#[test]
fn a_journal_is_of_its_own_day() -> Result<()> {
    let graph = Graph::new();
    quiddity_core::create_journal(&graph, "2026-11-27".parse().unwrap())?;
    let index = Index::build(&graph)?;
    assert_eq!(date_of(&index, "2026-11-27").as_deref(), Some("2026-11-27"));
    Ok(())
}

/// The names of the entities whose properties block links to `name`, by
/// backlinks, in order.
fn linked_from(index: &Index, name: &str) -> Vec<String> {
    let target = index.named(name)[0];
    index
        .backlinks(target)
        .iter()
        .map(|b| {
            index
                .entity(index.entity_of(b.source).unwrap())
                .unwrap()
                .name
                .clone()
        })
        .collect()
}

#[test]
fn a_day_is_a_backlink_on_that_day_of_every_year() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "birthday", "type:: property\n##value-type(day)")?;
    entity(&graph, "born", "type:: property\n##value-type(anniversary)")?;
    for day in [
        "2025-03-01",
        "2026-03-01",
        "2026-03-02",
        "2027-02-28",
        "2028-02-28",
        "2028-02-29",
    ] {
        quiddity_core::create_journal(&graph, day.parse().unwrap())?;
    }
    entity(&graph, "Ada", "birthday:: March 1")?;
    entity(&graph, "Grace", "born:: 1906-12-09\nbirthday:: soon")?;
    entity(&graph, "Bede", "born:: 1984-03-01")?;
    entity(&graph, "Leap", "birthday:: [29 Feb, 2nd March]")?;
    entity(&graph, "Linked", "born:: [[2025-03-01]]")?;
    let index = Index::build(&graph)?;
    let on = |day| linked_from(&index, day);
    assert_eq!(on("2025-03-01"), ["Ada", "Bede", "Linked"]);
    assert_eq!(on("2026-03-01"), ["Ada", "Bede", "Linked"]);
    assert_eq!(on("2026-03-02"), ["Leap"]);
    assert_eq!(on("2027-02-28"), ["Leap"], "no 29th that year");
    assert_eq!(on("2028-02-28"), Vec::<String>::new());
    assert_eq!(on("2028-02-29"), ["Leap"]);
    Ok(())
}

#[test]
fn a_day_that_cannot_be_read_is_flagged() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "birthday", "type:: property\n##value-type(day)")?;
    entity(&graph, "Ada", "birthday:: 1/3")?;
    entity(&graph, "Bede", "birthday:: 1st Mar")?;
    let index = Index::build(&graph)?;
    let flags = |name| index.flags(index.named(name)[0]);
    assert!(matches!(flags("Ada").as_slice(), [Flag::Mismatch { .. }]));
    assert!(flags("Bede").is_empty());
    Ok(())
}

#[test]
fn a_date_is_a_backlink_on_its_own_day_only() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "opened", "type:: property\n##value-type(date)")?;
    entity(&graph, "seen", "type:: property\n##value-type(datetime)")?;
    for day in ["2026-10-25", "2026-10-26", "2027-10-25"] {
        quiddity_core::create_journal(&graph, day.parse().unwrap())?;
    }
    entity(&graph, "Plain", "opened:: 2026-10-25")?;
    entity(&graph, "Linked", "opened:: [[2026-10-25]]")?;
    entity(&graph, "Later", "opened:: [2026-10-26, 2027-10-25]")?;
    entity(&graph, "Stamped", "seen:: 2026-10-26T00:30:00+01:00")?;
    entity(&graph, "Compact", "seen:: 20261026T233000Z")?;
    entity(&graph, "Nonsense", "opened:: soon\nseen:: 2026-10-25")?;
    let index = Index::build(&graph)?;
    let on = |day| linked_from(&index, day);
    assert_eq!(on("2026-10-25"), ["Plain", "Linked"], "once each");
    assert_eq!(
        on("2026-10-26"),
        ["Later", "Stamped", "Compact"],
        "the day as written"
    );
    assert_eq!(on("2027-10-25"), ["Later"], "not every year");
    Ok(())
}

/// Each item of a union is read as the first member that reads it, so that
/// a date-like member keeps the backlinks it has on its own, and a flag says
/// every member it could have been.
#[test]
fn a_union_reads_each_item_as_the_first_member_that_fits() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "died",
        "type:: property\n##value-type(boolean | day | anniversary | date)",
    )?;
    for day in ["2025-03-01", "2026-03-01", "2026-03-02", "1984-03-01"] {
        quiddity_core::create_journal(&graph, day.parse().unwrap())?;
    }
    entity(&graph, "Alive", "died:: no")?;
    entity(&graph, "Annual", "died:: 1st March")?;
    entity(&graph, "Born", "died:: [yes, 1984-03-01]")?;
    entity(&graph, "Linked", "died:: [[2026-03-02]]")?;
    entity(&graph, "Unsure", "died:: soon")?;
    let index = Index::build(&graph)?;
    let on = |day| linked_from(&index, day);
    assert_eq!(on("2025-03-01"), ["Annual", "Born"]);
    assert_eq!(on("2026-03-01"), ["Annual", "Born"]);
    assert_eq!(
        on("2026-03-02"),
        ["Linked"],
        "a link to a journal is a date"
    );
    assert_eq!(
        on("1984-03-01"),
        ["Annual", "Born"],
        "a full date is an anniversary here, as it comes before `date`"
    );

    let flags = |name| index.flags(index.named(name)[0]);
    for fine in ["Alive", "Annual", "Born", "Linked"] {
        assert_eq!(flags(fine), [], "{fine}");
    }
    let unsure = flags("Unsure");
    let [Flag::Mismatch { mismatch, .. }] = unsure.as_slice() else {
        panic!("one mismatch");
    };
    assert_eq!(mismatch.expected, "boolean | day | anniversary | date");
    Ok(())
}

/// A union with `ref` reads the names in its text, and only an item that
/// isn't a member before it is one.
#[test]
fn a_union_with_ref_links_only_the_names() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "died", "type:: property\n##value-type(day | ref)")?;
    let place = entity(&graph, "Iona", "")?;
    let who = entity(&graph, "Columba", "died:: 9th June, Iona")?;
    let index = Index::build(&graph)?;
    assert_eq!(index.flags(who), []);
    let from: Vec<_> = index
        .backlinks(place)
        .iter()
        .map(|b| index.entity_of(b.source).unwrap())
        .collect();
    assert_eq!(from, [who]);
    assert!(index.mention("9th June").is_empty(), "a day is not a name");
    assert_eq!(targets(&index, who, "died"), BTreeSet::from([place]));
    Ok(())
}

#[test]
fn a_union_with_an_unknown_member_is_flagged() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "died",
        "type:: property\n##value-type(day | colour)",
    )?;
    let index = Index::build(&graph)?;
    assert!(matches!(
        index.flags(index.named("died")[0]).as_slice(),
        [Flag::BadMeta { .. }]
    ));
    assert_eq!(index.schema("died").value_types.to_string(), "text");
    Ok(())
}

/// A link to a journal is read as that day whichever way the list is
/// written, so `anniversary | ref` makes the same backlinks for both.
#[test]
fn a_union_reads_a_linked_journal_whether_or_not_it_is_in_a_list() -> Result<()> {
    let graph = Graph::new();
    entity(
        &graph,
        "died",
        "type:: property\n##value-type(anniversary | ref)",
    )?;
    for day in ["1984-03-01", "2026-03-01"] {
        quiddity_core::create_journal(&graph, day.parse().unwrap())?;
    }
    entity(&graph, "Bare", "died:: [[1984-03-01]], Iona")?;
    entity(&graph, "Listed", "died:: [ [[1984-03-01]], Iona ]")?;
    let index = Index::build(&graph)?;
    assert_eq!(linked_from(&index, "2026-03-01"), ["Bare", "Listed"]);
    Ok(())
}

/// A link to a journal is a day for a `date` and for an `anniversary`, each
/// alone, but not for a property that is neither.
#[test]
fn a_link_to_a_journal_is_a_date_or_an_anniversary_and_nothing_else() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "opened", "type:: property\n##value-type(date)")?;
    entity(&graph, "born", "type:: property\n##value-type(anniversary)")?;
    entity(&graph, "noted", "type:: property\n##value-type(number)")?;
    quiddity_core::create_journal(&graph, "2026-10-25".parse().unwrap())?;
    entity(&graph, "Dated", "opened:: [[2026-10-25]]")?;
    entity(&graph, "Annual", "born:: [[2026-10-25]]")?;
    entity(&graph, "Counted", "noted:: [[2026-10-25]]")?;
    let index = Index::build(&graph)?;
    let flags = |name| index.flags(index.named(name)[0]);
    assert_eq!(flags("Dated"), []);
    assert_eq!(flags("Annual"), []);
    assert!(matches!(
        flags("Counted").as_slice(),
        [Flag::Mismatch { .. }]
    ));
    Ok(())
}

/// A value that is read as something other than it looks like is flagged,
/// since the text itself is never refused.
#[test]
fn values_that_are_not_what_they_look_like_are_flagged() -> Result<()> {
    let graph = Graph::new();
    let page = entity(
        &graph,
        "Page",
        "colours:: [red, blue (pale]\nshades:: [red, blue]\n\
         type:: #person, see [[Jane]], ((abc)) too, [[plant]], animal",
    )?;
    let note = graph.create_block(Some(page), None, "sizes:: [s, m (tall]")?;
    let index = Index::build(&graph)?;
    let at = |key: &str| PropertyAt {
        key: key.into(),
        nth: 0,
    };
    let odd = |name: &str| Flag::OddName {
        at: at("type"),
        name: name.into(),
    };
    assert_eq!(
        index.flags(page),
        [
            odd("#person"),
            odd("see [[Jane]]"),
            odd("((abc)) too"),
            Flag::BrokenList { at: at("colours") },
        ]
    );
    // Text that nothing says is a reference is only text.
    graph.set_text(note, "a note")?;
    let first = graph.children(page)[0];
    graph.set_text(first, "colours:: #red, see [[Jane]]")?;
    assert_eq!(Index::build(&graph)?.flags(page), []);
    Ok(())
}

mod contact {
    use super::*;
    use quiddity_core::contact::{ContactField, ContactMapping};

    fn mapping(field: ContactField, label: Option<&str>) -> ContactMapping {
        ContactMapping {
            field,
            label: label.map(str::to_owned),
        }
    }

    /// A property entity's `##contact` line is its schema's mapping, and
    /// the index lists the properties that have one by the name they are
    /// given, so that a new value can be written under it.
    #[test]
    fn contact_lines_map_properties() -> Result<()> {
        let graph = Graph::new();
        entity(&graph, "mobile", "type:: property\n##contact(phone:mobile)")?;
        entity(&graph, "cell", "alias:: handset\n##contact(Phone)")?;
        entity(&graph, "nick", "##value-type(text)")?;
        let index = Index::build(&graph)?;
        assert_eq!(
            index.schema("mobile").contact,
            Some(mapping(ContactField::Phone, Some("mobile")))
        );
        assert_eq!(
            index.schema("handset").contact,
            Some(mapping(ContactField::Phone, None)),
            "an alias finds the schema too"
        );
        assert_eq!(index.schema("nick").contact, None);
        assert_eq!(
            index.contact_keys(),
            [
                ("cell".to_owned(), mapping(ContactField::Phone, None)),
                (
                    "mobile".to_owned(),
                    mapping(ContactField::Phone, Some("mobile"))
                ),
            ],
            "each property once, by its own name"
        );
        Ok(())
    }

    #[test]
    fn unreadable_contact_lines_are_flagged() -> Result<()> {
        let graph = Graph::new();
        let bad = entity(&graph, "fax", "##contact(fax)")?;
        let none = entity(&graph, "tel", "##contact")?;
        let index = Index::build(&graph)?;
        assert_eq!(index.schema("fax").contact, None);
        assert!(index.contact_keys().is_empty());
        for id in [bad, none] {
            assert!(
                index
                    .flags(id)
                    .iter()
                    .any(|f| matches!(f, Flag::BadMeta { key, .. } if key == "contact")),
                "{:?}",
                index.flags(id)
            );
        }
        Ok(())
    }
}

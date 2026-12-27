use proptest::prelude::*;

use super::*;
use crate::tests::view_with;
use quiddity_core::syntax::Value;

fn text(s: &str) -> Option<Value> {
    Some(Value::Text(s.to_owned()))
}

fn aliased(aliases: &[&str]) -> Option<Value> {
    Some(Value::List(
        aliases.iter().map(|a| Value::Text((*a).into())).collect(),
    ))
}

/// The id of the properties block of the first entity with this title.
fn properties_block(v: &View, title: &str) -> String {
    let id = v
        .entities()
        .unwrap()
        .into_iter()
        .find(|e| e.title == title)
        .unwrap()
        .id;
    let entity = v.entity(&id).unwrap();
    entity
        .blocks
        .iter()
        .find(|b| b.properties_block)
        .unwrap()
        .id
        .clone()
}

fn keys(v: &View, title: &str) -> Vec<String> {
    let block = properties_block(v, title);
    v.suggest_properties(&block, 20)
        .unwrap()
        .into_iter()
        .map(|s| s.key)
        .collect()
}

fn links(choices: &[LinkChoice]) -> Vec<(&str, &str)> {
    choices
        .iter()
        .map(|c| (c.entity.title.as_str(), c.link.as_str()))
        .collect()
}

#[test]
fn an_ambiguous_link_offers_each_entity_it_could_mean() {
    let v = view_with(|g| {
        g.create_entity("Mercury", &[("type", text("planet"))])
            .unwrap();
        g.create_entity("Mercury", &[("type", text("element"))])
            .unwrap();
    });
    let choices = v.link_choices("Mercury").unwrap();
    let mut got: Vec<_> = links(&choices).into_iter().map(|(_, l)| l).collect();
    got.sort_unstable();
    assert_eq!(got, ["Mercury#type(element)", "Mercury#type(planet)"]);
    assert!(choices.iter().all(|c| c.written && !c.alias));
    assert!(choices.iter().all(|c| !c.properties.is_empty()));
}

#[test]
fn a_qualified_link_that_is_still_ambiguous_offers_only_what_it_reaches() {
    let v = view_with(|g| {
        g.create_entity(
            "Mercury",
            &[("type", text("planet")), ("kind", text("inner"))],
        )
        .unwrap();
        g.create_entity(
            "Mercury",
            &[("type", text("planet")), ("kind", text("outer"))],
        )
        .unwrap();
        g.create_entity("Mercury", &[("type", text("element"))])
            .unwrap();
    });
    let choices = v.link_choices("Mercury#type(planet)").unwrap();
    // Each planet is offered by its kind, or by its type and then its kind.
    assert_eq!(choices.len(), 4);
    let mut entities: Vec<_> = choices.iter().map(|c| c.entity.id.as_str()).collect();
    entities.sort_unstable();
    entities.dedup();
    assert_eq!(entities.len(), 2, "the element is not offered");
    assert!(
        choices
            .iter()
            .all(|c| c.link.starts_with("Mercury#kind(") || c.link.contains("planet"))
    );
}

#[test]
fn a_link_offers_the_title_and_each_alias_of_its_entity() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane Doe",
            &[("alias", aliased(&["Jane", "JD", "jane doe"]))],
        )
        .unwrap();
    });
    let choices = v.link_choices("JD").unwrap();
    let got: Vec<_> = choices
        .iter()
        .map(|c| (c.name.as_str(), c.alias, c.written))
        .collect();
    // The title first; "jane doe" is the title as names are compared.
    assert_eq!(
        got,
        [
            ("Jane Doe", false, false),
            ("Jane", true, false),
            ("JD", true, true)
        ]
    );
}

#[test]
fn an_alias_shared_with_another_entity_needs_qualifiers() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane Doe",
            &[("alias", text("Jane")), ("type", text("person"))],
        )
        .unwrap();
        g.create_entity("Jane", &[("type", text("band"))]).unwrap();
    });
    let choices = v.link_choices("Jane Doe").unwrap();
    assert_eq!(
        links(&choices),
        [
            ("Jane Doe", "Jane Doe"),
            // Both rule the band out. The type is on both entities, and the
            // alias on only one, so the type comes first.
            ("Jane Doe", "Jane#type(person)"),
            ("Jane Doe", "Jane#alias(Jane)")
        ]
    );
}

/// A key every candidate shares tells nobody apart, so it is no part of any
/// way of writing a link.
#[test]
fn a_key_that_rules_nobody_out_qualifies_nothing() {
    let v = view_with(|g| {
        // Three, so that there is room in a way for a second qualifier.
        for born in ["1970", "1980", "1990"] {
            g.create_entity("Jane", &[("type", text("person")), ("born", text(born))])
                .unwrap();
        }
    });
    let choices = v.link_choices("Jane").unwrap();
    assert_eq!(
        links(&choices),
        [
            ("Jane", "Jane#born(1970)"),
            ("Jane", "Jane#born(1980)"),
            ("Jane", "Jane#born(1990)")
        ]
    );
}

/// An alias that is a block reference isn't looked up as a link writes it, so
/// the link written from it can go to another entity: it is not offered.
#[test]
fn a_link_that_goes_to_another_entity_is_not_offered() {
    let v = view_with(|g| {
        g.create_entity("Ann", &[("alias", Some(Value::BlockRef("Abc".into())))])
            .unwrap();
        // It has an alias too, so no property tells the two apart.
        g.create_entity("((abc))", &[("alias", text("other"))])
            .unwrap();
    });
    let choices = v.link_choices("Ann").unwrap();
    assert_eq!(links(&choices), [("Ann", "Ann")]);
}

#[test]
fn a_link_to_nowhere_offers_nothing() {
    let v = view_with(|g| {
        g.create_entity("Loro", &[]).unwrap();
    });
    assert!(v.link_choices("Nothing").unwrap().is_empty());
    assert!(v.link_choices("").is_err(), "not a link at all");
}

#[test]
fn a_name_with_a_line_break_is_offered_on_one_line() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane Doe",
            &[("alias", Some(Value::Text("Jane\nDoe Jr".into())))],
        )
        .unwrap();
    });
    let choices = v.link_choices("Jane Doe").unwrap();
    assert!(choices.iter().all(|c| !c.link.contains('\n')));
    assert!(choices.iter().any(|c| c.link == "Jane Doe Jr"));
}

#[test]
fn entities_nothing_tells_apart_are_not_offered_as_choices() {
    let v = view_with(|g| {
        g.create_entity("Twin", &[("type", text("same"))]).unwrap();
        g.create_entity("Twin", &[("type", text("same"))]).unwrap();
    });
    assert!(v.link_choices("Twin").unwrap().is_empty());
}

#[test]
fn missing_properties_are_offered_by_how_much_the_block_resembles_others() {
    let v = view_with(|g| {
        // People have a birthday and an employer; places have a country.
        for name in ["Ann", "Bob", "Cy"] {
            g.create_entity(
                name,
                &[
                    ("type", text("person")),
                    ("birthday", text("1990")),
                    ("employer", text("Acme")),
                ],
            )
            .unwrap();
        }
        for name in ["Rome", "Oslo", "Lima", "Kyiv"] {
            g.create_entity(name, &[("type", text("place")), ("country", text("X"))])
                .unwrap();
        }
        g.create_entity("Dee", &[("type", text("person"))]).unwrap();
    });
    // Places outnumber people, but Dee says she is a person.
    assert_eq!(keys(&v, "Dee"), ["birthday", "employer", "country"]);
}

#[test]
fn a_block_with_one_property_is_offered_the_most_used_other_keys() {
    let v = view_with(|g| {
        g.create_entity("A", &[("rare", text("1"))]).unwrap();
        g.create_entity("B", &[("common", text("1"))]).unwrap();
        g.create_entity("C", &[("common", text("2"))]).unwrap();
        g.create_entity("D", &[("x", text("1"))]).unwrap();
    });
    assert_eq!(keys(&v, "D"), ["common", "rare"]);
}

#[test]
fn a_matching_value_counts_for_more_than_a_matching_key() {
    let v = view_with(|g| {
        // Two share the key `type` with other values and have `a`; one
        // shares the value and has `b`.
        for name in ["P", "Q"] {
            g.create_entity(name, &[("type", text("other")), ("a", text("1"))])
                .unwrap();
        }
        g.create_entity("S", &[("type", text("mine")), ("b", text("1"))])
            .unwrap();
        g.create_entity("Me", &[("type", text("mine"))]).unwrap();
    });
    // a: two entities of weight 1 + 10; b: one of weight 1 + 10 + 20, which is more.
    assert_eq!(keys(&v, "Me"), ["b", "a"]);
}

#[test]
fn only_a_properties_block_has_suggestions() {
    let v = view_with(|g| {
        let page = g.create_entity("A", &[("k", text("v"))]).unwrap();
        g.create_entity("B", &[("other", text("v"))]).unwrap();
        g.create_block(Some(page), None, "prose").unwrap();
    });
    let id = v
        .entities()
        .unwrap()
        .into_iter()
        .find(|e| e.title == "A")
        .unwrap()
        .id;
    let prose = v
        .entity(&id)
        .unwrap()
        .blocks
        .iter()
        .find(|b| !b.properties_block)
        .unwrap()
        .id
        .clone();
    assert!(v.suggest_properties(&prose, 5).unwrap().is_empty());
    assert!(v.suggest_properties("junk", 5).is_err());
}

#[test]
fn the_limit_caps_the_list() {
    let v = view_with(|g| {
        g.create_entity("A", &[("a", text("1"))]).unwrap();
        g.create_entity("B", &[("b", text("1")), ("c", text("1"))])
            .unwrap();
        g.create_entity("Me", &[("z", text("1"))]).unwrap();
    });
    let block = properties_block(&v, "Me");
    assert_eq!(v.suggest_properties(&block, 2).unwrap().len(), 2);
    assert_eq!(v.suggest_properties(&block, 0).unwrap().len(), 0);
}

proptest! {
    /// Whatever the graph holds, a suggestion is a key the block lacks, and
    /// none is offered twice.
    #[test]
    fn suggestions_are_new_keys_without_repeats(
        entities in prop::collection::vec(
            prop::collection::vec((0u8..5, 0u8..3), 1..4),
            1..8,
        ),
    ) {
        let key = |k: u8| format!("key{k}");
        let v = view_with(|g| {
            for (i, props) in entities.iter().enumerate() {
                let props: Vec<_> = props
                    .iter()
                    .map(|(k, val)| (key(*k), text(&format!("v{val}"))))
                    .collect();
                let props: Vec<_> = props.iter().map(|(k, val)| (k.as_str(), val.clone())).collect();
                g.create_entity(&format!("E{i}"), &props).unwrap();
            }
        });
        let own: Vec<String> = entities[0].iter().map(|(k, _)| key(*k)).collect();
        let got = keys(&v, "E0");
        for k in &got {
            prop_assert!(!own.contains(k), "{k} is already there");
        }
        let mut sorted = got.clone();
        sorted.sort();
        sorted.dedup();
        prop_assert_eq!(sorted.len(), got.len());
    }
}

#[test]
fn what_each_suggestion_counts_is_its_uses_and_its_weight() {
    let v = view_with(|g| {
        // `a` is had by one entity that shares a key: 1 + 10. `b` by ten that
        // share nothing: ten of 1 each. A key is worth a little more than
        // a stranger, so `a` comes first with fewer uses.
        g.create_entity("Alike", &[("type", text("x")), ("a", text("1"))])
            .unwrap();
        for i in 0..10 {
            g.create_entity(&format!("Stranger{i}"), &[("b", text("1"))])
                .unwrap();
        }
        g.create_entity("Me", &[("type", text("y"))]).unwrap();
    });
    let block = properties_block(&v, "Me");
    let got: Vec<_> = v
        .suggest_properties(&block, 5)
        .unwrap()
        .into_iter()
        .map(|s| (s.key, s.uses))
        .collect();
    assert_eq!(got, [("a".to_owned(), 1), ("b".to_owned(), 10)]);
}

#[test]
fn a_shared_value_is_worth_less_than_three_shared_keys() {
    let v = view_with(|g| {
        // `c` comes from one entity with the key and value: 1 + 10 + 20 = 31.
        // `d` from three with only the key: 3 * 11 = 33.
        g.create_entity("Same", &[("type", text("mine")), ("c", text("1"))])
            .unwrap();
        for i in 0..3 {
            g.create_entity(
                &format!("Other{i}"),
                &[("type", text("other")), ("d", text("1"))],
            )
            .unwrap();
        }
        g.create_entity("Me", &[("type", text("mine"))]).unwrap();
    });
    assert_eq!(keys(&v, "Me"), ["d", "c"]);
}

#[test]
fn a_key_a_bare_line_cannot_hold_is_offered_bracketed() {
    let v = view_with(|g| {
        g.create_entity("Other", &[("x:y", text("1")), ("plain", text("1"))])
            .unwrap();
        g.create_entity("Me", &[("type", text("a"))]).unwrap();
    });
    let block = properties_block(&v, "Me");
    let lines: Vec<_> = v
        .suggest_properties(&block, 5)
        .unwrap()
        .into_iter()
        .map(|s| (s.key, s.line))
        .collect();
    assert!(lines.contains(&("x:y".to_owned(), "[[x:y]]::".to_owned())));
    assert!(lines.contains(&("plain".to_owned(), "plain::".to_owned())));
}

#[test]
fn the_empty_block_add_properties_starts_is_offered_keys_but_no_other_empty_block_is() {
    let v = view_with(|g| {
        g.create_entity("Other", &[("kind", text("1"))]).unwrap();
        let page = g.create_entity("Me", &[]).unwrap();
        g.create_block(Some(page), None, "prose").unwrap();
        g.create_block(Some(page), None, "").unwrap();
        g.create_block(Some(page), Some(0), "").unwrap();
    });
    let id = v
        .entities()
        .unwrap()
        .into_iter()
        .find(|e| e.title == "Me")
        .unwrap()
        .id;
    let blocks: Vec<_> = v
        .entity(&id)
        .unwrap()
        .blocks
        .iter()
        .map(|b| b.id.clone())
        .collect();
    let empties: Vec<_> = blocks
        .iter()
        .filter(|b| v.block_text(b).unwrap().is_empty())
        .collect();
    // In document order: the first child is the one that was offered.
    assert_eq!(empties.len(), 2);
    assert_eq!(v.suggest_properties(empties[0], 5).unwrap().len(), 1);
    assert!(v.suggest_properties(empties[1], 5).unwrap().is_empty());
}

#[test]
fn nothing_is_offered_where_an_added_line_would_not_be_a_property() {
    let v = view_with(|g| {
        g.create_entity("Other", &[("kind", text("1"))]).unwrap();
        g.create_entity("Fenced", &[("type", text("a"))]).unwrap();
        g.create_entity("Plain", &[("type", text("a"))]).unwrap();
    });
    let fenced = properties_block(&v, "Fenced");
    let len = v.block_text(&fenced).unwrap().encode_utf16().count();
    v.splice_text(&fenced, len, 0, "\n```\ncode").unwrap();
    assert!(v.suggest_properties(&fenced, 5).unwrap().is_empty());
    let plain = properties_block(&v, "Plain");
    assert_eq!(v.suggest_properties(&plain, 5).unwrap().len(), 1);
    // Prose already in the block is stray, but it doesn't stop a property
    // being added after it.
    let len = v.block_text(&plain).unwrap().encode_utf16().count();
    v.splice_text(&plain, len, 0, "\nsome prose").unwrap();
    assert_eq!(v.suggest_properties(&plain, 5).unwrap().len(), 1);
}

#[test]
fn a_key_with_a_line_break_is_not_offered() {
    let v = view_with(|g| {
        g.create_entity("Other", &[("a\rb", text("1")), ("fine", text("1"))])
            .unwrap();
        g.create_entity("Me", &[("type", text("a"))]).unwrap();
    });
    assert_eq!(keys(&v, "Me"), ["fine"]);
}

#[test]
fn a_caret_on_an_alias_line_offers_its_aliases_but_not_the_title() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane",
            &[
                ("alias", aliased(&["Janey", "jane", "J  Doe"])),
                ("born", text("é1970")),
            ],
        )
        .unwrap();
    });
    let block = properties_block(&v, "Jane");
    let chosen = v.alias_choices(&block, 3).unwrap();
    assert_eq!(chosen.names, ["Janey", "J Doe"]);
    let jane = v
        .entities()
        .unwrap()
        .into_iter()
        .find(|e| e.title == "Jane");
    assert_eq!(chosen.entity, jane.unwrap().id);
    // The end of the line counts; the next line, which is no alias, doesn't.
    let end = v.block_text(&block).unwrap().find('\n').unwrap();
    assert_eq!(v.alias_choices(&block, end).unwrap().names.len(), 2);
    assert_eq!(
        v.alias_choices(&block, end + 3).unwrap(),
        AliasChoices::default()
    );
    assert_eq!(
        v.alias_names(&chosen.entity).unwrap(),
        ["Janey", "J Doe"],
        "all of them, for the title"
    );
}

#[test]
fn block_references_and_journals_offer_no_rename() {
    let v = view_with(|g| {
        g.create_entity(
            "Alpha",
            &[(
                "alias",
                Some(Value::List(vec![
                    Value::BlockRef("abc".into()),
                    Value::Text("Beta".into()),
                ])),
            )],
        )
        .unwrap();
        let day = g.create_entity("2026-12-12", &[]).unwrap();
        let src = g.create_entity("Source", &[]).unwrap();
        g.create_block(Some(src), None, "see [[Unwritten]]")
            .unwrap();
        g.create_block(Some(day), None, "##journal(2026-12-12)\nalias:: Holiday")
            .unwrap();
    });
    let block = properties_block(&v, "Alpha");
    let names = v.alias_choices(&block, 3).unwrap().names;
    assert_eq!(names, ["Beta"], "not ((abc)), which a swap can't replace");
    let day = properties_block(&v, "2026-12-12");
    let at = v.block_text(&day).unwrap().find("alias::").unwrap() + 3;
    assert_eq!(v.alias_choices(&day, at).unwrap(), AliasChoices::default());
    // An unwritten page, as a link to nowhere leads to, has none.
    assert!(v.alias_names("~Unwritten").unwrap().is_empty());
}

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
    assert_eq!(choices.len(), 2);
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
            // Greedy: the alias itself already rules the band out.
            ("Jane Doe", "Jane#alias(Jane)")
        ]
    );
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

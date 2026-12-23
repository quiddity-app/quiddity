use proptest::prelude::*;

use super::*;
use crate::Picked;
use crate::tests::view_with;
use quiddity_core::Resolution;
use quiddity_core::syntax::{Link, Value, parse_block};

/// Characters the matcher treats specially: both cases, a separator, digits
/// and punctuation, with a few that need more than one UTF-16 unit or byte.
fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            4 => prop::sample::select(vec!['a', 'b', 'c', 'd']),
            3 => prop::sample::select(vec!['A', 'B', 'C', 'D']),
            2 => Just(' '),
            1 => prop::sample::select(vec!['-', '1', '_', 'é', '🦀']),
        ],
        0..14,
    )
    .prop_map(|cs| cs.into_iter().collect())
}

fn is_subsequence(needle: &[char], haystack: &[char]) -> bool {
    let mut rest = haystack.iter();
    needle.iter().all(|n| rest.any(|h| h == n))
}

fn lower(s: &str) -> Vec<char> {
    fold(s).chars().collect()
}

/// What `ranges` pick out of `name`.
fn picked(name: &str, ranges: &[(usize, usize)]) -> String {
    let units: Vec<u16> = name.encode_utf16().collect();
    ranges
        .iter()
        .map(|&(s, e)| String::from_utf16(&units[s..e]).unwrap())
        .collect()
}

fn titles(hits: &[TitleHit]) -> Vec<&str> {
    hits.iter().map(|h| h.entity.title.as_str()).collect()
}

proptest! {
    #[test]
    fn a_name_matches_itself(name in text()) {
        prop_assume!(!name.trim().is_empty());
        prop_assert!(fuzzy_match(&name, &name).is_some());
    }

    /// Without capitals or spaces the query is just a subsequence, ignoring case.
    #[test]
    fn lower_case_queries_match_subsequences(
        query in "[a-d1é-]{0,5}", name in text(),
    ) {
        let expected = !query.is_empty()
            && is_subsequence(&lower(&query), &lower(&name));
        prop_assert_eq!(fuzzy_match(&query, &name).is_some(), expected);
    }

    /// A match says where: ascending, separate runs in the name that spell the
    /// query, whatever the name is made of.
    #[test]
    fn ranges_pick_out_the_query(query in text(), name in text()) {
        let Some(m) = fuzzy_match(&query, &name) else { return Ok(()); };
        let len = name.encode_utf16().count();
        let mut end = 0;
        for &(s, e) in &m.ranges {
            prop_assert!(end < s || (end == 0 && s == 0), "{:?}", m.ranges);
            prop_assert!(s < e && e <= len);
            end = e;
        }
        let typed: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
        let got = picked(&name, &m.ranges);
        prop_assert_eq!(lower(&got), lower(&typed.iter().collect::<String>()));
    }

    /// Capitals are the initials of words: typing them finds exactly those.
    #[test]
    fn capitals_match_word_starts(
        words in prop::collection::vec(("[a-z]{1,4}", any::<bool>()), 1..5),
    ) {
        let name = words
            .iter()
            .map(|(w, cap)| if *cap { w[..1].to_uppercase() + &w[1..] } else { w.clone() })
            .collect::<Vec<_>>()
            .join(" ");
        let query: String = words.iter().map(|(w, _)| w[..1].to_uppercase()).collect();
        let m = fuzzy_match(&query, &name).expect("initials match");
        let mut at = 0;
        let starts: Vec<usize> = words
            .iter()
            .map(|(w, _)| { let s = at; at += w.len() + 1; s })
            .collect();
        let got: Vec<usize> = m.ranges.iter().flat_map(|&(s, e)| s..e).collect();
        prop_assert_eq!(got, starts);
    }

    /// The same letters typed together beat them spread out.
    #[test]
    fn an_exact_match_beats_a_longer_name(name in "[a-d]{2,5}", extra in "[a-d]{1,3}") {
        let longer = format!("{name}{extra}");
        let exact = fuzzy_match(&name, &name).unwrap().score;
        prop_assert!(exact > fuzzy_match(&name, &longer).unwrap().score);
    }
}

#[test]
fn capitals_must_start_words() {
    assert!(fuzzy_match("QD", "Quiddity Design").is_some());
    assert!(fuzzy_match("QD", "Quiddity").is_none());
    assert!(fuzzy_match("qd", "Quiddity").is_some());
    // The same capital counts wherever it is, so an acronym finds itself.
    assert!(fuzzy_match("HTTP", "HTTP").is_some());
    assert!(fuzzy_match("HS", "HTTPServer").is_some());
    assert!(fuzzy_match("CA", "camelCaseData").is_none());
    assert!(fuzzy_match("CC", "camelCaseData").is_some());
}

#[test]
fn a_space_starts_a_word() {
    assert!(fuzzy_match("quid des", "Quiddity Design").is_some());
    assert!(fuzzy_match("quid ign", "Quiddity Design").is_none());
    assert!(fuzzy_match("  quid ", "Quiddity").is_some());
    assert!(fuzzy_match("   ", "Quiddity").is_none());
    assert!(fuzzy_match("", "Quiddity").is_none());
}

#[test]
fn ranges_are_in_utf16_units() {
    let m = fuzzy_match("crab", "🦀 Crab").unwrap();
    assert_eq!(m.ranges, vec![(3, 7)]);
    let m = fuzzy_match("ab", "a🦀b").unwrap();
    assert_eq!(m.ranges, vec![(0, 1), (3, 4)]);
}

#[test]
fn the_best_alignment_wins() {
    // The second "d" begins a word; the first doesn't.
    let m = fuzzy_match("qd", "Quiddity Design").unwrap();
    assert_eq!(m.ranges, vec![(0, 1), (9, 10)]);
    // Typed together beats scattered.
    let m = fuzzy_match("abc", "xaxbabc").unwrap();
    assert_eq!(m.ranges, vec![(4, 7)]);
}

#[test]
fn titles_rank_exact_then_prefix_then_word_then_scattered() {
    let v = view_with(|g| {
        for name in ["Reading Loro list", "Loro CRDT", "Loro", "Colour room"] {
            g.create_entity(name, &[]).unwrap();
        }
    });
    let hits = v.search_titles("loro", 10).unwrap();
    assert_eq!(
        titles(&hits),
        ["Loro", "Loro CRDT", "Reading Loro list", "Colour room"]
    );
    assert_eq!(hits[0].ranges, vec![(0, 4)]);
}

#[test]
fn titles_are_limited_and_ties_keep_title_order() {
    let v = view_with(|g| {
        for name in ["Bb", "Ba", "Bc"] {
            g.create_entity(name, &[]).unwrap();
        }
    });
    assert_eq!(
        titles(&v.search_titles("b", 10).unwrap()),
        ["Ba", "Bb", "Bc"]
    );
    assert_eq!(titles(&v.search_titles("b", 2).unwrap()), ["Ba", "Bb"]);
    // Around the number there are: the best are set aside for the limit
    // only when there are more than it asks for.
    for limit in [3, 4] {
        assert_eq!(
            titles(&v.search_titles("b", limit).unwrap()),
            ["Ba", "Bb", "Bc"],
            "limit {limit}"
        );
    }
    assert!(v.search_titles("b", 0).unwrap().is_empty());
    assert!(v.search_titles("zzz", 10).unwrap().is_empty());
}

#[test]
fn word_starts_are_found_in_every_style() {
    let starts = |s: &str| -> String {
        let chars: Vec<char> = s.chars().collect();
        let marks = word_starts(&chars);
        chars
            .iter()
            .zip(marks)
            .map(|(&c, m)| if m { c } else { '.' })
            .collect()
    };
    assert_eq!(starts("quiddity design"), "q........d.....");
    assert_eq!(starts("camelCase"), "c....C...");
    assert_eq!(starts("HTTPServer"), "H...S.....");
    assert_eq!(starts("ABC"), "A..");
    assert_eq!(starts("a1 b-2"), "a..b.2");
    assert_eq!(starts("-x"), ".x");
}

/// The scores themselves, built from the weights, so that each weight is
/// checked to do what it says without pinning the numbers.
#[test]
fn scores_add_up_from_their_parts() {
    let score = |q, n| fuzzy_match(q, n).unwrap().score;
    // One character: a match, at a word start, in the right case, at the start.
    assert_eq!(score("a", "a"), MATCH + WORD_START + SAME_CASE + PREFIX - 1);
    assert_eq!(score("a", "A"), MATCH + WORD_START + PREFIX - 1);
    // Typed together, then with a gap, then in the middle of a word.
    assert_eq!(
        score("ab", "ab"),
        2 * (MATCH + SAME_CASE) + WORD_START + PREFIX + ADJACENT - 2
    );
    assert_eq!(
        score("ab", "axb"),
        2 * (MATCH + SAME_CASE) + WORD_START + PREFIX - GAP - 3
    );
    assert_eq!(score("b", "ab"), MATCH + SAME_CASE - 2);
    assert_eq!(score("b", "a b"), MATCH + WORD_START + SAME_CASE - 3);
}

fn text_value(s: &str) -> Option<Value> {
    Some(Value::Text(s.to_owned()))
}

fn hit<'a>(hits: &'a [TitleHit], qualifiers: &str) -> &'a TitleHit {
    hits.iter()
        .find(|h| h.qualifiers == qualifiers)
        .unwrap_or_else(|| panic!("no hit with qualifiers {qualifiers:?}"))
}

#[test]
fn a_hit_lists_its_properties_once_each() {
    let v = view_with(|g| {
        g.create_entity(
            "Loro",
            &[
                ("type", text_value("library")),
                (
                    "tags",
                    Some(Value::List(vec![
                        Value::Text("crdt".into()),
                        Value::Text("rust".into()),
                    ])),
                ),
                ("draft", None),
            ],
        )
        .unwrap();
    });
    let hits = v.search_titles("loro", 10).unwrap();
    let props: Vec<_> = hits[0]
        .properties
        .iter()
        .map(|p| (p.key.as_str(), p.value.as_deref()))
        .collect();
    assert_eq!(
        props,
        [
            ("type", Some("library")),
            ("tags", Some("crdt, rust")),
            ("draft", None)
        ]
    );
}

/// What has been picked, by the entities' titles.
fn history(v: &View, counts: &[(&str, f64)]) -> Picked {
    let entities = v.entities().unwrap().into_iter();
    Picked {
        entities: entities
            .filter_map(|e| {
                let (_, count) = counts.iter().find(|(title, _)| *title == e.title)?;
                Some((e.id, *count))
            })
            .collect(),
        ..Picked::default()
    }
}

fn found(v: &View, query: &str) -> Vec<String> {
    let hits = v.search_titles(query, 10).unwrap();
    hits.into_iter().map(|h| h.entity.title).collect()
}

#[test]
fn an_entity_picked_before_outranks_a_shorter_title_but_not_a_better_match() {
    let v = view_with(|g| {
        for title in ["Queries", "Quiddity Design", "Unique"] {
            g.create_entity(title, &[]).unwrap();
        }
    });
    assert_eq!(found(&v, "qu"), ["Queries", "Quiddity Design", "Unique"]);
    v.set_picked(history(&v, &[("Quiddity Design", 3.0)]));
    assert_eq!(found(&v, "qu"), ["Quiddity Design", "Queries", "Unique"]);
    // The start of a word, and of the title, beats any number of picks.
    v.set_picked(history(&v, &[("Unique", 100.0)]));
    assert_eq!(found(&v, "qu"), ["Queries", "Quiddity Design", "Unique"]);
    // What it is told replaces what it knew.
    v.set_picked(Picked::default());
    assert_eq!(found(&v, "qu"), ["Queries", "Quiddity Design", "Unique"]);
}

#[test]
fn a_pick_lifts_every_name_of_the_entity_and_adds_none() {
    let v = view_with(|g| {
        g.create_entity("Zed", &[("alias", text_value("Alphabet"))])
            .unwrap();
        g.create_entity("Alpha", &[]).unwrap();
    });
    assert_eq!(found(&v, "alpha"), ["Alpha", "Zed"]);
    let mut picks = history(&v, &[("Zed", 7.0)]);
    picks.entities.insert("not an ID".to_owned(), 7.0);
    v.set_picked(picks);
    assert_eq!(found(&v, "alpha"), ["Zed", "Alpha"]);
    assert_eq!(found(&v, "alphabeta"), Vec::<String>::new());
}

#[test]
fn picks_of_a_merged_duplicate_count_for_the_entity_it_is_merged_into() {
    let mut ids = Vec::new();
    let v = view_with(|g| {
        for date in ["2026-10-25", "2026-10-26", "2026-10-26"] {
            let day = date.parse().unwrap();
            ids.push(quiddity_core::create_journal(g, day).unwrap().to_string());
        }
    });
    assert_eq!(found(&v, "2026"), ["2026-10-25", "2026-10-26"]);
    // One of these is the duplicate: together they come to more than the one
    // pick of the first day, and either alone comes to less.
    v.set_picked(Picked {
        entities: ids.into_iter().zip([1.0, 0.7, 0.7]).collect(),
        ..Picked::default()
    });
    assert_eq!(found(&v, "2026"), ["2026-10-26", "2026-10-25"]);
}

#[test]
fn a_unique_title_needs_no_qualifiers() {
    let v = view_with(|g| {
        g.create_entity("Loro", &[("type", text_value("library"))])
            .unwrap();
    });
    assert_eq!(v.search_titles("loro", 10).unwrap()[0].qualifiers, "");
}

#[test]
fn same_titled_entities_are_told_apart_by_a_property_value() {
    let v = view_with(|g| {
        g.create_entity("Mercury", &[("type", text_value("planet"))])
            .unwrap();
        g.create_entity("Mercury", &[("type", text_value("element"))])
            .unwrap();
    });
    let hits = v.search_titles("mercury", 10).unwrap();
    assert_eq!(hits.len(), 2);
    // There is no other way to write it, so picking it says nothing.
    assert!(hit(&hits, "#type(planet)").keys.is_empty());
    hit(&hits, "#type(element)");
}

#[test]
fn a_link_value_is_written_without_brackets_in_a_qualifier() {
    let link = |name: &str| {
        Some(Value::Link(Link {
            name: name.into(),
            qualifiers: vec![],
        }))
    };
    let v = view_with(|g| {
        g.create_entity("Mercury", &[("class", link("planet"))])
            .unwrap();
        g.create_entity("Mercury", &[("class", link("element"))])
            .unwrap();
    });
    let hits = v.search_titles("mercury", 10).unwrap();
    hit(&hits, "#class(planet)");
    hit(&hits, "#class(element)");
}

#[test]
fn the_fewest_qualifiers_that_rule_out_every_rival_are_chosen() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane",
            &[("type", text_value("person")), ("born", text_value("1970"))],
        )
        .unwrap();
        g.create_entity(
            "Jane",
            &[("type", text_value("person")), ("born", text_value("1980"))],
        )
        .unwrap();
        g.create_entity(
            "Jane",
            &[("type", text_value("pet")), ("born", text_value("1970"))],
        )
        .unwrap();
    });
    let hits = v.search_titles("jane", 10).unwrap();
    // The birth year rules out the other person, and the type the pet.
    hit(&hits, "#born(1970)#type(person)");
    hit(&hits, "#born(1980)");
    hit(&hits, "#type(pet)");
    // Those that need two come after the one that needs one, for the same entity.
    let position = |q: &str| hits.iter().position(|h| h.qualifiers == q).unwrap();
    assert!(position("#born(1980)") < position("#type(person)#born(1980)"));
}

#[test]
fn every_key_that_tells_an_entity_apart_is_offered_best_first() {
    let v = view_with(|g| {
        // `born` is on all three with different values; `colour` on two.
        g.create_entity(
            "Jane",
            &[("colour", text_value("red")), ("born", text_value("1970"))],
        )
        .unwrap();
        g.create_entity("Jane", &[("born", text_value("1980"))])
            .unwrap();
        g.create_entity(
            "Jane",
            &[("colour", text_value("blue")), ("born", text_value("1990"))],
        )
        .unwrap();
    });
    let hits = v.search_titles("jane", 10).unwrap();
    let red: Vec<_> = hits
        .iter()
        .filter(|h| {
            h.properties
                .iter()
                .any(|p| p.value.as_deref() == Some("red"))
        })
        .map(|h| h.qualifiers.as_str())
        .collect();
    assert_eq!(red, ["#born(1970)", "#colour(red)"]);
}

#[test]
fn keys_that_links_are_qualified_by_come_first_and_those_to_the_entity_most() {
    let build = |g: &quiddity_core::Graph, uses: &[(&str, &str)]| {
        let jane = g
            .create_entity(
                "Jane",
                &[("colour", text_value("red")), ("born", text_value("1970"))],
            )
            .unwrap();
        g.create_entity(
            "Jane",
            &[("colour", text_value("blue")), ("born", text_value("1980"))],
        )
        .unwrap();
        let notes = g.create_entity("Notes", &[]).unwrap();
        for (key, value) in uses {
            let link = format!("[[Jane #{key}({value})]]");
            g.create_block(Some(notes), None, &link).unwrap();
        }
        jane
    };
    let red_options = |v: &View| -> Vec<String> {
        v.search_titles("jane", 10)
            .unwrap()
            .into_iter()
            .filter(|h| {
                h.properties
                    .iter()
                    .any(|p| p.value.as_deref() == Some("red"))
            })
            .map(|h| h.qualifiers)
            .collect()
    };
    // Equally good keys: alphabetical, with nothing to go by.
    let v = view_with(|g| {
        build(g, &[]);
    });
    assert_eq!(red_options(&v), ["#born(1970)", "#colour(red)"]);
    // Links to the other Jane qualified by colour make colour popular overall...
    let v = view_with(|g| {
        build(g, &[("colour", "blue"), ("colour", "blue")]);
    });
    assert_eq!(red_options(&v), ["#colour(red)", "#born(1970)"]);
    // ...but one link to this Jane by birth year counts for more than those.
    let v = view_with(|g| {
        build(
            g,
            &[("colour", "blue"), ("colour", "blue"), ("born", "1970")],
        );
    });
    assert_eq!(red_options(&v), ["#born(1970)", "#colour(red)"]);
}

/// Someone who tells people apart by class is offered that first, though more
/// of them have an alias.
#[test]
fn keys_picked_before_come_first_among_the_fewest_qualifiers() {
    let v = view_with(|g| {
        for (alias, class) in [("JD", Some("Persons")), ("Janey", None), ("J", None)] {
            let mut properties = vec![("alias", text_value(alias))];
            properties.extend(class.map(|class| ("Class", text_value(class))));
            g.create_entity("Jane", &properties).unwrap();
        }
    });
    let offered = || -> Vec<String> {
        let hits = v.search_titles("jane", 10).unwrap().into_iter();
        hits.filter(|h| h.properties.len() == 2)
            .map(|h| h.qualifiers)
            .collect()
    };
    let picks = |qualifiers: &[(&str, f64)]| {
        v.set_picked(Picked {
            qualifiers: qualifiers
                .iter()
                .map(|&(key, count)| (key.to_owned(), count))
                .collect(),
            ..Picked::default()
        });
    };
    assert_eq!(offered(), ["#alias(JD)", "#Class(Persons)"]);
    picks(&[("class", 3.0), ("alias", 1.0)]);
    assert_eq!(offered(), ["#Class(Persons)", "#alias(JD)"]);
    let choices = v.link_choices("Jane#class(Persons)").unwrap();
    assert_eq!(choices[0].qualifiers, "#Class(Persons)");
    assert_eq!(choices[0].keys, ["class"]);
    picks(&[("class", 1.0), ("alias", 3.0)]);
    assert_eq!(offered(), ["#alias(JD)", "#Class(Persons)"]);
}

/// However often the keys of a longer way have been picked, the shorter comes
/// first.
#[test]
fn a_habit_does_not_make_a_link_longer() {
    let v = view_with(|g| {
        for (kind, born) in [("person", "1970"), ("person", "1980"), ("ship", "1990")] {
            let properties = [("type", text_value(kind)), ("born", text_value(born))];
            g.create_entity("Jane", &properties).unwrap();
        }
    });
    v.set_picked(Picked {
        qualifiers: [("type".to_owned(), 8.0)].into(),
        ..Picked::default()
    });
    let hits = v.search_titles("jane", 10).unwrap();
    let of_1970: Vec<_> = hits
        .iter()
        .filter(|h| h.properties[1].value.as_deref() == Some("1970"))
        .map(|h| h.qualifiers.as_str())
        .collect();
    assert_eq!(
        hit(&hits, "#type(person)#born(1970)").keys,
        ["born", "type"]
    );
    assert_eq!(of_1970, ["#born(1970)", "#type(person)#born(1970)"]);
}

/// A way that needs two values of one key isn't twice as habitual for it, and
/// picking it is one pick of the key.
#[test]
fn a_key_picked_before_counts_once_however_many_values_of_it_a_link_takes() {
    let v = view_with(|g| {
        let class = |name| ("class", text_value(name));
        let (born, colour) = (("born", text_value("1970")), ("colour", text_value("red")));
        let own = [class("a"), class("b"), born.clone(), colour.clone()];
        g.create_entity("Jane", &own).unwrap();
        g.create_entity("Jane", &[class("a"), born]).unwrap();
        g.create_entity("Jane", &[class("b"), colour]).unwrap();
    });
    v.set_picked(Picked {
        qualifiers: [("class".to_owned(), 3.0), ("born".to_owned(), 1.0)].into(),
        ..Picked::default()
    });
    let hits = v.search_titles("jane", 10).unwrap().into_iter();
    let of_both: Vec<_> = hits
        .filter(|h| h.properties.len() == 4)
        .map(|h| (h.qualifiers, h.keys.join(" ")))
        .collect();
    let way = |qualifiers: &str, keys: &str| (qualifiers.to_owned(), keys.to_owned());
    assert_eq!(
        of_both,
        [
            way("#born(1970)#class(b)", "born class"),
            way("#class(a)#class(b)", "class"),
            way("#colour(red)#born(1970)", "born colour"),
        ]
    );
}

#[test]
fn the_qualifiers_chosen_resolve_to_the_entity() {
    let v = view_with(|g| {
        g.create_entity(
            "Mercury",
            &[
                ("type", text_value("planet")),
                (
                    "tags",
                    Some(Value::List(vec![
                        Value::Text("hot".into()),
                        Value::Text("small".into()),
                    ])),
                ),
            ],
        )
        .unwrap();
        g.create_entity(
            "Mercury",
            &[("tags", Some(Value::List(vec![Value::Text("hot".into())])))],
        )
        .unwrap();
        g.create_entity("Mercury", &[]).unwrap();
    });
    let index = v.index().unwrap();
    for h in v.search_titles("mercury", 10).unwrap() {
        if h.qualifiers.is_empty() {
            continue;
        }
        let parsed = parse_block(&format!("[[Mercury{}]]", h.qualifiers));
        let Resolution::Unique(found) = index.resolve(&parsed.links[0]) else {
            panic!("{} is not unique", h.qualifiers);
        };
        assert_eq!(found.to_string(), h.entity.id);
    }
}

#[test]
fn entities_that_cannot_be_told_apart_get_no_qualifiers() {
    let v = view_with(|g| {
        g.create_entity("Twin", &[("type", text_value("same"))])
            .unwrap();
        g.create_entity("Twin", &[("type", text_value("same"))])
            .unwrap();
    });
    assert!(
        v.search_titles("twin", 10)
            .unwrap()
            .iter()
            .all(|h| h.qualifiers.is_empty())
    );
}

#[test]
fn a_bare_property_tells_apart_when_the_rival_has_none() {
    let v = view_with(|g| {
        g.create_entity("Draft", &[("wip", None)]).unwrap();
        g.create_entity("Draft", &[]).unwrap();
    });
    let hits = v.search_titles("draft", 10).unwrap();
    hit(&hits, "#wip");
}

#[test]
fn the_link_to_write_is_the_escaped_title_and_the_qualifiers() {
    let v = view_with(|g| {
        g.create_entity("Odd [name] #1", &[("type", text_value("a"))])
            .unwrap();
        g.create_entity("Odd [name] #1", &[]).unwrap();
        g.create_entity("Plain", &[]).unwrap();
    });
    let odd = v.search_titles("odd", 10).unwrap();
    assert_eq!(hit(&odd, "#type(a)").link, r"Odd \[name\] \#1#type(a)");
    assert_eq!(v.search_titles("plain", 10).unwrap()[0].link, "Plain");
}

#[test]
fn unicode_form_and_expansions_do_not_matter() {
    // Composed and decomposed, either way round.
    assert!(fuzzy_match("cafe\u{301}", "Caf\u{e9}").is_some());
    assert!(fuzzy_match("caf\u{e9}", "Cafe\u{301}").is_some());
    // `ß` folds to `ss`, and a query's `ß` to the same.
    assert!(fuzzy_match("strasse", "Stra\u{df}e").is_some());
    assert!(fuzzy_match("stra\u{df}e", "Strasse").is_some());
    // Compatibility forms match their plain spellings.
    assert!(fuzzy_match("fi", "\u{fb01}sh").is_some());
    // Zero-width characters are not matched, or needed.
    assert!(fuzzy_match("ab", "a\u{200b}b").is_some());
    assert!(fuzzy_match("a\u{200b}b", "ab").is_some());
}

#[test]
fn ranges_cover_what_was_written_when_it_was_decomposed() {
    // `é` as `e` and an accent is two UTF-16 units, one character matched.
    let m = fuzzy_match("caf\u{e9}", "Cafe\u{301}!").unwrap();
    assert_eq!(m.ranges, vec![(0, 5)]);
    let m = fuzzy_match("\u{e9}", "Cafe\u{301}").unwrap();
    assert_eq!(m.ranges, vec![(3, 5)]);
    // A letter that expands is highlighted whole, once.
    let m = fuzzy_match("ss", "Stra\u{df}e").unwrap();
    assert_eq!(m.ranges, vec![(4, 5)]);
    // `é` is not `e`: the letter either side of it are separate runs.
    let m = fuzzy_match("ae", "a\u{e9}e").unwrap();
    assert_eq!(m.ranges, vec![(0, 1), (2, 3)]);
}

#[test]
fn a_title_is_found_by_an_alias() {
    let v = view_with(|g| {
        g.create_entity(
            "Quiddity",
            &[(
                "alias",
                Some(Value::List(vec![
                    Value::Text("Haecceity".into()),
                    Value::Text("Whatness".into()),
                ])),
            )],
        )
        .unwrap();
        g.create_entity("Other", &[]).unwrap();
    });
    let hits = v.search_titles("whatn", 10).unwrap();
    assert_eq!(titles(&hits), ["Quiddity"]);
    assert_eq!(hits[0].alias.as_deref(), Some("Whatness"));
    assert_eq!(hits[0].ranges, vec![(0, 5)]);
    assert_eq!(hits[0].link, "Whatness", "the link is to the alias");
    assert_eq!(hits[0].entity.title, "Quiddity");
}

#[test]
fn an_entity_and_its_aliases_are_separate_completions() {
    let v = view_with(|g| {
        g.create_entity(
            "Loro",
            &[(
                "alias",
                Some(Value::List(vec![Value::Text("Lorem".into())])),
            )],
        )
        .unwrap();
        // Another entity that an unqualified "Lorem" would also reach.
        g.create_entity("Lorem", &[("kind", text_value("filler"))])
            .unwrap();
    });
    let hits = v.search_titles("lor", 10).unwrap();
    let names: Vec<_> = hits
        .iter()
        .map(|h| (h.entity.title.as_str(), h.alias.as_deref(), h.link.as_str()))
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&("Loro", None, "Loro")));
    assert!(
        names.contains(&("Lorem", None, "Lorem#kind(filler)")),
        "{names:?}"
    );
    // The alias is written as the alias, told apart from the page it shares it with.
    let alias = hits.iter().find(|h| h.alias.is_some()).unwrap();
    assert_eq!(alias.entity.title, "Loro");
    assert!(alias.link.starts_with("Lorem#"), "{}", alias.link);
}

#[test]
fn an_alias_that_repeats_the_title_or_itself_is_left_out() {
    let v = view_with(|g| {
        g.create_entity("Loro", &[("alias", text_value("Loro"))])
            .unwrap();
        g.create_entity(
            "Doc",
            &[(
                "alias",
                Some(Value::List(vec![
                    Value::Text("loro crdt".into()),
                    Value::Text("lore".into()),
                ])),
            )],
        )
        .unwrap();
    });
    let hits = v.search_titles("loro", 10).unwrap();
    assert_eq!(titles(&hits), ["Loro", "Doc"]);
    assert_eq!(hits[0].alias, None);
    // `lore` doesn't match `loro`; the alias that does is a hit of its own.
    assert_eq!(hits[1].alias.as_deref(), Some("loro crdt"));
}

#[test]
fn each_matching_name_is_shown_with_its_own_ranges() {
    // Both names match `loro`, the one a lot better than the other.
    let score = |q, n| fuzzy_match(q, n).unwrap().score;
    assert!(score("loro", "Loro") > score("loro", "Lorem Roo"));
    let v = view_with(|g| {
        g.create_entity("Lorem Roo", &[("alias", text_value("Loro"))])
            .unwrap();
        g.create_entity("Loro", &[("alias", text_value("Lorem Roo"))])
            .unwrap();
    });
    let hits = v.search_titles("loro", 10).unwrap();
    // Four hits: each entity by its title and by the other's name.
    assert_eq!(hits.len(), 4);
    let find = |t: &str, a: Option<&str>| {
        hits.iter()
            .find(|h| h.entity.title == t && h.alias.as_deref() == a)
            .unwrap()
    };
    assert_eq!(find("Lorem Roo", Some("Loro")).ranges, vec![(0, 4)]);
    assert_eq!(find("Loro", None).ranges, vec![(0, 4)]);
    assert!(find("Loro", None).score > find("Loro", Some("Lorem Roo")).score);
}

/// The options for the entity with `key` equal to `value`.
fn options_for(v: &View, key: &str, value: &str) -> Vec<String> {
    v.search_titles("jane", 20)
        .unwrap()
        .into_iter()
        .filter(|h| {
            h.properties
                .iter()
                .any(|p| p.key == key && p.value.as_deref() == Some(value))
        })
        .map(|h| h.qualifiers)
        .collect()
}

#[test]
fn a_key_on_more_of_the_entities_comes_first() {
    // `zz` is on all three, `aa` on two, each with two values among them.
    let v = view_with(|g| {
        g.create_entity("Jane", &[("zz", text_value("x")), ("aa", text_value("u"))])
            .unwrap();
        g.create_entity("Jane", &[("zz", text_value("y")), ("aa", text_value("v"))])
            .unwrap();
        g.create_entity("Jane", &[("zz", text_value("y"))]).unwrap();
    });
    assert_eq!(options_for(&v, "zz", "x"), ["#zz(x)", "#aa(u)"]);
}

#[test]
fn a_key_with_more_different_values_comes_first() {
    // Both are on all three; `zz` has three values and `aa` two.
    let v = view_with(|g| {
        g.create_entity("Jane", &[("aa", text_value("x")), ("zz", text_value("p"))])
            .unwrap();
        g.create_entity("Jane", &[("aa", text_value("y")), ("zz", text_value("q"))])
            .unwrap();
        g.create_entity("Jane", &[("aa", text_value("y")), ("zz", text_value("r"))])
            .unwrap();
    });
    assert_eq!(options_for(&v, "aa", "x"), ["#zz(p)", "#aa(x)"]);
}

#[test]
fn use_with_the_entity_outweighs_a_few_uses_with_others_but_not_many() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane",
            &[
                ("xx", text_value("1")),
                ("yy", text_value("1")),
                ("zz", text_value("1")),
            ],
        )
        .unwrap();
        g.create_entity(
            "Jane",
            &[
                ("xx", text_value("2")),
                ("yy", text_value("2")),
                ("zz", text_value("2")),
            ],
        )
        .unwrap();
        let notes = g.create_entity("Notes", &[]).unwrap();
        let link = |text: String| {
            g.create_block(Some(notes), None, &text).unwrap();
        };
        // One link to this Jane by `zz`, and others to the other Jane.
        link("[[Jane #zz(1)]]".into());
        for _ in 0..15 {
            link("[[Jane #yy(2)]]".into());
        }
        for _ in 0..5 {
            link("[[Jane #xx(2)]]".into());
        }
    });
    assert_eq!(options_for(&v, "zz", "1"), ["#zz(1)", "#yy(1)", "#xx(1)"]);
}

#[test]
fn a_key_with_no_value_still_counts_as_present() {
    let v = view_with(|g| {
        g.create_entity(
            "Jane",
            &[("born", text_value("1970")), ("colour", text_value("red"))],
        )
        .unwrap();
        g.create_entity("Jane", &[("born", text_value("1980")), ("colour", None)])
            .unwrap();
        g.create_entity("Jane", &[("colour", text_value("blue"))])
            .unwrap();
    });
    // `colour` is on all three and `born` on two, so colour is first although
    // one entity has it with no value.
    assert_eq!(
        options_for(&v, "born", "1970"),
        ["#colour(red)", "#born(1970)"]
    );
}

#[test]
fn a_link_to_the_entity_weighs_twenty_and_not_twenty_one() {
    let v = view_with(|g| {
        g.create_entity("Jane", &[("yy", text_value("1")), ("zz", text_value("1"))])
            .unwrap();
        g.create_entity("Jane", &[("yy", text_value("2")), ("zz", text_value("2"))])
            .unwrap();
        let notes = g.create_entity("Notes", &[]).unwrap();
        g.create_block(Some(notes), None, "[[Jane #zz(1)]]")
            .unwrap();
        for _ in 0..20 {
            g.create_block(Some(notes), None, "[[Jane #yy(2)]]")
                .unwrap();
        }
    });
    // One link to this Jane is worth the same as twenty to the other, so it is
    // a tie, which is in name order.
    assert_eq!(options_for(&v, "yy", "1"), ["#yy(1)", "#zz(1)"]);
}

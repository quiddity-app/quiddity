use jiff::civil::Date;
use jiff::{Timestamp, ToSpan};
use quiddity_core::syntax::{Link, Value};
use quiddity_core::{BlockId, Graph, Version};

use super::*;

fn text(s: &str) -> Option<Value> {
    Some(Value::Text(s.to_owned()))
}

fn today() -> Date {
    "2026-10-26".parse().unwrap()
}

/// A view on a graph that `build` has filled.
pub(crate) fn view_with(build: impl FnOnce(&Graph)) -> View {
    let graph = Graph::new();
    build(&graph);
    graph.commit();
    View::new(graph).unwrap()
}

fn note(graph: &Graph, parent: BlockId, text: &str) -> BlockId {
    graph.create_block(Some(parent), None, text).unwrap()
}

fn id_of(v: &View, title: &str) -> String {
    v.entities()
        .unwrap()
        .into_iter()
        .find(|e| e.title == title)
        .unwrap()
        .id
}

fn titles(refs: &[Reference]) -> Vec<&str> {
    refs.iter().map(|r| r.source.title.as_str()).collect()
}

fn texts(blocks: &[Block]) -> Vec<&str> {
    blocks.iter().map(|b| b.text.as_str()).collect()
}

/// An entity with the given top-level blocks, and the view on it.
fn page(blocks: &[&str]) -> (View, String, Vec<String>) {
    let mut ids = Vec::new();
    let v = view_with(|g| {
        let page = g.create_entity("Page", &[]).unwrap();
        ids = blocks
            .iter()
            .map(|t| note(g, page, t).to_string())
            .collect();
    });
    let page = id_of(&v, "Page");
    (v, page, ids)
}

fn top_level(v: &View, page: &str) -> Vec<String> {
    v.entity(page)
        .unwrap()
        .blocks
        .into_iter()
        .map(|b| b.text)
        .collect()
}

mod queries {
    use super::*;

    fn lots() -> View {
        view_with(|g| {
            g.create_entity("Zebra", &[]).unwrap();
            g.create_entity("apple", &[("favourite", text("true"))])
                .unwrap();
            g.create_entity("Mango", &[("favourite", text("no"))])
                .unwrap();
            let quiddity = g
                .create_entity("Quiddity", &[("favourite", text("Yes"))])
                .unwrap();
            let n = note(g, quiddity, "Built on [[apple]], [[Nope]]");
            note(g, n, "nested");
        })
    }

    #[test]
    fn lists_entities_by_name_ignoring_case() {
        let names: Vec<_> = lots()
            .entities()
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(
            names,
            ["apple", "favourite", "Mango", "Nope", "Quiddity", "Zebra"],
            "and a name linked to, or a property key, that nobody has made"
        );
    }

    #[test]
    fn favourites_come_from_the_property() {
        let names: Vec<_> = lots()
            .favourites()
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(names, ["apple", "Quiddity"]);
    }

    #[test]
    fn an_entity_has_nested_blocks_and_resolved_links() {
        let v = lots();
        let e = v.entity(&id_of(&v, "Quiddity")).unwrap();
        assert_eq!(e.title, "Quiddity");
        assert_eq!(e.blocks.len(), 2, "the properties block, then the note");
        assert_eq!(e.blocks[1].text, "Built on [[apple]], [[Nope]]");
        assert_eq!(e.blocks[1].children[0].text, "nested");
        let apple = v.entities().unwrap().remove(0).id;
        assert_eq!(e.links["apple"].target, LinkTarget::Entity { id: apple });
        assert_eq!(
            e.links["Nope"].target,
            LinkTarget::Entity { id: "~nope".into() },
            "a name nobody has made is an entity all the same"
        );
    }

    #[test]
    fn only_entities_can_be_opened() {
        let v = lots();
        let id = v.entities().unwrap().remove(0).id;
        let block = v.entity(&id).unwrap().blocks[0].id.clone();
        assert!(v.entity(&block).is_err(), "a block is not an entity");
        assert!(v.entity("nonsense").is_err());
    }

    #[test]
    fn journals_run_newest_first_from_today() {
        let v = view_with(|g| {
            let index = Index::build(g).unwrap();
            for (date, words) in [
                (today().checked_sub(5.days()).unwrap(), true),
                // Nothing written, so not listed.
                (today().checked_sub(1.day()).unwrap(), false),
                // Not yet, however much is written.
                (today().checked_add(1.day()).unwrap(), true),
            ] {
                let day = quiddity_core::ensure_journal(g, &index, date).unwrap();
                if words {
                    note(g, day, "something happened");
                }
            }
            g.create_entity("Not a journal", &[]).unwrap();
        });
        let titles = |v: &View| -> Vec<String> {
            v.journals(today())
                .unwrap()
                .into_iter()
                .map(|e| e.title)
                .collect()
        };
        assert_eq!(titles(&v), ["2026-10-21"]);
        let made = v.ensure_journal(today()).unwrap();
        assert_eq!(made.title, "2026-10-26");
        assert_eq!(titles(&v), ["2026-10-26", "2026-10-21"], "today's is empty");
        assert_eq!(v.ensure_journal(today()).unwrap(), made, "created once");
    }

    /// The days a calendar undims: those with words, wherever they fall.
    #[test]
    fn the_days_with_something_written_are_listed_oldest_first() {
        let v = view_with(|g| {
            let index = Index::build(g).unwrap();
            for (days_ago, words) in [(-3, true), (0, true), (1, false), (9, true)] {
                let date = today().checked_sub(days_ago.days()).unwrap();
                let day = quiddity_core::ensure_journal(g, &index, date).unwrap();
                if words {
                    note(g, day, "something happened");
                }
            }
            let page = g.create_entity("Not a journal", &[]).unwrap();
            note(g, page, "words");
        });
        assert_eq!(
            v.journal_days().unwrap(),
            ["2026-10-17", "2026-10-26", "2026-10-29"]
        );
    }

    /// A journal answers to links written in the formats chosen, from the
    /// moment they are chosen, and an edit of a block's text keeps it so.
    #[test]
    fn links_in_alias_formats_reach_the_journal() {
        let (v, _, ids) = page(&["From [[25/12/2026]]"]);
        let day = v.ensure_journal("2026-12-25".parse().unwrap()).unwrap().id;
        let linked = |v: &View| v.references(&day).unwrap().len();
        assert_eq!(linked(&v), 0, "not until it is said");

        v.set_journal_aliases(vec!["DD/MM/YYYY".to_owned()])
            .unwrap();
        assert_eq!(v.journal_aliases(), ["DD/MM/YYYY"]);
        assert_eq!(linked(&v), 1);
        assert_eq!(v.check().unwrap().faults(), 0);
        v.splice_text(&ids[0], 4, 0, "see ").unwrap();
        assert_eq!(linked(&v), 1);
        assert_eq!(v.check().unwrap().faults(), 0);

        v.set_journal_aliases(Vec::new()).unwrap();
        assert_eq!(linked(&v), 0, "and not once it is unsaid");

        // Another device's setting arrives as an import, not a call here.
        let other = Graph::from_snapshot(&v.graph().snapshot().unwrap()).unwrap();
        other
            .apply_settings(&Settings {
                journal_aliases: Some(vec!["DD/MM/YYYY".to_owned()]),
                ..Settings::default()
            })
            .unwrap();
        v.graph()
            .import(&other.updates_since(&v.graph().version()).unwrap())
            .unwrap();
        v.changed();
        assert_eq!(linked(&v), 1, "and so is one that sync brings");
    }

    /// Setting the formats is an edit of its own, and a replica that has
    /// joined nothing takes none.
    #[test]
    fn alias_formats_are_a_step_of_their_own_and_not_for_a_blank_replica() {
        let blank = View::new(Graph::blank()).unwrap();
        blank
            .set_journal_aliases(vec!["DD/MM/YYYY".to_owned()])
            .unwrap();
        assert!(blank.is_blank());
        assert!(blank.journal_aliases().is_empty());

        let (v, _, ids) = page(&["text"]);
        v.graph().enable_undo();
        v.splice_text(&ids[0], 0, 0, "typed ").unwrap();
        v.set_journal_aliases(vec!["DD/MM/YYYY".to_owned()])
            .unwrap();
        assert!(v.undo().unwrap(), "something to undo");
        assert_eq!(v.block_text(&ids[0]).unwrap(), "typed text", "kept");
        assert!(v.journal_aliases().is_empty(), "only the setting went");
    }

    /// A journal knows its day, and so does a link to a day nobody has
    /// written to; nothing else does.
    #[test]
    fn a_journal_and_a_day_to_be_written_know_their_day() {
        let (v, page, _) = page(&["On [[2026-12-25]] and [[Elsewhere]]"]);
        let made = v.ensure_journal(today()).unwrap();
        assert_eq!(
            v.journal_day(&made.id).unwrap().as_deref(),
            Some("2026-10-26")
        );
        assert_eq!(
            v.journal_day("~2026-12-25").unwrap().as_deref(),
            Some("2026-12-25")
        );
        assert_eq!(v.journal_day("~elsewhere").unwrap(), None);
        assert_eq!(v.journal_day(&page).unwrap(), None);
        // Once written to, the same ID answers for the journal it became.
        v.create_block("~2026-12-25", None, "wrap").unwrap();
        assert_eq!(
            v.journal_day("~2026-12-25").unwrap().as_deref(),
            Some("2026-12-25")
        );
        assert_eq!(v.journal_day("nonsense").unwrap(), None);
        assert_eq!(v.journal_day("~nobody links to this").unwrap(), None);
    }

    /// A day is linked to like any other name, and written to as a journal:
    /// it is made then, not by being read or followed.
    #[test]
    fn a_link_to_a_day_is_a_journal_once_written_to() {
        let (v, _, _) = page(&["Due on [[2026-12-25]], after [[2026-10-01]]"]);
        let before = v.entities().unwrap().len();
        let christmas = v.entity("~2026-12-25").unwrap();
        assert!(!christmas.renamable, "it will be a journal");
        assert_eq!(v.entities().unwrap().len(), before, "reading makes nothing");
        assert!(matches!(
            v.rename_entity("~2026-12-25", "Christmas"),
            Err(Error::NotRenamable(_))
        ));
        assert_eq!(v.entities().unwrap().len(), before, "refusing made nothing");

        v.create_block("~2026-12-25", None, "wrap presents")
            .unwrap();
        v.create_block("~2026-10-01", None, "").unwrap();
        let made = v.entity("~2026-12-25").unwrap();
        assert_eq!(made.title, "2026-12-25");
        assert_eq!(
            texts(&made.blocks),
            ["##journal(2026-12-25)", "wrap presents"]
        );
        let day: Date = "2026-12-25".parse().unwrap();
        let index = v.index().unwrap();
        assert_eq!(
            index.journal(day).map(|id| id.to_string()),
            Some(made.id.clone()),
            "identified by its day"
        );
        drop(index);
        // The future is left out; the past is there once it has words.
        let listed = |v: &View| -> Vec<String> {
            v.journals(today())
                .unwrap()
                .into_iter()
                .map(|e| e.title)
                .collect()
        };
        assert_eq!(listed(&v), Vec::<String>::new());
        let past = v.entity("~2026-10-01").unwrap();
        v.create_block(&past.id, None, "back then").unwrap();
        assert_eq!(listed(&v), ["2026-10-01"]);
    }

    /// Writing to a day twice makes one journal, not a page for each write.
    #[test]
    fn writing_to_a_day_twice_makes_one_journal() {
        let (v, _, _) = page(&["On [[2026-12-25]]"]);
        let made = v.create_block("~2026-12-25", None, "one").unwrap();
        let again = v.create_block("~2026-12-25", None, "two").unwrap();
        assert_ne!(made, again);
        let days: Vec<_> = v
            .entities()
            .unwrap()
            .into_iter()
            .filter(|e| e.title == "2026-12-25")
            .collect();
        assert_eq!(days.len(), 1);
    }

    #[test]
    fn references_are_grouped_by_entity_without_nesting_or_self_links() {
        let v = view_with(|g| {
            let alpha = g.create_entity("Alpha", &[]).unwrap();
            note(g, alpha, "talking to myself, [[Alpha]]");
            let beta = g.create_entity("Beta", &[]).unwrap();
            let outer = note(g, beta, "see [[Alpha]]");
            note(g, outer, "and again [[Alpha]]");
            note(g, beta, "unrelated");
            let to_alpha = Value::Link(Link {
                name: "Alpha".into(),
                qualifiers: Vec::new(),
            });
            let gamma = g
                .create_entity("Gamma", &[("type", Some(to_alpha))])
                .unwrap();
            note(g, gamma, "[[Alpha]] too, and [[Nope]]");
        });
        let refs = v.references(&id_of(&v, "Alpha")).unwrap();
        assert_eq!(titles(&refs), ["Beta", "Gamma"]);
        let beta = &refs[0];
        assert_eq!(
            beta.blocks.len(),
            1,
            "the inner block is shown inside the outer"
        );
        assert_eq!(beta.blocks[0].text, "see [[Alpha]]");
        assert_eq!(beta.blocks[0].children[0].text, "and again [[Alpha]]");
        let gamma = &refs[1];
        assert_eq!(gamma.blocks.len(), 2, "its property and its note");
        assert_eq!(
            gamma.links["Nope"].target,
            LinkTarget::Entity { id: "~nope".into() }
        );
        assert!(matches!(
            gamma.links["Alpha"].target,
            LinkTarget::Entity { .. }
        ));
    }

    #[test]
    fn a_reference_is_shown_under_its_ancestors_but_not_their_other_children() {
        let v = view_with(|g| {
            g.create_entity("Alpha", &[]).unwrap();
            let beta = g.create_entity("Beta", &[]).unwrap();
            let top = note(g, beta, "top");
            note(g, top, "sibling before");
            let middle = note(g, top, "middle");
            let hit = note(g, middle, "see [[Alpha]]");
            note(g, hit, "child of the hit");
            note(g, middle, "sibling after");
            let other = note(g, top, "other branch");
            note(g, other, "also [[Alpha]]");
            note(g, beta, "elsewhere");
        });
        let refs = v.references(&id_of(&v, "Alpha")).unwrap();
        let [beta] = &refs[..] else {
            panic!("one entity: {refs:?}")
        };
        assert_eq!(texts(&beta.blocks), ["top"], "elsewhere is left out");
        let top = &beta.blocks[0];
        assert!(top.partial);
        assert_eq!(texts(&top.children), ["middle", "other branch"]);
        let middle = &top.children[0];
        assert!(middle.partial);
        assert_eq!(texts(&middle.children), ["see [[Alpha]]"]);
        let hit = &middle.children[0];
        assert!(!hit.partial, "all its children are there");
        assert_eq!(texts(&hit.children), ["child of the hit"]);
        assert!(top.children[1].partial);
        assert!(!top.children[1].children[0].partial);
    }

    /// Deeper than anyone would write, but another device can send it.
    #[test]
    fn a_page_nested_without_end_is_cut_short() {
        let mut deepest = None;
        let v = view_with(|g| {
            let page = g.create_entity("Deep", &[]).unwrap();
            let mut parent = page;
            for level in 1..=2000 {
                parent = note(g, parent, &format!("level {level}"));
                if level == MAX_DEPTH {
                    note(g, page, "beside");
                }
            }
            deepest = Some(note(g, parent, "see [[Other]]"));
            g.create_entity("Other", &[]).unwrap();
        });
        let page = v.entity(&id_of(&v, "Deep")).unwrap();
        assert_eq!(texts(&page.blocks), ["level 1", "beside"]);
        for blocks in [
            &page.blocks,
            &v.references(&id_of(&v, "Other")).unwrap()[0].blocks,
        ] {
            let mut block = &blocks[0];
            for _ in 1..MAX_DEPTH {
                assert!(!block.cut);
                block = &block.children[0];
            }
            assert_eq!(block.text, format!("level {MAX_DEPTH}"));
            assert!(block.cut);
            assert_eq!(block.children, []);
        }
        assert!(!page.blocks[1].cut, "it has nothing under it");
        // The block above is still found, however deep.
        let merged = v
            .merge_into_previous(&deepest.unwrap().to_string())
            .unwrap();
        assert!(merged.is_some());
    }

    #[test]
    fn undated_references_are_in_natural_order() {
        let v = view_with(|g| {
            g.create_entity("Target", &[]).unwrap();
            for title in ["Page 10", "Page 2", "صفحة ١٢", "صفحة ٩"] {
                let page = g.create_entity(title, &[]).unwrap();
                note(g, page, "[[Target]]");
            }
        });
        let refs = v.references(&id_of(&v, "Target")).unwrap();
        assert_eq!(titles(&refs), ["Page 2", "Page 10", "صفحة ٩", "صفحة ١٢"]);
    }

    #[test]
    fn references_list_journals_first_and_newest_first() {
        let v = view_with(|g| {
            let index = Index::build(g).unwrap();
            g.create_entity("Alpha", &[]).unwrap();
            let zed = g.create_entity("Zed", &[]).unwrap();
            note(g, zed, "[[Alpha]]");
            for days in [3, 1, 2] {
                let date = today().checked_sub(days.days()).unwrap();
                let day = quiddity_core::ensure_journal(g, &index, date).unwrap();
                note(g, day, "[[Alpha]]");
            }
        });
        let refs = v.references(&id_of(&v, "Alpha")).unwrap();
        assert_eq!(
            titles(&refs),
            ["2026-10-25", "2026-10-24", "2026-10-23", "Zed"]
        );
    }

    #[test]
    fn entities_are_listed_in_natural_order_whatever_the_script() {
        let v = view_with(|g| {
            for title in [
                "1 Corinthians 11",
                "1 Corinthians 9",
                "سورة ١٢",
                "سورة ٩",
                "第１２章",
                "第９章",
                "Глава 10",
                "Глава 2",
                "banana",
                "Apple",
            ] {
                g.create_entity(title, &[]).unwrap();
            }
        });
        let listed: Vec<String> = v.entities().unwrap().into_iter().map(|e| e.title).collect();
        assert_eq!(
            listed,
            [
                "1 Corinthians 9",
                "1 Corinthians 11",
                "Apple",
                "banana",
                "Глава 2",
                "Глава 10",
                "سورة ٩",
                "سورة ١٢",
                "第９章",
                "第１２章",
            ]
        );
        let summaries: Vec<String> = v
            .summaries()
            .unwrap()
            .into_iter()
            .map(|s| s.title)
            .collect();
        assert_eq!(summaries, listed, "every list follows the same order");
    }

    #[test]
    fn unlinked_references_are_whole_word_prose_mentions() {
        let v = view_with(|g| {
            g.create_entity("Alpha", &[("alias", text("Omega"))])
                .unwrap();
            let beta = g.create_entity("Beta", &[]).unwrap();
            note(g, beta, "alpha is mentioned");
            note(g, beta, "Alphabet soup");
            note(g, beta, "[[Alpha]] is linked");
            note(g, beta, "[[Alpha Centauri]] is somewhere else");
            note(g, beta, "alias: ((alpha)) is a reference");
            let gamma = g
                .create_entity("Gamma", &[("type", text("alpha"))])
                .unwrap();
            note(g, gamma, "ALPHA, again!");
            let delta = g.create_entity("Delta", &[]).unwrap();
            note(g, delta, "omega here, via an alias");
            g.create_entity("Alpha beta", &[]).unwrap();
        });
        let refs = v.unlinked_references(&id_of(&v, "Alpha")).unwrap();
        assert_eq!(titles(&refs), ["Beta", "Delta", "Gamma"]);
        let text = |r: &Reference| texts(&r.blocks).join("|");
        assert_eq!(text(&refs[0]), "alpha is mentioned");
        assert_eq!(text(&refs[1]), "omega here, via an alias");
        assert_eq!(text(&refs[2]), "ALPHA, again!", "not the type:: property");
    }

    #[test]
    fn aliases_written_as_links_count_too() {
        let omega = Value::Link(Link {
            name: "Omega".into(),
            qualifiers: Vec::new(),
        });
        let v = view_with(|g| {
            g.create_entity("Alpha", &[("alias", Some(omega))]).unwrap();
            let beta = g.create_entity("Beta", &[]).unwrap();
            note(g, beta, "omega, by its alias");
        });
        let refs = v.unlinked_references(&id_of(&v, "Alpha")).unwrap();
        assert_eq!(titles(&refs), ["Beta"]);
    }

    #[test]
    fn a_block_that_links_is_not_also_an_unlinked_mention() {
        let v = view_with(|g| {
            g.create_entity("Alpha", &[]).unwrap();
            let beta = g.create_entity("Beta", &[]).unwrap();
            note(g, beta, "[[Alpha]], and alpha again in prose");
        });
        let alpha = id_of(&v, "Alpha");
        assert_eq!(titles(&v.references(&alpha).unwrap()), ["Beta"]);
        assert!(v.unlinked_references(&alpha).unwrap().is_empty());
    }

    #[test]
    fn journals_have_no_unlinked_references() {
        let v = view_with(|_| {});
        let today = v.ensure_journal(today()).unwrap();
        assert!(v.unlinked_references(&today.id).unwrap().is_empty());
    }

    #[test]
    fn the_index_follows_edits_and_imports() {
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            note(g, a, "no links yet");
            g.create_entity("B", &[]).unwrap();
        });
        let b = id_of(&v, "B");
        assert!(v.references(&b).unwrap().is_empty());
        let block = v.entity(&id_of(&v, "A")).unwrap().blocks[0].id.clone();
        v.splice_text(&block, 0, 2, "see [[B]] --").unwrap();
        assert_eq!(titles(&v.references(&b).unwrap()), ["A"]);

        // A change made behind the view's back is noticed once it says so.
        let other = Graph::new();
        other.import(&v.graph().snapshot().unwrap()).unwrap();
        let c = other.create_block(None, None, "C").unwrap();
        v.graph().import(&other.snapshot().unwrap()).unwrap();
        v.changed();
        assert!(v.entities().unwrap().iter().any(|e| e.id == c.to_string()));
    }
}

mod edits {
    use super::*;

    #[test]
    fn typing_splices_in_utf16_units() {
        let (v, page, ids) = page(&["a😀b"]);
        v.splice_text(&ids[0], 3, 1, "B").unwrap();
        v.splice_text(&ids[0], 0, 0, ">").unwrap();
        assert_eq!(top_level(&v, &page), [">a😀B"]);
        assert!(v.splice_text(&ids[0], 9, 0, "x").is_err());
        assert!(v.splice_text("junk", 0, 0, "x").is_err());
    }

    #[test]
    fn a_blocks_text_is_read_as_it_is_now() {
        let (v, _page, ids) = page(&["one"]);
        assert_eq!(v.block_text(&ids[0]).unwrap(), "one");
        v.splice_text(&ids[0], 3, 0, " two").unwrap();
        assert_eq!(v.block_text(&ids[0]).unwrap(), "one two");
        assert!(matches!(v.block_text("junk"), Err(Error::NotABlock(_))));
    }

    #[test]
    fn splitting_moves_the_tail_to_a_new_next_sibling() {
        let (v, page, ids) = page(&["hello world", "next"]);
        let new = v.split(&ids[0], 5).unwrap();
        assert_eq!(top_level(&v, &page), ["hello", " world", "next"]);
        assert_eq!(v.entity(&page).unwrap().blocks[1].id, new);
        let end = v.split(&ids[0], 5).unwrap();
        assert_eq!(top_level(&v, &page), ["hello", "", " world", "next"]);
        assert_ne!(end, new);
    }

    #[test]
    fn splitting_a_parent_makes_the_tail_its_first_child() {
        let (v, page, ids) = page(&["parent"]);
        let child = v.create_block(&ids[0], None, "child").unwrap();
        let new = v.split(&ids[0], 3).unwrap();
        let e = v.entity(&page).unwrap();
        assert_eq!(e.blocks.len(), 1);
        assert_eq!(e.blocks[0].text, "par");
        assert_eq!(texts(&e.blocks[0].children), ["ent", "child"]);
        assert_eq!(e.blocks[0].children[0].id, new);
        assert_eq!(e.blocks[0].children[1].id, child);
    }

    #[test]
    fn splitting_at_the_start_adds_an_empty_block_before() {
        let (v, page, ids) = page(&["first", "parent"]);
        let kid = v.create_block(&ids[1], None, "kid").unwrap();
        let new = v.split(&ids[1], 0).unwrap();
        let e = v.entity(&page).unwrap();
        assert_eq!(texts(&e.blocks), ["first", "", "parent"]);
        assert_eq!(e.blocks[1].id, new);
        assert_eq!(e.blocks[2].id, ids[1], "the block itself stays put");
        assert_eq!(e.blocks[2].children[0].id, kid, "and keeps its children");
        let empty = v.split(&new, 0).unwrap();
        assert_eq!(
            texts(&v.entity(&page).unwrap().blocks),
            ["first", "", "", "parent"],
            "an empty block splits as before"
        );
        assert_ne!(empty, new);
    }

    #[test]
    fn splitting_leaves_the_id_with_the_text_before() {
        // Where it is split, and what each half then says.
        for (text, at, head, tail) in [
            ("foo bar\n##id(x)", 3, "foo\n##id(x)", " bar"),
            ("foo\n##id(x)", 3, "foo\n##id(x)", ""),
            ("foo\n##id(x)", 4, "foo\n##id(x)", ""),
            ("foo\n##id(x)", 11, "foo\n##id(x)", ""),
            ("foo\n##id(x)\nbar", 3, "foo\n##id(x)", "\nbar"),
            ("foo\n##id(x)\nbar", 13, "foo\n##id(x)\nb", "ar"),
            ("a b\n##id\n##id(x)", 1, "a\n##id(x)", " b\n##id"),
            ("a b\nid:: x", 1, "a", " b\nid:: x"),
        ] {
            let (v, page, ids) = page(&[text]);
            let new = v.split(&ids[0], at).unwrap();
            assert_eq!(top_level(&v, &page), [head, tail], "{text:?} at {at}");
            assert_eq!(v.entity(&page).unwrap().blocks[1].id, new);
        }
    }

    #[test]
    fn blocks_that_share_an_id_are_both_flagged() {
        let (v, page, _) = page(&[
            "a\n##id(x)",
            "b\n##id(x)",
            "c\n##id(y)",
            "d\n##id(y)\n##id(x)",
        ]);
        let blocks = v.entity(&page).unwrap().blocks;
        let flags: Vec<Vec<usize>> = blocks
            .iter()
            .map(|b| b.properties.iter().map(|p| p.flags.len()).collect())
            .collect();
        // The last line of `d` isn't its ID, so it clashes with nothing.
        assert_eq!(flags, [vec![1], vec![1], vec![1], vec![1, 0]]);
        assert_eq!(
            blocks[0].properties[0].flags,
            ["Another block has this ID, and ((x)) means the first"]
        );
    }

    #[test]
    fn splitting_must_land_between_characters() {
        let (v, page, ids) = page(&["a😀b"]);
        assert!(matches!(v.split(&ids[0], 2), Err(Error::BadOffset(2))));
        assert!(matches!(v.split(&ids[0], 9), Err(Error::BadOffset(9))));
        assert_eq!(top_level(&v, &page), ["a😀b"], "nothing changed");
        v.split(&ids[0], 3).unwrap();
        assert_eq!(top_level(&v, &page), ["a😀", "b"]);
    }

    #[test]
    fn indenting_nests_under_the_sibling_before() {
        let (v, page, ids) = page(&["one", "two", "three"]);
        assert!(!v.indent(&ids[0]).unwrap(), "nothing before the first");
        assert!(v.indent(&ids[1]).unwrap());
        assert!(
            v.indent(&ids[2]).unwrap(),
            "under the one before, which is now one"
        );
        let e = v.entity(&page).unwrap();
        assert_eq!(texts(&e.blocks), ["one"]);
        assert_eq!(texts(&e.blocks[0].children), ["two", "three"]);
    }

    #[test]
    fn outdenting_follows_the_parent() {
        let (v, page, ids) = page(&["one", "two"]);
        let kid = v.create_block(&ids[0], None, "kid").unwrap();
        assert!(!v.outdent(&ids[0]).unwrap(), "already at the top");
        assert!(v.outdent(&kid).unwrap());
        assert_eq!(top_level(&v, &page), ["one", "kid", "two"]);
    }

    #[test]
    fn blocks_swap_with_their_neighbours() {
        let (v, page, ids) = page(&["a", "b", "c"]);
        assert!(!v.move_sibling(&ids[0], -1).unwrap());
        assert!(!v.move_sibling(&ids[2], 1).unwrap());
        assert!(v.move_sibling(&ids[0], 1).unwrap());
        assert_eq!(top_level(&v, &page), ["b", "a", "c"]);
        assert!(v.move_sibling(&ids[2], -1).unwrap());
        assert_eq!(top_level(&v, &page), ["b", "c", "a"]);
    }

    #[test]
    fn merging_joins_a_block_to_the_one_before_in_reading_order() {
        let (v, page, ids) = page(&["first", "second"]);
        let kid = v.create_block(&ids[0], None, "kid").unwrap();
        // "second" follows "kid" in reading order, not "first".
        let merged = v.merge_into_previous(&ids[1]).unwrap().unwrap();
        assert_eq!(merged, Merged { into: kid, at: 3 });
        let e = v.entity(&page).unwrap();
        assert_eq!(texts(&e.blocks), ["first"]);
        assert_eq!(texts(&e.blocks[0].children), ["kidsecond"]);
    }

    #[test]
    fn merging_leaves_parents_and_first_blocks_alone() {
        let (v, page, ids) = page(&["first", "second"]);
        v.create_block(&ids[1], None, "kid").unwrap();
        assert_eq!(
            v.merge_into_previous(&ids[0]).unwrap(),
            None,
            "nothing before it"
        );
        assert_eq!(
            v.merge_into_previous(&ids[1]).unwrap(),
            None,
            "it has children"
        );
        assert_eq!(top_level(&v, &page), ["first", "second"]);
    }

    #[test]
    fn merging_after_a_property_or_meta_line_starts_a_line_of_its_own() {
        // Run on, `status:: done` would become `status:: doneNext thing`.
        for before in [
            "status:: done",
            "alias:: Janey",
            "A\n##id(id-a)",
            "A\n##inherits",
            "A\n#todo",
            "A\n#todo #work",
            "##value-type:: number",
            "A\n##blob(abc, image/png, 3, a.png)",
        ] {
            let (v, id, ids) = page(&[before, "Next thing"]);
            let merged = v.merge_into_previous(&ids[1]).unwrap().unwrap();
            let joined = format!("{before}\nNext thing");
            assert_eq!(top_level(&v, &id), [joined.as_str()], "{before:?}");
            assert_eq!(merged.at, before.encode_utf16().count() + 1, "{before:?}");
        }
    }

    #[test]
    fn merging_adds_no_line_after_one_that_ends_in_a_newline_or_for_nothing() {
        let (v, id, ids) = page(&["status:: done\n", "Next thing"]);
        let merged = v.merge_into_previous(&ids[1]).unwrap().unwrap();
        assert_eq!(top_level(&v, &id), ["status:: done\nNext thing"]);
        assert_eq!(merged.at, 14);

        let (v, id, ids) = page(&["status:: done", ""]);
        let merged = v.merge_into_previous(&ids[1]).unwrap().unwrap();
        assert_eq!(top_level(&v, &id), ["status:: done"]);
        assert_eq!(merged.at, 13);
    }

    #[test]
    fn merging_two_blocks_that_both_have_an_id_is_refused() {
        // One block would have two, and `((id-b))` would stop resolving.
        for before in ["A\n##id(id-a)", "A\n##id(id-a)\nmore"] {
            let (v, id, ids) = page(&[before, "B\n##id(id-b)"]);
            assert_eq!(v.merge_into_previous(&ids[1]).unwrap(), None, "{before:?}");
            assert_eq!(top_level(&v, &id), [before, "B\n##id(id-b)"]);
        }
        // With one id the block keeps it, and whatever refers to it.
        let (v, id, ids) = page(&["A", "B\n##id(id-b)"]);
        v.merge_into_previous(&ids[1]).unwrap().unwrap();
        assert_eq!(top_level(&v, &id), ["AB\n##id(id-b)"]);
    }

    #[test]
    fn merging_still_joins_after_a_line_that_only_looks_like_a_property() {
        let (v, page, ids) = page(&["a note: about::things", "more"]);
        assert!(v.merge_into_previous(&ids[1]).unwrap().is_some());
        assert_eq!(top_level(&v, &page), ["a note: about::thingsmore"]);
    }

    #[test]
    fn an_empty_block_merges_away_leaving_the_caret_at_the_end_before() {
        let (v, page, ids) = page(&["keep", ""]);
        let merged = v.merge_into_previous(&ids[1]).unwrap().unwrap();
        assert_eq!(
            merged,
            Merged {
                into: ids[0].clone(),
                at: 4
            }
        );
        assert_eq!(top_level(&v, &page), ["keep"]);
    }

    #[test]
    fn new_entities_start_with_an_empty_block() {
        let v = view_with(|_| {});
        let id = v.create_entity("Fresh").unwrap();
        let e = v.entity(&id).unwrap();
        assert_eq!(e.title, "Fresh");
        assert_eq!(texts(&e.blocks), [""]);
        assert_eq!(v.entities().unwrap().len(), 1, "and the index saw it");
    }

    #[test]
    fn edits_travel_as_updates() {
        let (v, page, ids) = page(&["x"]);
        let replica = Graph::blank();
        replica.import(&v.graph().snapshot().unwrap()).unwrap();
        let before = v.graph().version();
        v.splice_text(&ids[0], 1, 0, "y").unwrap();
        v.split(&ids[0], 1).unwrap();
        replica
            .import(&v.graph().updates_since(&before).unwrap())
            .unwrap();
        assert_eq!(top_level(&View::new(replica).unwrap(), &page), ["x", "y"]);
    }
}

/// Edits to several blocks at once, which are one undo step and treat a block
/// with its children as one thing.
mod blocks_together {
    use proptest::collection::vec;
    use proptest::prelude::*;

    use super::*;

    /// A page whose edits can be undone, with `blocks` at its top level.
    fn undoable(blocks: &[&str]) -> (View, String, Vec<String>) {
        let (v, page, ids) = page(blocks);
        v.graph().enable_undo();
        (v, page, ids)
    }

    /// Every block's text in reading order, with how deep it is.
    fn outline(v: &View, page: &str) -> Vec<(usize, String)> {
        fn walk(blocks: &[Block], depth: usize, out: &mut Vec<(usize, String)>) {
            for b in blocks {
                out.push((depth, b.text.clone()));
                walk(&b.children, depth + 1, out);
            }
        }
        let mut out = Vec::new();
        walk(&v.entity(page).unwrap().blocks, 0, &mut out);
        out
    }

    /// A page with blocks grown under it, for the property tests: block `i`
    /// goes under the page or one of the blocks before it, as `parents[i]`
    /// says, with the text `text(i)` gives. Returns the view, the page and the
    /// blocks in the order they were made.
    fn grown(parents: &[usize], text: impl Fn(usize) -> String) -> (View, String, Vec<String>) {
        let (v, page, _) = undoable(&[]);
        let mut ids: Vec<String> = Vec::new();
        for (i, p) in parents.iter().enumerate() {
            let parent = match p % (i + 1) {
                0 => page.clone(),
                n => ids[n - 1].clone(),
            };
            ids.push(v.create_block(&parent, None, &text(i)).unwrap());
        }
        (v, page, ids)
    }

    /// The blocks of `ids` that `chosen` says are chosen.
    fn chosen_of(ids: &[String], chosen: &[bool]) -> Vec<String> {
        ids.iter()
            .zip(chosen)
            .filter(|(_, c)| **c)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// A block and everything under it, in reading order.
    fn subtree(v: &View, block: BlockId) -> Vec<BlockId> {
        let mut out = vec![block];
        for child in v.graph().children(block) {
            out.extend(subtree(v, child));
        }
        out
    }

    /// The outline as `depth:text`, so a test can say what shape it expects.
    fn shape(v: &View, page: &str) -> Vec<String> {
        outline(v, page)
            .into_iter()
            .map(|(depth, text)| format!("{depth}:{text}"))
            .collect()
    }

    #[test]
    fn what_changed_is_named_once_however_many_blocks_it_was_in() {
        let (v, page, ids) = undoable(&["a", "b"]);
        let changed = |before: &Version| v.changed_since(before).unwrap();
        let before = v.graph().version();
        v.delete_blocks(&ids).unwrap();
        let on_page = [v.entity_ref(v.block_id(&page).unwrap()).unwrap()];
        assert_eq!(changed(&before), on_page);

        let before = v.graph().version();
        assert!(v.undo().unwrap());
        assert_eq!(changed(&before), on_page);
        assert_eq!(changed(&v.graph().version()), []);
    }

    /// Two entities with one name read as one, so that is the one to name.
    #[test]
    fn what_changed_in_a_duplicate_is_named_as_what_it_reads_as() {
        let v = View::new(Graph::new()).unwrap();
        let day = "2026-10-26".parse().unwrap();
        let ids = [(); 2].map(|()| quiddity_core::create_journal(v.graph(), day).unwrap());
        v.graph().commit();
        let before = v.graph().version();
        for id in ids {
            v.create_block(&id.to_string(), None, "x").unwrap();
        }
        let first = v.index().unwrap().canonical(ids[1]);
        assert_eq!(first, v.index().unwrap().canonical(ids[0]));
        assert_eq!(
            v.changed_since(&before).unwrap(),
            [v.entity_ref(first).unwrap()]
        );
    }

    #[test]
    fn a_run_indents_under_the_sibling_before_it_and_keeps_its_order() {
        let (v, page, ids) = undoable(&["a", "b", "c", "d"]);
        assert!(v.indent_blocks(&[ids[2].clone(), ids[3].clone()]).unwrap());
        assert_eq!(shape(&v, &page), ["0:a", "0:b", "1:c", "1:d"]);
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["a", "b", "c", "d"], "one step");
    }

    #[test]
    fn a_run_with_nothing_before_it_stays_put() {
        let (v, page, ids) = undoable(&["a", "b", "c"]);
        assert!(!v.indent_blocks(&[ids[0].clone(), ids[1].clone()]).unwrap());
        assert_eq!(top_level(&v, &page), ["a", "b", "c"]);
    }

    #[test]
    fn a_block_chosen_with_its_parent_goes_with_it() {
        let (v, page, ids) = undoable(&["a", "b"]);
        let kid = v.create_block(&ids[1], None, "kid").unwrap();
        assert!(v.indent_blocks(&[kid, ids[1].clone()]).unwrap());
        assert_eq!(
            shape(&v, &page),
            ["0:a", "1:b", "2:kid"],
            "the child stayed a child of its parent"
        );
    }

    #[test]
    fn blocks_in_different_places_each_indent() {
        let (v, page, ids) = undoable(&["a", "b", "c"]);
        v.create_block(&ids[0], None, "kid").unwrap();
        let kid2 = v.create_block(&ids[0], None, "kid2").unwrap();
        assert!(v.indent_blocks(&[kid2, ids[2].clone()]).unwrap());
        assert_eq!(shape(&v, &page), ["0:a", "1:kid", "2:kid2", "0:b", "1:c"]);
    }

    #[test]
    fn a_run_outdents_after_its_parent_in_its_order() {
        let (v, page, ids) = undoable(&["a"]);
        let b = v.create_block(&ids[0], None, "b").unwrap();
        let c = v.create_block(&ids[0], None, "c").unwrap();
        v.create_block(&ids[0], None, "d").unwrap();
        assert!(v.outdent_blocks(&[b, c]).unwrap());
        assert_eq!(
            shape(&v, &page),
            ["0:a", "1:d", "0:b", "0:c"],
            "what wasn't chosen stays with its parent"
        );
        assert!(v.undo().unwrap());
        assert_eq!(shape(&v, &page), ["0:a", "1:b", "1:c", "1:d"], "one step");
    }

    #[test]
    fn blocks_at_the_top_level_have_nowhere_to_outdent_to() {
        let (v, page, ids) = undoable(&["a", "b"]);
        assert!(!v.outdent_blocks(&ids).unwrap());
        assert_eq!(top_level(&v, &page), ["a", "b"]);
    }

    #[test]
    fn something_that_isnt_a_block_changes_nothing() {
        let (v, page, ids) = undoable(&["a", "b"]);
        assert!(
            v.indent_blocks(&[ids[1].clone(), "nonsense".into()])
                .is_err()
        );
        assert!(v.outdent_blocks(&["nonsense".into()]).is_err());
        assert_eq!(top_level(&v, &page), ["a", "b"]);
    }

    #[test]
    fn a_run_moves_as_a_run() {
        let (v, page, ids) = undoable(&["a", "b", "c", "d", "e"]);
        let run = [ids[1].clone(), ids[2].clone()];
        assert!(v.move_blocks(&run, 1).unwrap());
        assert_eq!(top_level(&v, &page), ["a", "d", "b", "c", "e"]);
        assert!(v.move_blocks(&run, -1).unwrap());
        assert!(v.move_blocks(&run, -1).unwrap());
        assert_eq!(top_level(&v, &page), ["b", "c", "a", "d", "e"]);
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["a", "b", "c", "d", "e"], "one step");
    }

    #[test]
    fn a_run_stops_at_the_end_whole() {
        let (v, page, ids) = undoable(&["a", "b", "c"]);
        let run = [ids[0].clone(), ids[1].clone()];
        assert!(!v.move_blocks(&run, -1).unwrap(), "already first");
        assert_eq!(top_level(&v, &page), ["a", "b", "c"]);
        let run = [ids[1].clone(), ids[2].clone()];
        assert!(!v.move_blocks(&run, 1).unwrap(), "already last");
        assert_eq!(top_level(&v, &page), ["a", "b", "c"]);
    }

    #[test]
    fn blocks_with_a_gap_between_them_each_move() {
        let (v, page, ids) = undoable(&["a", "b", "c", "d"]);
        assert!(
            v.move_blocks(&[ids[1].clone(), ids[3].clone()], -1)
                .unwrap()
        );
        assert_eq!(top_level(&v, &page), ["b", "a", "d", "c"]);
    }

    #[test]
    fn a_block_moves_with_its_children_and_a_child_chosen_with_it_stays_in() {
        let (v, page, ids) = undoable(&["a", "b", "c"]);
        let kid = v.create_block(&ids[1], None, "kid").unwrap();
        assert!(v.move_blocks(&[kid, ids[1].clone()], -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:b", "1:kid", "0:a", "0:c"]);
    }

    #[test]
    fn moving_stops_at_the_top_and_bottom_of_the_entity() {
        let (v, page, ids) = undoable(&["a", "b"]);
        assert!(!v.move_blocks(&[ids[0].clone()], -1).unwrap());
        assert!(!v.move_blocks(&[ids[1].clone()], 1).unwrap());
        assert_eq!(top_level(&v, &page), ["a", "b"]);
        assert!(v.move_blocks(&["nonsense".into()], 1).is_err());
    }

    /// `a` and `b` at the top, with the given children under each.
    fn two_parents(
        v: &View,
        ids: &[String],
        under_a: &[&str],
        under_b: &[&str],
    ) -> (Vec<String>, Vec<String>) {
        let kids = |parent: &String, texts: &[&str]| {
            texts
                .iter()
                .map(|t| v.create_block(parent, None, t).unwrap())
                .collect::<Vec<_>>()
        };
        (kids(&ids[0], under_a), kids(&ids[1], under_b))
    }

    #[test]
    fn the_first_child_moves_up_into_the_end_of_the_parent_before() {
        let (v, page, ids) = undoable(&["A", "B"]);
        let (_, b) = two_parents(&v, &ids, &["a1"], &["b1", "b2"]);
        assert!(v.move_blocks(&[b[0].clone()], -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:A", "1:a1", "1:b1", "0:B", "1:b2"]);
        assert!(v.undo().unwrap());
        assert_eq!(shape(&v, &page), ["0:A", "1:a1", "0:B", "1:b1", "1:b2"]);
    }

    #[test]
    fn the_last_child_moves_down_into_the_start_of_the_parent_after() {
        let (v, page, ids) = undoable(&["A", "B"]);
        let (a, _) = two_parents(&v, &ids, &["a1", "a2"], &["b1"]);
        assert!(v.move_sibling(&a[1], 1).unwrap());
        assert_eq!(shape(&v, &page), ["0:A", "1:a1", "0:B", "1:a2", "1:b1"]);
    }

    #[test]
    fn with_no_parent_beyond_a_child_steps_out_beside_its_own() {
        let (v, page, ids) = undoable(&["A", "B"]);
        let (a, _) = two_parents(&v, &ids, &["a1", "a2"], &[]);
        // Nothing before A, so up goes out above it...
        assert!(v.move_sibling(&a[0], -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:a1", "0:A", "1:a2", "0:B"]);
        // ...and nothing after B, so down goes out below it.
        let kid = v.create_block(&ids[1], None, "b1").unwrap();
        assert!(v.move_sibling(&kid, 1).unwrap());
        assert_eq!(shape(&v, &page), ["0:a1", "0:A", "1:a2", "0:B", "0:b1"]);
    }

    #[test]
    fn an_entitys_properties_block_takes_no_children() {
        let (v, page, ids) = undoable(&["type:: thing", "B"]);
        let kid = v.create_block(&ids[1], None, "kid").unwrap();
        assert!(v.move_sibling(&kid, -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:type:: thing", "0:kid", "0:B"]);
    }

    #[test]
    fn enter_at_the_start_of_the_properties_block_leaves_it_first() {
        let (v, page, ids) = undoable(&["alias:: Janey", "B"]);
        let created = v.split(&ids[0], 0).unwrap();
        assert_eq!(shape(&v, &page), ["0:alias:: Janey", "0:", "0:B"]);
        assert_ne!(created, ids[0]);
        assert_eq!(
            v.graph().children(v.block_id(&page).unwrap())[1].to_string(),
            created
        );
    }

    #[test]
    fn nothing_moves_above_or_displaces_the_properties_block() {
        let (v, page, ids) = undoable(&["type:: thing", "B"]);
        assert!(!v.move_sibling(&ids[1], -1).unwrap());
        assert!(!v.move_sibling(&ids[0], 1).unwrap());
        assert!(!v.move_blocks(&[ids[1].clone()], -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:type:: thing", "0:B"]);
    }

    #[test]
    fn a_block_indented_under_the_properties_block_cant_leave_above_it() {
        let (v, page, ids) = undoable(&["type:: thing", "B"]);
        assert!(v.indent(&ids[1]).unwrap());
        assert!(!v.move_sibling(&ids[1], -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:type:: thing", "1:B"]);
    }

    #[test]
    fn a_run_holding_the_properties_block_stays_whole() {
        let (v, page, ids) = undoable(&["type:: thing", "B", "C"]);
        assert!(!v.move_blocks(&[ids[0].clone(), ids[1].clone()], 1).unwrap());
        assert_eq!(shape(&v, &page), ["0:type:: thing", "0:B", "0:C"]);
    }

    #[test]
    fn a_separate_run_moves_though_another_holds_the_properties_block() {
        let (v, page, ids) = undoable(&["type:: thing", "B", "C", "D"]);
        assert!(v.move_blocks(&[ids[0].clone(), ids[2].clone()], 1).unwrap());
        assert_eq!(shape(&v, &page), ["0:type:: thing", "0:B", "0:D", "0:C"]);
    }

    #[test]
    fn a_run_leaves_its_parent_whole_and_in_order() {
        let (v, page, ids) = undoable(&["A", "B"]);
        let (_, b) = two_parents(&v, &ids, &["a1"], &["b1", "b2", "b3"]);
        assert!(v.move_blocks(&[b[0].clone(), b[1].clone()], -1).unwrap());
        assert_eq!(
            shape(&v, &page),
            ["0:A", "1:a1", "1:b1", "1:b2", "0:B", "1:b3"]
        );
        // And back down, into the start of the parent after.
        let (v, page, ids) = undoable(&["A", "B"]);
        let (a, _) = two_parents(&v, &ids, &["a1", "a2", "a3"], &["b1"]);
        assert!(v.move_blocks(&[a[1].clone(), a[2].clone()], 1).unwrap());
        assert_eq!(
            shape(&v, &page),
            ["0:A", "1:a1", "0:B", "1:a2", "1:a3", "1:b1"]
        );
    }

    #[test]
    fn a_block_wont_move_into_a_parent_that_is_chosen_and_stuck() {
        // `b` can't move down: it is last. `kid`, the last child of `a`, would
        // go into the next parent, which is `b`, so it stays out of it.
        let (v, page, ids) = undoable(&["a", "b"]);
        let kid = v.create_block(&ids[0], None, "kid").unwrap();
        assert!(!v.move_blocks(&[kid, ids[1].clone()], 1).unwrap());
        assert_eq!(shape(&v, &page), ["0:a", "1:kid", "0:b"]);
    }

    #[test]
    fn a_blocks_children_go_with_it_across_parents() {
        let (v, page, ids) = undoable(&["A", "B"]);
        let (_, b) = two_parents(&v, &ids, &["a1"], &["b1"]);
        v.create_block(&b[0], None, "deep").unwrap();
        assert!(v.move_sibling(&b[0], -1).unwrap());
        assert_eq!(shape(&v, &page), ["0:A", "1:a1", "1:b1", "2:deep", "0:B"]);
    }

    #[test]
    fn deleting_takes_the_children_and_is_one_step() {
        let (v, page, ids) = undoable(&["a", "b", "c", "d"]);
        let kid = v.create_block(&ids[1], None, "kid").unwrap();
        let grandkid = v.create_block(&kid, None, "grandkid").unwrap();
        // The child is chosen along with its parent, and isn't counted again.
        let doomed = [ids[1].clone(), grandkid, ids[3].clone(), kid];
        assert_eq!(v.delete_blocks(&doomed).unwrap(), 2);
        assert_eq!(top_level(&v, &page), ["a", "c"]);
        assert!(v.undo().unwrap());
        assert_eq!(
            shape(&v, &page),
            ["0:a", "0:b", "1:kid", "2:grandkid", "0:c", "0:d"]
        );
    }

    #[test]
    fn deleting_nothing_or_something_that_isnt_a_block_deletes_nothing() {
        let (v, page, ids) = undoable(&["a", "b"]);
        assert_eq!(v.delete_blocks(&[]).unwrap(), 0);
        assert!(
            v.delete_blocks(&[ids[0].clone(), "nonsense".into()])
                .is_err()
        );
        assert_eq!(
            v.delete_blocks(std::slice::from_ref(&page)).unwrap(),
            0,
            "an entity is deleted as one, not as a block"
        );
        assert_eq!(top_level(&v, &page), ["a", "b"]);
    }

    #[test]
    fn copying_writes_an_outline_with_each_block_once() {
        let (v, _, ids) = undoable(&["a", "b", "c"]);
        let kid = v.create_block(&ids[0], None, "kid").unwrap();
        // A child chosen with its parent is part of it, not a second copy.
        let all = [ids[0].clone(), kid, ids[2].clone()];
        assert_eq!(v.copy_blocks(&all).unwrap(), "- a\n\t- kid\n- c\n");
        assert_eq!(v.copy_blocks(&[]).unwrap(), "");
        assert!(v.copy_blocks(&["nonsense".into()]).is_err());
    }

    #[test]
    fn copying_keeps_a_blocks_lines_together() {
        let (v, _, ids) = undoable(&["one\ntwo"]);
        assert_eq!(v.copy_blocks(&ids).unwrap(), "- one\n  two\n");
    }

    #[test]
    fn pasting_adds_the_outline_after_a_block_among_its_siblings() {
        let (v, page, ids) = undoable(&["a", "z"]);
        let kid = v.create_block(&ids[0], None, "kid").unwrap();
        let made = v.paste_blocks(&ids[0], "- x\n\t- y\n- w\n").unwrap();
        assert_eq!(made.len(), 3, "the child is counted too");
        assert_eq!(
            shape(&v, &page),
            ["0:a", "1:kid", "0:x", "1:y", "0:w", "0:z"]
        );
        // Beside a nested block, it is among that block's siblings.
        v.paste_blocks(&kid, "- n\n").unwrap();
        assert_eq!(
            shape(&v, &page),
            ["0:a", "1:kid", "1:n", "0:x", "1:y", "0:w", "0:z"]
        );
        assert!(v.undo().unwrap());
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["a", "z"], "one step each");
    }

    #[test]
    fn text_is_an_outline_only_if_it_starts_with_a_bullet() {
        use crate::{PastedText::*, classify_paste};
        assert_eq!(classify_paste(""), Plain);
        assert_eq!(classify_paste("words"), Plain);
        assert_eq!(classify_paste("a - b\n- c"), Plain, "the dash isn't first");
        assert_eq!(
            classify_paste("-not a bullet\n- x"),
            Plain,
            "no space after it"
        );
        assert_eq!(
            classify_paste("title:: x\n\n- a\n- b\n"),
            Plain,
            "starts with a property"
        );
        assert_eq!(classify_paste("- a\n- b\n"), Outline);
        assert_eq!(
            classify_paste("\n  \t- a\n- b"),
            Outline,
            "after blank space"
        );
        assert_eq!(
            classify_paste("- a\n\t- b\n"),
            Outline,
            "a block with a child"
        );
    }

    #[test]
    fn one_bullet_is_the_blocks_text_without_it() {
        use crate::{PastedText::*, classify_paste};
        assert_eq!(classify_paste("- a\n"), Block("a".into()));
        assert_eq!(classify_paste("- one\n  two\n"), Block("one\ntwo".into()));
        assert_eq!(
            classify_paste("- - x\n"),
            Block("- x".into()),
            "its own dash stays"
        );
        assert_eq!(classify_paste("-\n"), Block(String::new()));
    }

    #[test]
    fn pasting_into_a_block_goes_after_it() {
        let (v, page, ids) = undoable(&["a", "z"]);
        let made = v.paste_into_block(&ids[0], "- x\n\t- y\n- w\n").unwrap();
        assert_eq!(made.len(), 3);
        assert_eq!(shape(&v, &page), ["0:a", "0:x", "1:y", "0:w", "0:z"]);
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["a", "z"], "one step");
    }

    #[test]
    fn pasting_into_an_empty_block_takes_its_place() {
        let (v, page, ids) = undoable(&["a", "", "z"]);
        let made = v.paste_into_block(&ids[1], "- x\n- y\n").unwrap();
        assert_eq!(made.len(), 2);
        assert_eq!(top_level(&v, &page), ["a", "x", "y", "z"]);
        assert!(v.undo().unwrap());
        assert_eq!(
            top_level(&v, &page),
            ["a", "", "z"],
            "the empty block is back"
        );
    }

    #[test]
    fn an_empty_block_with_children_or_a_paste_of_nothing_is_left_alone() {
        let (v, page, ids) = undoable(&["a", ""]);
        v.create_block(&ids[1], None, "kid").unwrap();
        v.paste_into_block(&ids[1], "- x\n- y\n").unwrap();
        assert_eq!(
            shape(&v, &page),
            ["0:a", "0:", "1:kid", "0:x", "0:y"],
            "it has a child, so it is kept"
        );
        let (v, page, ids) = undoable(&["a", ""]);
        assert!(v.paste_into_block(&ids[1], "").unwrap().is_empty());
        assert_eq!(
            top_level(&v, &page),
            ["a", ""],
            "nothing came, so nothing went"
        );
    }

    #[test]
    fn the_blocks_made_come_back_in_reading_order() {
        let (v, _, ids) = undoable(&["a"]);
        let made = v.paste_blocks(&ids[0], "- x\n\t- y\n- w\n").unwrap();
        let texts: Vec<_> = made.iter().map(|id| v.block_text(id).unwrap()).collect();
        assert_eq!(texts, ["x", "y", "w"]);
    }

    #[test]
    fn text_that_is_not_an_outline_is_one_block_and_nothing_is_none() {
        let (v, page, ids) = undoable(&["a"]);
        assert_eq!(v.paste_blocks(&ids[0], "just words").unwrap().len(), 1);
        assert_eq!(v.paste_blocks(&ids[0], "").unwrap().len(), 0);
        assert_eq!(top_level(&v, &page), ["a", "just words"]);
    }

    #[test]
    fn a_title_is_left_out_and_properties_are_a_block() {
        let (v, page, ids) = undoable(&["a"]);
        v.paste_blocks(&ids[0], "title:: Other\ntype:: thing\n\n- x\n")
            .unwrap();
        assert_eq!(top_level(&v, &page), ["a", "type:: thing", "x"]);
    }

    #[test]
    fn pasting_after_something_that_isnt_a_block_pastes_nothing() {
        let (v, page, ids) = undoable(&["a"]);
        assert!(v.paste_blocks("nonsense", "- x\n").is_err());
        assert!(
            v.paste_blocks(&page, "- x\n").is_err(),
            "an entity has no siblings"
        );
        assert_eq!(top_level(&v, &page), ["a"]);
        drop(ids);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Indenting never reorders what is read, whichever blocks are
        /// chosen, and takes one undo step to take back. (Outdenting does
        /// reorder: a block lands after its parent's other children.)
        #[test]
        fn indenting_blocks_keeps_the_reading_order_and_undoes_whole(
            parents in vec(0usize..10, 1..9),
            chosen in vec(any::<bool>(), 9),
        ) {
            let (v, page, ids) = grown(&parents, |i| i.to_string());
            let before = outline(&v, &page);
            let picked = chosen_of(&ids, &chosen);
            let moved = v.indent_blocks(&picked).unwrap();
            let after = outline(&v, &page);
            let read = |o: &[(usize, String)]| o.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
            prop_assert_eq!(read(&before), read(&after));
            prop_assert_eq!(moved, before != after);
            if moved {
                prop_assert!(v.undo().unwrap());
                prop_assert_eq!(outline(&v, &page), before);
            }
        }

        /// What copying makes is told apart the way it should be: nothing is
        /// plain, one block with nothing under it is that block's text, and
        /// anything bigger is an outline.
        #[test]
        fn a_copy_is_classified_by_what_it_holds(
            parents in vec(0usize..10, 1..7),
            texts in vec("[a-z]{1,3}( [a-z]{1,2})?(\\n[a-z][a-z ]{0,2})?", 7),
            chosen in vec(any::<bool>(), 7),
        ) {
            use crate::{PastedText, classify_paste};
            let (v, _page, ids) = grown(&parents, |i| texts[i].clone());
            let picked = chosen_of(&ids, &chosen);
            let tops = v.top_blocks(&picked).unwrap();
            let count: usize = tops.iter().map(|&t| subtree(&v, t).len()).sum();
            let copied = v.copy_blocks(&picked).unwrap();
            let expected = match count {
                0 => PastedText::Plain,
                1 => PastedText::Block(v.graph().text(tops[0]).unwrap()),
                _ => PastedText::Outline,
            };
            prop_assert_eq!(classify_paste(&copied), expected);
        }

        /// What is copied is what is pasted: the outline of the blocks, texts
        /// with lines and spaces and all, comes back as new blocks, and one
        /// undo takes them away.
        #[test]
        fn pasting_a_copy_makes_the_same_blocks(
            parents in vec(0usize..10, 1..7),
            texts in vec("[a-z]{0,3}( [a-z]{1,2})?(\\n[a-z][a-z ]{0,2})?", 7),
            chosen in vec(any::<bool>(), 7),
        ) {
            let (v, page, ids) = grown(&parents, |i| texts[i].clone());
            let picked = chosen_of(&ids, &chosen);
            let copied = v.copy_blocks(&picked).unwrap();
            let tops = v.top_blocks(&picked).unwrap();
            let before = outline(&v, &page);
            let made = v.paste_blocks(&ids[0], &copied).unwrap();
            // However deep the copied blocks were, the copy has them from the top.
            let original: Vec<_> = tops
                .iter()
                .flat_map(|&t| subtree(&v, t))
                .map(|b| v.block_text(&b.to_string()).unwrap())
                .collect();
            let pasted: Vec<_> = made.iter().map(|id| v.block_text(id).unwrap()).collect();
            prop_assert_eq!(pasted, original);
            if !made.is_empty() {
                prop_assert!(v.undo().unwrap());
            }
            prop_assert_eq!(outline(&v, &page), before);
        }

        /// Moving takes blocks whole, and leaves the rest as it was: the
        /// blocks that weren't moved stay in the order they were read in,
        /// whichever parent the others went to, and one undo takes it all back.
        #[test]
        fn moving_blocks_takes_them_whole_and_leaves_the_rest_in_order(
            parents in vec(0usize..10, 1..9),
            chosen in vec(any::<bool>(), 9),
            up in any::<bool>(),
        ) {
            let (v, page, ids) = grown(&parents, |i| i.to_string());
            let picked = chosen_of(&ids, &chosen);
            let tops = v.top_blocks(&picked).unwrap();
            let moving: std::collections::BTreeSet<BlockId> =
                tops.iter().flat_map(|&t| subtree(&v, t)).collect();
            let whole = |v: &View| -> Vec<Vec<BlockId>> {
                tops.iter().map(|&t| subtree(v, t)).collect()
            };
            let staying = |v: &View| -> Vec<BlockId> {
                let root: BlockId = page.parse().unwrap();
                subtree(v, root)
                    .into_iter()
                    .filter(|b| *b != root && !moving.contains(b))
                    .collect()
            };
            let before = outline(&v, &page);
            let (whole_before, staying_before) = (whole(&v), staying(&v));
            let moved = v.move_blocks(&picked, if up { -1 } else { 1 }).unwrap();
            prop_assert_eq!(whole(&v), whole_before, "each came with its children");
            prop_assert_eq!(staying(&v), staying_before, "the rest kept its order");
            prop_assert_eq!(moved, before != outline(&v, &page));
            if moved {
                prop_assert!(v.undo().unwrap());
                prop_assert_eq!(outline(&v, &page), before);
            }
        }
    }
}

mod properties {
    use super::*;
    use crate::{Property, PropertyValue};

    /// The properties of a lone block with this text.
    fn of(text: &str) -> Vec<Property> {
        let (v, page, _) = page(&[text]);
        v.entity(&page).unwrap().blocks.remove(0).properties
    }

    fn text_value(s: &str) -> Option<PropertyValue> {
        Some(PropertyValue::Text { text: s.to_owned() })
    }

    #[test]
    fn line_properties_come_with_their_value_and_where_they_are() {
        let src = "prose\nstatus:: done\nrating:: 4";
        let props = of(src);
        assert_eq!(props.len(), 2);
        assert_eq!(props[0].key, "status");
        assert_eq!(props[0].value, text_value("done"));
        assert!(!props[0].inline);
        assert_eq!(&src[props[0].start..props[0].end], "status:: done");
        assert_eq!(&src[props[1].start..props[1].end], "rating:: 4");
    }

    /// The first block starts like a properties block, so only its property,
    /// tag and `##` lines are chips; the prose is text, and the entity says so.
    #[test]
    fn a_properties_block_has_chips_for_its_lines_only() {
        let src = "kind:: a\nMet [[Bob]] #summit\n#friend";
        let (v, page, _) = page(&[src]);
        let entity = v.entity(&page).unwrap();
        let keys: Vec<_> = entity.blocks[0]
            .properties
            .iter()
            .map(|p| p.key.as_str())
            .collect();
        assert_eq!(keys, ["kind", "friend"]);
        assert!(
            entity.blocks[0]
                .properties
                .iter()
                .all(|p| p.flags.is_empty())
        );
        assert_eq!(
            entity.flags,
            ["Not a property or a tag, so it is only text: Met [[Bob]] #summit"]
        );
        assert!(entity.links.is_empty(), "no link is read from the prose");
    }

    /// A property line in an ordinary block still has a chip, but says it
    /// does nothing there, `id::` included. A tag is fine, and so is `##id`.
    #[test]
    fn property_lines_in_ordinary_blocks_are_flagged() {
        let (v, page, _) = page(&[
            "first\nkind:: a",
            "role:: b\nid:: abc\n#tag\n##id(abc)\n##id\n##key(x)",
        ]);
        let blocks = v.entity(&page).unwrap().blocks;
        let flags = |b: usize| -> Vec<(String, usize)> {
            blocks[b]
                .properties
                .iter()
                .map(|p| (p.key.clone(), p.flags.len()))
                .collect()
        };
        assert_eq!(
            flags(0),
            [("kind".to_owned(), 1)],
            "even in the first block"
        );
        assert_eq!(
            flags(1),
            [
                ("role".to_owned(), 1),
                ("id".to_owned(), 1),
                ("tag".to_owned(), 0),
                ("id".to_owned(), 0),
                ("id".to_owned(), 1),
                ("key".to_owned(), 1),
            ],
            "a later block isn't a properties block, however it starts: `id::` has no \
             effect, `##id(abc)` is fine, a bare `##id` needs an ID, and any other `##` \
             line has no effect"
        );
        assert_eq!(blocks[1].properties[4].flags, ["Needs an ID: ##id(abc)"]);
        assert_eq!(
            blocks[0].properties[0].flags,
            ["Has no effect outside an entity's properties block"]
        );
    }

    /// A tag's key goes to the entity it names, if there is one; a property's
    /// goes to the entity that defines it.
    #[test]
    fn a_tag_chip_goes_to_the_entity_it_names() {
        let v = view_with(|g| {
            g.create_entity("person", &[]).unwrap();
            // Defines a property of the same name as a tag, which isn't it.
            g.create_entity("status", &[]).unwrap();
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "#person #nobody #status\nstatus:: ok\nperson:: x");
        });
        let page = id_of(&v, "Page");
        let chips = v.entity(&page).unwrap().blocks.remove(0).properties;
        let definition = |i: usize| chips[i].definition.clone();
        assert_eq!(
            chips.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(),
            ["person", "nobody", "status", "status", "person"]
        );
        assert_eq!(
            definition(0),
            Some(id_of(&v, "person")),
            "a tag goes to the entity"
        );
        assert_eq!(definition(1), None, "nobody has made it");
        assert_eq!(
            definition(2),
            Some(id_of(&v, "status")),
            "that entity is named for it"
        );
        assert_eq!(
            definition(3),
            Some(id_of(&v, "status")),
            "a property goes to its definition"
        );
        assert_eq!(
            definition(4),
            Some(id_of(&v, "person")),
            "an entity is the definition of the property of its own name, tag or not"
        );
    }

    #[test]
    fn tags_are_inline_and_have_no_value() {
        let src = "see #urgent and #due(friday) ok";
        let props = of(src);
        let keys: Vec<_> = props.iter().map(|p| (p.key.as_str(), p.inline)).collect();
        assert_eq!(keys, [("urgent", true), ("due", true)]);
        assert!(props.iter().all(|p| p.value.is_none()));
        assert_eq!(&src[props[1].start..props[1].end], "#due");
    }

    #[test]
    fn meta_lines_show_their_parameter_or_their_value() {
        let src = "##values(#a)\n##tag:: [x, y]\n##journal";
        let props = of(src);
        let seen: Vec<_> = props.iter().map(|p| (p.key.as_str(), p.meta)).collect();
        assert_eq!(seen, [("values", true), ("tag", true), ("journal", true)]);
        assert_eq!(props[0].value, text_value("#a"));
        assert_eq!(
            props[1].value,
            Some(PropertyValue::List {
                items: vec![
                    PropertyValue::Text { text: "x".into() },
                    PropertyValue::Text { text: "y".into() }
                ]
            })
        );
        assert_eq!(props[2].value, None);
    }

    #[test]
    fn offsets_count_utf16_units_not_bytes() {
        let src = "😀 é\nkey:: v";
        let props = of(src);
        let units: Vec<u16> = src.encode_utf16().collect();
        let written = String::from_utf16(&units[props[0].start..props[0].end]).unwrap();
        assert_eq!(written, "key:: v");
        assert_eq!(
            props[0].start, 5,
            "emoji is two units, é one, a space, a newline"
        );
    }

    /// The value and links of `knows` as written in `written`, where `knows`
    /// is a reference property and `Jane` and `Smith, John` exist.
    fn knows(written: &str) -> (Option<PropertyValue>, Vec<(String, bool)>) {
        let v = view_with(|g| {
            let knows = g.create_entity("knows", &[]).unwrap();
            note(g, knows, "##value-type(ref)");
            g.create_entity("Jane", &[]).unwrap();
            g.create_entity("Smith, John", &[]).unwrap();
            let a = g.create_entity("A", &[]).unwrap();
            note(g, a, &format!("knows:: {written}"));
        });
        let a = id_of(&v, "A");
        let mut entity = v.entity(&a).unwrap();
        let value = entity.blocks[0].properties[0].value.take();
        let links = entity
            .links
            .iter()
            .map(|(k, l)| (k.clone(), matches!(l.target, LinkTarget::Entity { .. })))
            .collect();
        (value, links)
    }

    /// A reference property is the same whether or not its items are in
    /// brackets, and `[[…]]` is how a name with a comma is written.
    #[test]
    fn a_reference_property_reads_alike_with_or_without_brackets() {
        let (bracketed, _) = knows("[[Jane]], [[Smith, John]]");
        for written in [
            "Jane, [[Smith, John]]",
            "[Jane, [[Smith, John]]]",
            " Jane ,[[Smith, John]] ",
        ] {
            let (value, links) = knows(written);
            assert_eq!(value, bracketed, "{written}");
            let names: Vec<_> = links.iter().map(|(k, _)| k.as_str()).collect();
            assert_eq!(names, ["Jane", "Smith, John"], "{written}");
            assert!(
                links.iter().all(|(_, found)| *found),
                "{written}: {links:?}"
            );
        }
        let Some(PropertyValue::List { items }) = bracketed else {
            panic!("a list")
        };
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[1], PropertyValue::Link { name, .. } if name == "Smith, John"));
        // One item is no list, unless it was written as one.
        let single = knows("Jane").0;
        assert_eq!(single, knows("[[Jane]]").0);
        assert!(matches!(single, Some(PropertyValue::Link { .. })));
        let Some(PropertyValue::List { items }) = knows("[Jane]").0 else {
            panic!("a list of one")
        };
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn text_shows_the_links_written_in_it() {
        let props = of("note:: met [[Jane]] at lunch");
        let Some(PropertyValue::Parts { items }) = &props[0].value else {
            panic!("parts")
        };
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[0],
            PropertyValue::Text {
                text: "met ".into()
            }
        );
        assert!(matches!(&items[1], PropertyValue::Link { name, .. } if name == "Jane"));
        assert_eq!(
            items[2],
            PropertyValue::Text {
                text: " at lunch".into()
            }
        );
    }

    #[test]
    fn values_can_be_links_block_refs_and_lists() {
        let props = of("a:: [[Some Page]]\nb:: ((abc))\nc:: [x, [[Y]]]");
        assert_eq!(
            props[0].value,
            Some(PropertyValue::Link {
                name: "Some Page".into(),
                key: "Some Page".into()
            })
        );
        assert_eq!(
            props[1].value,
            Some(PropertyValue::Ref { id: "abc".into() })
        );
        let Some(PropertyValue::List { items }) = &props[2].value else {
            panic!("a list")
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], PropertyValue::Text { text: "x".into() });
        assert!(matches!(&items[1], PropertyValue::Link { name, .. } if name == "Y"));
    }

    #[test]
    fn a_link_reports_its_name_apart_from_its_qualifiers() {
        let v = view_with(|g| {
            let e = g.create_entity("Source", &[]).unwrap();
            note(g, e, "see [[Jane #type(person)#born(1970)]] and [[Plain]]");
        });
        let links = v.entity(&id_of(&v, "Source")).unwrap().links;
        let jane = &links["Jane#type(person)#born(1970)"];
        assert_eq!(jane.name, "Jane");
        assert_eq!(jane.qualifiers, "#type(person)#born(1970)");
        assert_eq!(links["Plain"].name, "Plain");
        assert_eq!(links["Plain"].qualifiers, "");
    }

    #[test]
    fn a_links_key_finds_it_in_the_entitys_links() {
        let v = view_with(|g| {
            g.create_entity("Target", &[]).unwrap();
            let e = g.create_entity("Source", &[]).unwrap();
            note(g, e, "ref:: [[Target#type(thing)]]");
        });
        let e = v.entity(&id_of(&v, "Source")).unwrap();
        let Some(PropertyValue::Link { key, .. }) = &e.blocks[0].properties[0].value else {
            panic!("a link value")
        };
        assert!(e.links.contains_key(key), "{key:?} in {:?}", e.links.keys());
    }

    #[test]
    fn code_is_not_properties() {
        assert!(of("```\nnot:: a property\n```").is_empty());
        assert!(of("plain prose").is_empty());
    }

    #[test]
    fn references_carry_them_too() {
        let v = view_with(|g| {
            g.create_entity("Alpha", &[]).unwrap();
            let b = g.create_entity("Beta", &[]).unwrap();
            note(g, b, "[[Alpha]] mentioned\nstate:: open");
        });
        let refs = v.references(&id_of(&v, "Alpha")).unwrap();
        assert_eq!(refs[0].blocks[0].properties[0].key, "state");
    }
}

mod rename {
    use super::*;

    #[test]
    fn links_to_the_old_name_still_resolve() {
        let v = view_with(|g| {
            g.create_entity("Old name", &[]).unwrap();
            let other = g.create_entity("Other", &[]).unwrap();
            note(g, other, "see [[Old name]]");
        });
        let id = id_of(&v, "Old name");
        assert!(v.rename_entity(&id, "New name").unwrap());
        let e = v.entity(&id).unwrap();
        assert_eq!(e.title, "New name");
        assert_eq!(e.id, id, "the same entity");
        assert_eq!(titles(&v.references(&id).unwrap()), ["Other"]);
        let other = v.entity(&id_of(&v, "Other")).unwrap();
        assert_eq!(other.links["Old name"].target, LinkTarget::Entity { id });
    }

    #[test]
    fn the_old_name_is_visible_as_an_alias_in_the_properties() {
        let (v, page, _) = page(&["a note"]);
        v.rename_entity(&page, "Renamed").unwrap();
        let e = v.entity(&page).unwrap();
        assert_eq!(e.blocks[0].text, "alias:: Page");
        assert_eq!(e.blocks[0].properties[0].key, "alias");
        assert_eq!(texts(&e.blocks), ["alias:: Page", "a note"]);
    }

    #[test]
    fn the_same_name_and_an_empty_one_do_nothing() {
        let (v, page, _) = page(&["x"]);
        assert!(!v.rename_entity(&page, "Page").unwrap());
        assert!(v.rename_entity(&page, "  ").is_err());
        assert_eq!(v.entity(&page).unwrap().title, "Page");
        assert_eq!(top_level(&v, &page), ["x"], "no alias was added");
    }

    #[test]
    fn journals_cannot_be_renamed() {
        let v = view_with(|g| {
            g.create_entity("Ordinary", &[]).unwrap();
        });
        let day = v.ensure_journal(today()).unwrap();
        assert!(!v.entity(&day.id).unwrap().renamable);
        assert!(matches!(
            v.rename_entity(&day.id, "x"),
            Err(Error::NotRenamable(_))
        ));
        assert_eq!(v.entity(&day.id).unwrap().title, "2026-10-26", "untouched");
        assert!(v.entity(&id_of(&v, "Ordinary")).unwrap().renamable);
    }

    /// A tag is a link, so it reaches a journal by any name a link does. A
    /// property's definition is only ever found by name or alias.
    #[test]
    fn a_tag_chip_follows_a_journal_alias_as_a_link_would() {
        let (v, page, _) = page(&["#25-12-2026"]);
        v.set_journal_aliases(vec!["DD-MM-YYYY".to_owned()])
            .unwrap();
        let day = v.ensure_journal("2026-12-25".parse().unwrap()).unwrap().id;
        let chip = &v.entity(&page).unwrap().blocks[0].properties[0];
        assert_eq!(chip.definition.as_deref(), Some(day.as_str()));
    }

    /// Deleting every entity a tag could mean leaves it with nowhere to go, as
    /// it would a link; a property's value is not such a use.
    #[test]
    fn a_tag_that_could_mean_only_what_is_deleted_depends_on_it() {
        let v = view_with(|g| {
            g.create_entity("Twin", &[]).unwrap();
            g.create_entity("Twin", &[]).unwrap();
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "#Twin");
        });
        let twins: Vec<String> = v
            .entities()
            .unwrap()
            .into_iter()
            .filter(|e| e.title == "Twin")
            .map(|e| e.id)
            .collect();
        assert_eq!(v.dependents(&twins).unwrap().links, 1);
        assert_eq!(v.dependents(&twins[..1]).unwrap().links, 0);
    }

    /// A property entity is found by name, and a rename keeps the old name as
    /// an alias, so the property's key still finds it.
    #[test]
    fn renaming_a_property_entity_keeps_its_key() {
        let (v, page, _) = page(&["rating:: 5"]);
        let rating = v.define_property("rating").unwrap();
        assert!(v.entity(&rating).unwrap().renamable);
        assert!(v.rename_entity(&rating, "score").unwrap());
        let chip = &v.entity(&page).unwrap().blocks[0].properties[0];
        assert_eq!(chip.definition.as_deref(), Some(rating.as_str()));
        assert_eq!(v.define_property("rating").unwrap(), rating, "found again");
    }

    #[test]
    fn only_entities_can_be_renamed() {
        let (v, _page, ids) = page(&["x"]);
        assert!(matches!(
            v.rename_entity(&ids[0], "y"),
            Err(Error::NotAnEntity(_))
        ));
        assert!(v.rename_entity("junk", "y").is_err());
    }

    #[test]
    fn a_rename_ends_a_burst_of_typing_and_undoes_as_one_step() {
        let (v, page, ids) = page(&["x"]);
        v.graph().enable_undo();
        v.splice_text(&ids[0], 1, 0, "y").unwrap();
        v.rename_entity(&page, "Renamed").unwrap();
        assert!(v.undo().unwrap());
        let e = v.entity(&page).unwrap();
        assert_eq!(e.title, "Page", "the name and the alias came back together");
        assert_eq!(texts(&e.blocks), ["xy"], "and the typing was its own step");
        assert!(v.redo().unwrap());
        assert_eq!(v.entity(&page).unwrap().title, "Renamed");
    }
}

mod nowhere {
    use std::fmt::Write;

    use proptest::collection::vec;
    use proptest::prelude::*;

    use super::*;

    /// Replaces a block's text as if typed, and saves it. Returns what saving
    /// made.
    fn edit(v: &View, block: &str, to: &str) -> Vec<String> {
        let before = v.block_text(block).unwrap();
        retype(v, block, to);
        v.commit_block(block, &before).unwrap()
    }

    fn retype(v: &View, block: &str, to: &str) {
        let len = v.block_text(block).unwrap().encode_utf16().count();
        v.splice_text(block, 0, len, to).unwrap();
    }

    fn names(v: &View) -> Vec<String> {
        let mut names: Vec<_> = v.entities().unwrap().into_iter().map(|e| e.title).collect();
        names.sort();
        names
    }

    fn only(made: Vec<String>) -> String {
        assert_eq!(made.len(), 1, "{made:?}");
        made.into_iter().next().unwrap()
    }

    /// A page with a block that links to a name nobody has made.
    fn linking() -> (View, String, String) {
        let (v, page, ids) = page(&["see [[New York]] and #urgent"]);
        (v, page, ids[0].clone())
    }

    /// A name that is linked to and that no entity has is an entity in every way
    /// the UI can ask: it is listed, it has a page, it has references, it is
    /// a row in All entities, a node in the graph and a hit in a search.
    #[test]
    fn a_name_nobody_has_made_is_an_empty_entity() {
        let (v, page, _) = linking();
        let id = "~new york";
        assert_eq!(names(&v), ["New York", "Page", "urgent"]);

        let e = v.entity(id).unwrap();
        assert_eq!((e.id.as_str(), e.title.as_str()), (id, "New York"));
        assert!(e.renamable && e.blocks.is_empty() && e.links.is_empty() && e.flags.is_empty());
        assert!(e.inherited.is_empty() && e.inverses.is_empty());

        let refs = v.references(id).unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].source.id, page);
        assert_eq!(refs[0].blocks[0].text, "see [[New York]] and #urgent");

        let row = v
            .summaries()
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap();
        assert_eq!(
            (row.title.as_str(), row.incoming, row.words),
            ("New York", 1, 0)
        );
        assert!(row.tags.is_empty() && !row.journal);
        assert_eq!((row.created, row.modified), (None, None));

        let graph = v.connections().unwrap();
        assert!(graph.nodes.iter().any(|n| n.id == id));
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.source == page && edge.target == id)
        );

        let hits = v.search_titles("new y", 5).unwrap();
        assert_eq!(hits[0].entity.id, id);
        assert_eq!(
            (hits[0].qualifiers.as_str(), hits[0].link.as_str()),
            ("", "New York")
        );
        assert!(hits[0].properties.is_empty());
    }

    /// A property key no entity is named for has a virtual entity too: it is an
    /// empty entity with no references, whose page lists who uses the key.
    #[test]
    fn a_property_key_nobody_defined_is_an_empty_entity_with_uses() {
        let v = view_with(|g| {
            let b = g.create_entity("B", &[]).unwrap();
            let a = g.create_entity("A", &[]).unwrap();
            note(g, b, "Mood:: calm");
            note(g, a, "mood:: [[B]]");
        });
        let id = "~mood";
        assert!(
            names(&v).contains(&"Mood".to_owned()),
            "as the first wrote it"
        );
        let e = v.entity(id).unwrap();
        assert_eq!((e.id.as_str(), e.title.as_str()), (id, "Mood"));
        assert!(e.renamable && e.blocks.is_empty());
        assert!(v.references(id).unwrap().is_empty(), "a key is not a link");
        let uses: Vec<_> = v
            .uses(id)
            .unwrap()
            .into_iter()
            .map(|u| (u.entity.title, u.values))
            .collect();
        assert_eq!(
            uses,
            [
                ("A".to_owned(), vec!["[[B]]".to_owned()]),
                ("B".to_owned(), vec!["calm".to_owned()])
            ]
        );
        let chip = &v.entity(&id_of(&v, "B")).unwrap().blocks[0].properties[0];
        assert_eq!(chip.definition.as_deref(), Some(id), "its chip goes there");
    }

    /// Writing to it makes the entity, which then defines the key.
    #[test]
    fn writing_to_a_virtual_property_makes_the_property_entity() {
        let (v, page, _) = page(&["Mood:: calm"]);
        v.create_block("~mood", None, "How it feels").unwrap();
        let e = v.entity("~mood").unwrap();
        assert_ne!(e.id, "~mood");
        assert_eq!(
            (e.title.as_str(), texts(&e.blocks)),
            ("Mood", vec!["How it feels"])
        );
        let chip = &v.entity(&page).unwrap().blocks[0].properties[0];
        assert_eq!(chip.definition.as_deref(), Some(e.id.as_str()));
        assert_eq!(
            v.uses(&e.id).unwrap().len(),
            1,
            "the real entity has the uses"
        );
    }

    /// A key in a block that is not a properties block is flagged and has no
    /// effect, so it doesn't make an entity, and its chip goes nowhere.
    #[test]
    fn a_key_in_a_prose_block_makes_no_virtual_entity() {
        let (v, page, _) = page(&["Prose first", "stray:: value"]);
        assert!(!names(&v).contains(&"stray".to_owned()));
        let chip = &v.entity(&page).unwrap().blocks[1].properties[0];
        assert_eq!(chip.definition, None);
        assert!(v.entity("~stray").is_err());
    }

    /// The link to it goes to it, and a tag is a link.
    #[test]
    fn links_and_tags_to_it_open_its_page() {
        let (v, page, _) = linking();
        let links = v.entity(&page).unwrap().links;
        assert_eq!(
            links["New York"].target,
            LinkTarget::Entity {
                id: "~new york".into()
            }
        );
        assert_eq!(v.follow_link("New York").unwrap(), "~new york");
        assert_eq!(
            v.follow_link("new  york").unwrap(),
            "~new york",
            "names ignore case and spacing"
        );
        assert_eq!(v.follow_link("urgent").unwrap(), "~urgent");
        assert!(v.entity("~urgent").is_ok());
        assert_eq!(
            names(&v),
            ["New York", "Page", "urgent"],
            "following made nothing"
        );
    }

    /// A qualifier's key may hold what a bare property key can't, and the
    /// entity made by following the link must have the property all the same,
    /// or the link would still go nowhere and following it again would make
    /// another.
    #[test]
    fn following_a_link_makes_an_entity_it_then_finds() {
        let (v, _page, _) = page(&[]);
        let key = "Mercury#[[x:y]](1)#[[-z]]#[[a(b)]](2)#[[two words]](3)";
        let made = v.follow_link(key).unwrap();
        assert!(!made.starts_with('~'), "a real entity was made");
        assert_eq!(v.follow_link(key).unwrap(), made, "found, not made again");
        assert_eq!(v.link_matches(key).unwrap().len(), 1);
        let keys: Vec<_> = v.entity(&made).unwrap().blocks[0]
            .properties
            .iter()
            .map(|p| p.key.clone())
            .collect();
        assert_eq!(keys, ["x:y", "-z", "a(b)", "two words"]);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        /// Whatever a link's qualifiers say, the entity made by following it
        /// is the one it then finds, and following it again makes nothing. (An
        /// unqualified link makes only a virtual entity, so has none to find.)
        /// The keys are weighted to the characters a property line can't hold.
        #[test]
        fn the_entity_made_by_following_a_link_is_found_by_it(
            name in "[A-Za-z][A-Za-z ]{0,8}",
            qualifiers in vec(
                (
                    "[a-z:()\\-` ]{1,6}",
                    proptest::option::of("[0-9]{1,3}"),
                ),
                1..4,
            ),
        ) {
            let mut key = name.trim().to_owned();
            for (n, (qualifier, value)) in qualifiers.iter().enumerate() {
                // A number keeps the keys distinct, as two of one key would
                // be the same property.
                write!(key, "#[[{n}{}]]", qualifier.trim()).unwrap();
                if let Some(value) = value {
                    write!(key, "({value})").unwrap();
                }
            }
            let (v, _page, _) = page(&[]);
            let made = v.follow_link(&key).unwrap();
            prop_assert_eq!(v.follow_link(&key).unwrap(), made.clone());
            prop_assert_eq!(v.link_matches(&key).unwrap(), vec![made]);
        }
    }

    /// Plain mentions of the name, not links, are unlinked references.
    #[test]
    fn plain_mentions_of_it_are_unlinked_references() {
        let (v, _page, _) = page(&["see [[Rome]]"]);
        let other = v.create_entity("Notes").unwrap();
        let block = v.entity(&other).unwrap().blocks[0].id.clone();
        v.splice_text(&block, 0, 0, "I love rome in spring")
            .unwrap();
        let refs = v.unlinked_references("~rome").unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].blocks[0].text, "I love rome in spring");
    }

    /// An ID that is not a name anyone links to is not an entity.
    #[test]
    fn a_name_nobody_links_to_is_not_an_entity() {
        let (v, _page, _) = linking();
        for id in ["~nobody", "~", "junk"] {
            assert!(matches!(v.entity(id), Err(Error::NotAnEntity(_))), "{id}");
            assert!(v.references(id).is_err(), "{id}");
        }
    }

    /// It goes when the last link to it does, and there is nothing to clean up.
    #[test]
    fn it_goes_when_the_last_link_does() {
        let (v, _page, block) = linking();
        assert!(edit(&v, &block, "see nothing now").is_empty());
        assert!(v.entity("~new york").is_err());
        assert_eq!(names(&v), ["Page"]);
    }

    /// Adding a block makes the entity, named as the first link wrote it, in
    /// the same edit; the ID goes on working and answers for it.
    #[test]
    fn writing_to_it_makes_it_real_in_one_step() {
        let (v, page, _) = linking();
        v.graph().enable_undo();
        let block = v.create_block("~new york", None, "a big city").unwrap();
        let e = v.entity("~new york").unwrap();
        assert_ne!(e.id, "~new york", "it answers with the entity it now is");
        assert_eq!(
            (e.title.as_str(), texts(&e.blocks)),
            ("New York", vec!["a big city"])
        );
        assert_eq!(e.blocks[0].id, block);
        assert_eq!(
            names(&v),
            ["New York", "Page", "urgent"],
            "still one of each"
        );
        let links = v.entity(&page).unwrap().links;
        assert_eq!(
            links["New York"].target,
            LinkTarget::Entity { id: e.id.clone() }
        );
        assert_eq!(v.references(&e.id).unwrap().len(), 1);
        assert_eq!(v.references("~new york").unwrap().len(), 1);

        // One step undoes the entity and the block together, and nothing
        // visible changes: it is a name nobody has made again.
        assert!(v.undo().unwrap());
        let e = v.entity("~new york").unwrap();
        assert_eq!((e.id.as_str(), e.blocks.len()), ("~new york", 0));
        assert_eq!(names(&v), ["New York", "Page", "urgent"]);
        assert!(v.redo().unwrap());
        assert_eq!(
            texts(&v.entity("~new york").unwrap().blocks),
            ["a big city"]
        );
    }

    /// Renaming it makes it first, so links to the old name still work.
    #[test]
    fn renaming_it_keeps_the_old_name_as_an_alias() {
        let (v, page, _) = linking();
        assert!(v.rename_entity("~new york", "Big Apple").unwrap());
        let e = v.entity("~new york").unwrap();
        assert_eq!(e.title, "Big Apple");
        // The alias line it wrote makes `alias` a key with a virtual entity.
        assert_eq!(names(&v), ["Big Apple", "Page", "alias", "urgent"]);
        let links = v.entity(&page).unwrap().links;
        assert_eq!(links["New York"].target, LinkTarget::Entity { id: e.id });
    }

    /// There is nothing to delete, so it stays while anything links to it.
    #[test]
    fn deleting_it_deletes_nothing() {
        let (v, _page, _) = linking();
        let real = v.create_entity("Real").unwrap();
        assert_eq!(
            v.delete_entities(&["~new york".to_owned(), real], Timestamp::UNIX_EPOCH)
                .unwrap(),
            1
        );
        assert_eq!(names(&v), ["New York", "Page", "urgent"]);
        assert!(
            v.delete_entities(&["~nobody".to_owned()], Timestamp::UNIX_EPOCH)
                .is_err()
        );
    }

    /// Saving makes nothing for a link without qualifiers.
    #[test]
    fn saving_makes_no_entity_for_a_plain_link_or_tag() {
        let (v, _page, ids) = page(&["start"]);
        assert!(edit(&v, &ids[0], "see [[Alpha]] and [[Beta]] and #gamma").is_empty());
        assert_eq!(names(&v), ["Alpha", "Beta", "Page", "gamma"]);
    }

    #[test]
    fn saving_without_a_change_does_nothing_at_all() {
        let (v, _page, ids) = page(&["[[Gone #kind(a)]]"]);
        v.graph().enable_undo();
        assert!(
            v.commit_block(&ids[0], "[[Gone #kind(a)]]")
                .unwrap()
                .is_empty()
        );
        assert!(!v.undo().unwrap(), "no step was made");
    }

    #[test]
    fn a_link_with_no_name_makes_nothing() {
        let (v, _page, ids) = page(&["x"]);
        assert!(edit(&v, &ids[0], "[[ ]] [[]]").is_empty());
        assert_eq!(names(&v), ["Page"]);
    }

    /// Qualifiers have to be written on an entity, so a link with them still
    /// makes one when it is saved or followed, as the properties they ask for.
    #[test]
    fn a_link_with_qualifiers_makes_an_entity_that_matches_it() {
        let (v, page, ids) = page(&["x"]);
        let id = only(edit(&v, &ids[0], "[[Jane #type(person)]]"));
        assert_eq!(v.entity(&id).unwrap().blocks[0].text, "type:: person");
        let links = v.entity(&page).unwrap().links;
        assert_eq!(
            links.into_values().next().unwrap().target,
            LinkTarget::Entity { id: id.clone() }
        );
        assert_eq!(
            v.follow_link("Jane #type(person)").unwrap(),
            id,
            "it matches"
        );
        assert_ne!(v.follow_link("Jane #type(cat)").unwrap(), id);
    }

    /// A link that gains qualifiers needs an entity that matches them, so the
    /// name's virtual entity is not enough, and no longer the one it names.
    /// Following a link with qualifiers makes the entity they are written on;
    /// there is no virtual entity to carry them.
    #[test]
    fn following_a_qualified_link_nobody_matches_makes_an_entity() {
        let v = view_with(|_| {});
        let id = v.follow_link("Jane #type(person)").unwrap();
        assert!(!id.starts_with('~'), "{id}");
        assert_eq!(v.entity(&id).unwrap().blocks[0].text, "type:: person");
        assert_eq!(v.follow_link("Jane #type(person)").unwrap(), id);
    }

    /// A qualified link that goes nowhere (it came from another device, say)
    /// is drawn as unresolved rather than as the entity of its name.
    #[test]
    fn a_qualified_link_that_goes_nowhere_is_unresolved() {
        let (v, page, _) = page(&["see [[Ghost #kind(a)]] and [[Ghost]]"]);
        let links = v.entity(&page).unwrap().links;
        let qualified = links.keys().find(|k| k.contains("kind")).unwrap();
        assert_eq!(links[qualified].target, LinkTarget::Missing);
        assert_eq!(
            links["Ghost"].target,
            LinkTarget::Entity {
                id: "~ghost".into()
            }
        );
    }

    #[test]
    fn a_link_that_gains_qualifiers_makes_an_entity() {
        let (v, _page, ids) = page(&["x"]);
        assert!(edit(&v, &ids[0], "[[Foo]]").is_empty());
        let typed = only(edit(&v, &ids[0], "[[Foo #type(person)]]"));
        assert_eq!(v.entity(&typed).unwrap().title, "Foo");
        // `type` is a key nobody has made an entity for, so it has a virtual
        // one, and it is a reference: `type:: person` links to `person` as
        // `type:: [[person]]` would, and nobody has made that either.
        assert_eq!(names(&v), ["Foo", "Page", "person", "type"]);
    }

    #[test]
    fn saving_a_link_with_qualifiers_is_a_step_of_its_own_and_undoes_whole() {
        let (v, page, ids) = page(&["x"]);
        v.graph().enable_undo();
        v.splice_text(&ids[0], 1, 0, " [[Foo #kind(a)]]").unwrap();
        let made = v.commit_block(&ids[0], "x").unwrap();
        assert_eq!(made.len(), 1);
        assert!(v.undo().unwrap());
        assert_eq!(
            texts(&v.entity(&page).unwrap().blocks),
            ["x [[Foo #kind(a)]]"]
        );
        assert!(
            v.entity(&made[0]).is_err(),
            "the entity went, the typing stayed"
        );
        assert!(v.undo().unwrap());
        assert_eq!(texts(&v.entity(&page).unwrap().blocks), ["x"]);
    }

    #[test]
    fn a_link_that_is_not_one_or_goes_to_several_places_is_refused() {
        let v = view_with(|g| {
            g.create_entity("Twin", &[]).unwrap();
            g.create_entity("Twin", &[]).unwrap();
        });
        assert!(matches!(
            v.follow_link("Twin"),
            Err(Error::AmbiguousLink(_))
        ));
        for key in ["", "  "] {
            assert!(
                matches!(v.follow_link(key), Err(Error::NotALink(_))),
                "{key:?}"
            );
        }
        assert_eq!(names(&v), ["Twin", "Twin"], "nothing was made");
    }

    #[test]
    fn a_link_matches_the_entities_its_qualifiers_allow() {
        let v = view_with(|g| {
            g.create_entity("Mercury", &[("kind", text("planet"))])
                .unwrap();
            g.create_entity("Mercury", &[("kind", text("metal"))])
                .unwrap();
            g.create_entity("Solo", &[]).unwrap();
        });
        assert_eq!(v.link_matches("Mercury").unwrap().len(), 2);
        let before = names(&v);
        let planet = v.link_matches("Mercury #kind(planet)").unwrap();
        assert_eq!(planet.len(), 1);
        assert_eq!(v.follow_link("Mercury #kind(planet)").unwrap(), planet[0]);
        assert_eq!(v.link_matches("Solo").unwrap().len(), 1);
        assert!(v.link_matches("Nobody").unwrap().is_empty());
        assert!(matches!(v.link_matches(""), Err(Error::NotALink(_))));
        assert_eq!(names(&v), before, "nothing was made");
    }

    #[test]
    fn following_a_link_to_what_exists_changes_nothing() {
        let (v, page, _) = page(&["x"]);
        assert_eq!(v.follow_link("Page").unwrap(), page);
        assert_eq!(top_level(&v, &page), ["x"]);
    }

    #[test]
    fn a_block_reference_goes_to_the_entity_holding_the_block() {
        let (v, page, ids) = page(&["parent"]);
        let parent = ids[0].parse().unwrap();
        v.graph()
            .create_block(Some(parent), None, "deep\n##id(abc)")
            .unwrap();
        v.changed();
        assert_eq!(v.follow_block_ref("abc").unwrap(), page);
        assert!(matches!(
            v.follow_block_ref("nope"),
            Err(Error::NoSuchBlockRef(_))
        ));
    }
}

mod properties_block {
    use super::*;

    /// Only an entity's first block that is empty and has no children goes:
    /// it is what is left of an offer nobody typed in.
    #[test]
    fn an_empty_first_block_is_dropped_and_nothing_else_is() {
        let (v, first, ids) = page(&["", "second", ""]);
        // Not the first block, so it stays.
        assert!(!v.drop_empty_first_block(&ids[2]).unwrap());
        // Has text.
        assert!(!v.drop_empty_first_block(&ids[1]).unwrap());
        assert_eq!(top_level(&v, &first), ["", "second", ""]);
        assert!(v.drop_empty_first_block(&ids[0]).unwrap());
        assert_eq!(top_level(&v, &first), ["second", ""]);
        // A block with a child isn't empty, and one that is no longer the first
        // is not an offer.
        let (v, page, ids) = page(&["", "x"]);
        v.create_block(&ids[0], None, "child").unwrap();
        assert!(!v.drop_empty_first_block(&ids[0]).unwrap());
        assert_eq!(top_level(&v, &page), ["", "x"]);
        assert!(v.drop_empty_first_block("junk").is_err());
    }

    #[test]
    fn dropping_an_empty_first_block_is_one_undo_step() {
        let (v, page, ids) = page(&["", "kept"]);
        v.graph().enable_undo();
        assert!(v.drop_empty_first_block(&ids[0]).unwrap());
        assert_eq!(top_level(&v, &page), ["kept"]);
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["", "kept"]);
    }

    #[test]
    fn only_an_entitys_first_child_that_starts_like_one_is_its_properties_block() {
        let v = view_with(|g| {
            let page = g.create_entity("Page", &[]).unwrap();
            let first = note(g, page, "status:: open\n#urgent");
            note(g, first, "later:: x");
            note(g, page, "also:: y");
            let prose = g.create_entity("Prose", &[]).unwrap();
            note(g, prose, "no properties here");
            note(g, prose, "key:: value");
        });
        let flags = |title: &str| {
            let e = v.entity(&id_of(&v, title)).unwrap();
            let mut all = vec![e.blocks[0].properties_block];
            all.extend(e.blocks[0].children.iter().map(|c| c.properties_block));
            all.extend(e.blocks[1..].iter().map(|b| b.properties_block));
            all
        };
        assert_eq!(flags("Page"), [true, false, false]);
        assert_eq!(flags("Prose"), [false, false]);
    }
}

mod completion {
    use super::*;

    fn graph() -> View {
        view_with(|g| {
            for (name, props) in [
                ("A", "status:: open\nowner:: [[Zed]]\nTags:: x"),
                ("B", "Status:: closed\nowner:: [[Zed]]"),
                ("C", "status:: open\nstatus:: open\nrating:: 5"),
                ("D", "status:: [a, b]"),
            ] {
                let e = g.create_entity(name, &[]).unwrap();
                note(g, e, props);
            }
            // Has no `##` line, so is not offered unless something uses it.
            g.create_entity("deadline", &[]).unwrap();
            // Defines a property that nobody uses yet.
            let effort = g.create_entity("effort", &[]).unwrap();
            note(g, effort, "##value-type(number)");
        })
    }

    fn keys(v: &View, query: &str) -> Vec<(String, usize)> {
        v.property_keys(query, 10)
            .unwrap()
            .into_iter()
            .map(|h| (h.key, h.uses))
            .collect()
    }

    fn values(v: &View, key: &str, query: &str) -> Vec<(String, usize)> {
        v.property_values(key, query, 10)
            .unwrap()
            .into_iter()
            .map(|h| (h.value, h.uses))
            .collect()
    }

    fn pair(k: &str, n: usize) -> (String, usize) {
        (k.to_owned(), n)
    }

    /// Each entity counts once however often it writes a key, case and spacing
    /// are ignored, and a property entity with `##` lines is offered unused.
    #[test]
    fn keys_in_use_come_most_used_first() {
        let v = graph();
        assert_eq!(
            keys(&v, ""),
            [
                pair("status", 4),
                pair("owner", 2),
                pair("rating", 1),
                pair("Tags", 1),
                pair("effort", 0)
            ]
        );
    }

    #[test]
    fn keys_are_ranked_by_how_well_they_match() {
        let v = graph();
        assert_eq!(keys(&v, "st")[0], pair("status", 4));
        assert_eq!(keys(&v, "RAT"), [pair("rating", 1)], "ignoring case");
        assert_eq!(keys(&v, "eff"), [pair("effort", 0)]);
        assert!(keys(&v, "zzz").is_empty());
        assert_eq!(
            v.property_keys("", 2).unwrap().len(),
            2,
            "at most the limit"
        );
    }

    /// A tag, a `##` line and a key in a prose block are not keys.
    #[test]
    fn only_keys_in_properties_blocks_are_offered() {
        let (v, _page, _) = page(&["#tagged\n##tag:: [other]", "prose:: not a key"]);
        let found = keys(&v, "");
        assert!(
            !found.iter().any(|(k, _)| k == "tagged" || k == "prose"),
            "{found:?}"
        );
    }

    #[test]
    fn values_are_those_given_to_the_key_most_used_first() {
        let v = graph();
        assert_eq!(
            values(&v, "Status", ""),
            [pair("open", 2), pair("[a, b]", 1), pair("closed", 1)],
            "once per entity, and a list is one value"
        );
        assert_eq!(values(&v, "owner", ""), [pair("[[Zed]]", 2)]);
        assert_eq!(
            values(&v, "status", "OP"),
            [pair("open", 2)],
            "containing it"
        );
        assert!(values(&v, "nothing", "").is_empty());
        assert_eq!(v.property_values("status", "", 1).unwrap().len(), 1);
    }

    /// A key takes references if its schema says so, built in (`type`) or by
    /// its property entity; the value-type of other keys is text.
    #[test]
    fn a_reference_key_is_completed_with_pages_not_values() {
        let v = view_with(|g| {
            let spouse = g.create_entity("spouse", &[]).unwrap();
            note(g, spouse, "##value-type(ref)");
            let a = g.create_entity("A", &[]).unwrap();
            note(g, a, "spouse:: [[B]]\nstatus:: open");
        });
        assert!(v.property_takes_refs("spouse").unwrap());
        assert!(v.property_takes_refs("Type").unwrap(), "built in");
        assert!(!v.property_takes_refs("status").unwrap());
        assert!(!v.property_takes_refs("nothing").unwrap());
    }
}

mod connections {
    use super::*;

    fn edges(v: &View) -> Vec<(String, String)> {
        let title = |id: &str| {
            let nodes = v.connections().unwrap().nodes;
            nodes.into_iter().find(|n| n.id == id).unwrap().title
        };
        v.connections()
            .unwrap()
            .edges
            .iter()
            .map(|e| (title(&e.source), title(&e.target)))
            .collect()
    }

    #[test]
    fn a_node_is_empty_unless_it_has_words_outside_its_properties_block() {
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            g.create_entity("Bare", &[]).unwrap();
            let props = g.create_entity("Props", &[]).unwrap();
            let words = g.create_entity("Words", &[]).unwrap();
            let blank = g.create_entity("Blank", &[]).unwrap();
            note(g, props, "owner:: [[A]]");
            let top = note(g, words, "   ");
            note(g, top, "something to say");
            note(g, blank, "  ");
            note(
                g,
                a,
                "see [[Bare]], [[Props]], [[Words]], [[Blank]], [[Nowhere]]",
            );
        });
        let empty = |title: &str| {
            let nodes = v.connections().unwrap().nodes;
            nodes.into_iter().find(|n| n.title == title).unwrap().empty
        };
        assert!(!empty("A"));
        assert!(empty("Bare"), "no blocks");
        assert!(empty("Props"), "a properties block is not content");
        assert!(!empty("Words"), "at any depth");
        assert!(empty("Blank"), "whitespace is not content");
        assert!(empty("Nowhere"), "a name nobody has made");
    }

    #[test]
    fn an_edge_is_one_entity_linking_to_another_however_often() {
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            let b = g.create_entity("B", &[]).unwrap();
            g.create_entity("C", &[]).unwrap();
            let top = note(g, a, "see [[B]] and [[b]]");
            note(g, top, "again [[B]]");
            note(g, a, "owner:: [[C]]");
            note(g, b, "back to [[A]], and to [[B]] itself, and [[Nowhere]]");
        });
        let nodes: Vec<_> = v
            .connections()
            .unwrap()
            .nodes
            .into_iter()
            .map(|n| n.title)
            .collect();
        assert_eq!(
            nodes,
            ["A", "B", "C", "Nowhere"],
            "as `entities`, and a name nobody has made is one"
        );
        let mut edges = edges(&v);
        edges.sort();
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            edges,
            [
                pair("A", "B"),
                pair("A", "C"),
                pair("B", "A"),
                pair("B", "Nowhere")
            ]
        );
    }

    /// The edges, by title, that are weak or are not.
    fn by_weight(v: &View, weak: bool) -> Vec<(String, String)> {
        let connections = v.connections().unwrap();
        let title = |id: &str| {
            let node = connections.nodes.iter().find(|n| n.id == id).unwrap();
            node.title.clone()
        };
        let mut found: Vec<_> = connections
            .edges
            .iter()
            .filter(|e| e.weak == weak)
            .map(|e| (title(&e.source), title(&e.target)))
            .collect();
        found.sort();
        found
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_owned(), b.to_owned())
    }

    #[test]
    fn a_node_says_whether_it_is_a_journal() {
        let v = view_with(|g| {
            let index = Index::build(g).unwrap();
            let day = quiddity_core::ensure_journal(g, &index, today()).unwrap();
            note(g, day, "see [[Not a journal]] and [[Nowhere]]");
            g.create_entity("Not a journal", &[]).unwrap();
        });
        let nodes = v.connections().unwrap().nodes;
        assert_eq!(nodes.len(), 3);
        for n in &nodes {
            assert_eq!(
                n.journal,
                n.title != "Not a journal" && n.title != "Nowhere",
                "{n:?}"
            );
        }
    }

    #[test]
    fn each_end_of_a_property_is_weakly_linked_to_the_entity_that_defines_it() {
        let v = view_with(|g| {
            g.create_entity("author", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            g.create_entity("Jane", &[]).unwrap();
            g.create_entity("Joe", &[]).unwrap();
            note(g, book, "author:: [ [[Jane]], [[Joe]] ]");
        });
        assert_eq!(
            by_weight(&v, true),
            [
                pair("Book", "author"),
                pair("Jane", "author"),
                pair("Joe", "author")
            ]
        );
        // What is written is still the only strong link.
        assert_eq!(
            by_weight(&v, false),
            [pair("Book", "Jane"), pair("Book", "Joe")]
        );
    }

    /// A reference property's value is a link with or without brackets, so
    /// the same edges are drawn for each. Each form names a target of its own,
    /// so that neither can stand in for the other.
    #[test]
    fn a_reference_property_makes_the_same_edges_bare_or_bracketed() {
        let v = view_with(|g| {
            let parent = g.create_entity("parent", &[]).unwrap();
            note(g, parent, "##value-type(ref)");
            g.create_entity("Places", &[]).unwrap();
            g.create_entity("Spaces", &[]).unwrap();
            let bare = g.create_entity("Bare", &[]).unwrap();
            note(g, bare, "parent:: Places");
            let bracketed = g.create_entity("Bracketed", &[]).unwrap();
            note(g, bracketed, "parent:: [[Spaces]]");
            let plain = g.create_entity("Plain", &[]).unwrap();
            note(g, plain, "note:: Places");
        });
        assert_eq!(
            by_weight(&v, false),
            [pair("Bare", "Places"), pair("Bracketed", "Spaces")]
        );
        assert_eq!(
            by_weight(&v, true),
            [
                pair("Bare", "parent"),
                pair("Bracketed", "parent"),
                pair("Places", "parent"),
                // Not a reference property, so its text links to nothing.
                pair("Plain", "note"),
                pair("Spaces", "parent")
            ]
        );
    }

    /// An edge says whether any link that makes it is written outside the
    /// properties block, to a name nobody has made as much as to an entity.
    #[test]
    fn an_edge_says_whether_it_is_written_outside_the_properties_block() {
        let v = view_with(|g| {
            g.create_entity("author", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            for name in ["Both", "Property", "Body"] {
                g.create_entity(name, &[]).unwrap();
            }
            note(
                g,
                book,
                "author:: [ [[Both]], [[Property]], [[Only property nowhere]] ]",
            );
            note(g, book, "see [[Both]], [[Body]] and [[Body nowhere]]");
        });
        let connections = v.connections().unwrap();
        let written = |target: &str| {
            let (source, target) = (id_of(&v, "Book"), id_of(&v, target));
            connections
                .edges
                .iter()
                .find(|e| e.source == source && e.target == target)
                .map(|e| (e.weak, e.written))
        };
        assert_eq!(written("Both"), Some((false, true)));
        assert_eq!(written("Property"), Some((false, false)));
        assert_eq!(written("Body"), Some((false, true)));
        assert_eq!(written("Body nowhere"), Some((false, true)));
        assert_eq!(written("Only property nowhere"), Some((false, false)));
        assert_eq!(
            written("author"),
            Some((true, false)),
            "never for a weak one"
        );
    }

    #[test]
    fn a_property_with_no_value_or_that_is_a_tag_makes_no_weak_edge() {
        let v = view_with(|g| {
            g.create_entity("author", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            note(g, book, "#fiction\nauthor::");
        });
        assert_eq!(by_weight(&v, true), []);
    }

    /// Two entities of a name are an ambiguous property: neither defines it and
    /// no virtual entity stands in, so there is nothing to join to.
    #[test]
    fn an_ambiguous_property_key_makes_no_weak_edge() {
        let v = view_with(|g| {
            g.create_entity("Twin", &[]).unwrap();
            g.create_entity("twin", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            note(g, book, "twin:: something");
        });
        let connections = v.connections().unwrap();
        assert!(connections.edges.is_empty(), "{:?}", connections.edges);
        assert!(!connections.nodes.iter().any(|n| n.id.starts_with('~')));
    }

    /// A key nobody has made an entity for has a virtual one, which the weak
    /// edges go to like any other.
    #[test]
    fn a_property_nobody_defines_is_weakly_linked_to_its_virtual_entity() {
        let v = view_with(|g| {
            g.create_entity("Jane", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            note(g, book, "Undefined:: [[Jane]]");
        });
        assert_eq!(
            by_weight(&v, true),
            [pair("Book", "Undefined"), pair("Jane", "Undefined")]
        );
        let nodes: Vec<_> = v
            .connections()
            .unwrap()
            .nodes
            .into_iter()
            .map(|n| n.id)
            .collect();
        assert!(nodes.contains(&"~undefined".to_owned()));
    }

    #[test]
    fn a_pair_that_is_linked_outright_is_one_strong_edge() {
        let v = view_with(|g| {
            g.create_entity("author", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            note(g, book, "see [[author]]");
            note(g, book, "author:: Jane");
        });
        assert_eq!(by_weight(&v, true), []);
        assert_eq!(by_weight(&v, false), [pair("Book", "author")]);
    }

    /// A link the other way round counts as joined too.
    #[test]
    fn a_link_from_the_definition_to_the_entity_is_one_strong_edge() {
        let v = view_with(|g| {
            let author = g.create_entity("author", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            note(g, book, "author:: Jane");
            note(g, author, "used by [[Book]]");
        });
        assert_eq!(by_weight(&v, true), []);
        assert_eq!(by_weight(&v, false), [pair("author", "Book")]);
    }

    #[test]
    fn a_weak_edge_is_not_a_reference() {
        let v = view_with(|g| {
            g.create_entity("author", &[]).unwrap();
            let book = g.create_entity("Book", &[]).unwrap();
            note(g, book, "author:: Jane");
        });
        assert!(v.references(&id_of(&v, "author")).unwrap().is_empty());
        assert_eq!(by_weight(&v, true), [pair("Book", "author")]);
    }

    #[test]
    fn a_property_lists_its_uses_by_entity_with_their_values() {
        let v = view_with(|g| {
            g.create_entity("rating", &[]).unwrap();
            let b = g.create_entity("b film", &[]).unwrap();
            let a = g.create_entity("A film", &[]).unwrap();
            g.create_entity("Unrated", &[]).unwrap();
            note(g, b, "Rating:: 3\nrating:: [[Good]]");
            note(g, a, "rating:: 5");
            let c = g.create_entity("C film", &[]).unwrap();
            note(g, c, "#rating");
        });
        let uses = v.uses(&id_of(&v, "rating")).unwrap();
        let shown: Vec<_> = uses
            .iter()
            .map(|u| (u.entity.title.as_str(), u.values.clone()))
            .collect();
        assert_eq!(
            shown,
            [
                ("A film", vec!["5".to_owned()]),
                ("b film", vec!["3".to_owned(), "[[Good]]".to_owned()]),
                ("C film", vec![String::new()]),
            ],
            "by title ignoring case, a tag's value being empty"
        );
    }

    #[test]
    fn an_entity_that_defines_no_property_has_no_uses() {
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            note(g, a, "rating:: 5");
            g.create_entity("rating", &[]).unwrap();
        });
        assert!(v.uses(&id_of(&v, "A")).unwrap().is_empty());
        assert!(v.uses("junk").is_err());
        assert_eq!(v.uses(&id_of(&v, "rating")).unwrap().len(), 1);
    }

    #[test]
    fn a_duplicate_journals_links_belong_to_the_one_it_is_merged_into() {
        let day = "2026-10-26".parse().unwrap();
        let v = view_with(|g| {
            let kept = quiddity_core::create_journal(g, day).unwrap();
            let dup = quiddity_core::create_journal(g, day).unwrap();
            let target = g.create_entity("Target", &[]).unwrap();
            note(g, kept, "kept");
            note(g, dup, "writes [[Target]]");
            let _ = target;
        });
        let connections = v.connections().unwrap();
        assert_eq!(
            connections.nodes.len(),
            2,
            "the duplicate is one with its twin"
        );
        assert_eq!(edges(&v), [("2026-10-26".to_owned(), "Target".to_owned())]);
    }

    #[test]
    fn an_empty_graph_has_no_edges() {
        let v = view_with(|_| {});
        assert_eq!(v.connections().unwrap().edges, []);
    }
}

mod summaries {
    use std::collections::BTreeSet;

    use super::*;
    use crate::query::distinguishing;

    fn row(v: &View, title: &str) -> Summary {
        v.summaries()
            .unwrap()
            .into_iter()
            .find(|s| s.title == title)
            .unwrap()
    }

    #[test]
    fn words_count_prose_but_not_the_title_or_property_lines() {
        let v = view_with(|g| {
            let a = g.create_entity("A long title indeed", &[]).unwrap();
            note(g, a, "alias:: other name");
            let top = note(g, a, "three words here");
            note(g, top, "  and  two ");
        });
        assert_eq!(row(&v, "A long title indeed").words, 5);
    }

    #[test]
    fn only_journal_pages_are_journals() {
        let v = view_with(|g| {
            let index = Index::build(g).unwrap();
            quiddity_core::ensure_journal(g, &index, today()).unwrap();
            g.create_entity("Not a journal", &[]).unwrap();
        });
        let rows = v.summaries().unwrap();
        assert_eq!(rows.len(), 2);
        for row in &rows {
            assert_eq!(row.journal, row.title != "Not a journal", "{row:?}");
        }
    }

    #[test]
    fn incoming_counts_linking_blocks_in_other_entities() {
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            let b = g.create_entity("B", &[]).unwrap();
            note(g, a, "to [[B]]");
            note(g, a, "again [[B]]");
            note(g, b, "to itself [[B]] and [[A]]");
        });
        assert_eq!(row(&v, "B").incoming, 2);
        assert_eq!(row(&v, "A").incoming, 1);
    }

    #[test]
    fn tags_only_appear_to_tell_same_titled_entities_apart() {
        let v = view_with(|g| {
            let a = g.create_entity("Mercury", &[]).unwrap();
            note(g, a, "#planet #hot");
            // A property has a value, so it isn't a tag, whatever it is called.
            note(g, a, "orbit:: fast\ntags:: [not, tags]");
            let b = g.create_entity("Mercury", &[]).unwrap();
            note(g, b, "##tag:: [element, cold]");
            let c = g.create_entity("Venus", &[]).unwrap();
            note(g, c, "#planet");
        });
        let mercuries: Vec<_> = v
            .summaries()
            .unwrap()
            .into_iter()
            .filter(|s| s.title == "Mercury")
            .map(|s| s.tags)
            .collect();
        assert_eq!(mercuries, [["hot"], ["cold"]]);
        assert_eq!(row(&v, "Venus").tags, Vec::<String>::new());
    }

    /// What counts is a tag: a `#tag` in any block, or one of the properties
    /// block's, in either form. A property with no value, `orbit::`, is not one,
    /// and its key sorts before the tag so that counting it would show.
    #[test]
    fn a_tag_is_a_tag_wherever_it_is_and_a_valueless_property_is_not() {
        let v = view_with(|g| {
            let a = g.create_entity("Mercury", &[]).unwrap();
            note(g, a, "orbit::");
            note(g, a, "see #planet");
            let b = g.create_entity("Mercury", &[]).unwrap();
            note(g, b, "##tag:: [element]");
        });
        let mercuries: Vec<_> = v
            .summaries()
            .unwrap()
            .into_iter()
            .filter(|s| s.title == "Mercury")
            .map(|s| s.tags)
            .collect();
        assert_eq!(mercuries, [["planet"], ["element"]]);
    }

    #[test]
    fn dates_that_were_set_stand_in_for_the_history() {
        let v = view_with(|g| {
            let page = g.create_entity("Dated", &[]).unwrap();
            note(g, page, "text");
            g.set_dates(
                page,
                Timestamp::from_second(1_000_000).unwrap(),
                Timestamp::from_second(2_000_000).unwrap(),
            )
            .unwrap();
            let other = g.create_entity("Undated", &[]).unwrap();
            note(g, other, "text");
        });
        let dated = row(&v, "Dated");
        assert_eq!(
            (dated.created, dated.modified),
            (Some(1_000_000), Some(2_000_000))
        );
        let undated = row(&v, "Undated");
        assert!(undated.created.unwrap() > 2_000_000, "{undated:?}");
        assert!(undated.modified.unwrap() > 2_000_000, "{undated:?}");
    }

    #[test]
    fn created_and_modified_follow_the_history() {
        let mut b_text = None;
        let v = view_with(|g| {
            g.create_entity("A", &[]).unwrap();
            let b = g.create_entity("B", &[]).unwrap();
            b_text = Some(note(g, b, "first"));
        });
        let before = Timestamp::now().as_second();
        let (a, b) = (row(&v, "A"), row(&v, "B"));
        let made = a.created.expect("recorded");
        // Loro rounds to the nearest second, so it may be a second ahead.
        assert!(made.abs_diff(before) <= 2, "made just now");
        assert_eq!(b.created, a.created, "made in the same commit");
        assert_eq!(a.modified, a.created, "nothing since");

        std::thread::sleep(std::time::Duration::from_millis(1100));
        v.splice_text(&b_text.unwrap().to_string(), 0, 0, "re")
            .unwrap();
        let (a, b) = (row(&v, "A"), row(&v, "B"));
        assert_eq!(a.modified, a.created, "A was left alone");
        assert_eq!(
            b.created, a.created,
            "editing doesn't change when it was made"
        );
        assert!(b.modified > b.created, "{b:?}");
    }

    #[test]
    fn a_compacted_graph_has_no_created_time_but_still_summarises() {
        let g = Graph::new();
        let a = g.create_entity("A", &[]).unwrap();
        let text = note(&g, a, "one");
        g.commit();
        let at = g.version();
        g.splice_text(text, 0, 0, "x").unwrap();
        g.commit();
        let snapshot = g.shallow_snapshot(&at).unwrap();

        let v = View::new(Graph::from_snapshot(&snapshot).unwrap()).unwrap();
        let before = row(&v, "A");
        assert_eq!(before.created, None, "that history is gone");
        assert!(before.modified.is_some(), "the edit after it isn't");

        let text = v.entity(&id_of(&v, "A")).unwrap().blocks[0].id.clone();
        v.splice_text(&text, 0, 0, "y").unwrap();
        assert!(row(&v, "A").modified >= before.modified);
    }

    #[test]
    fn commit_records_keep_the_dates_through_compaction() {
        let g = Graph::new();
        let a = g.create_entity("A", &[]).unwrap();
        let text = note(&g, a, "one");
        g.commit();
        let began = Timestamp::now().as_second();
        for commit in g
            .cut_commits(
                g.node_id(),
                quiddity_core::Session::Begins,
                Timestamp::UNIX_EPOCH,
            )
            .unwrap()
        {
            g.record_commit(&commit).unwrap();
        }
        g.commit();
        let at = g.version();
        g.splice_text(text, 0, 0, "x").unwrap();
        g.commit();
        for commit in g
            .cut_commits(
                g.node_id(),
                quiddity_core::Session::Continues,
                Timestamp::UNIX_EPOCH,
            )
            .unwrap()
        {
            g.record_commit(&commit).unwrap();
        }
        let snapshot = g.shallow_snapshot(&at).unwrap();

        let v = View::new(Graph::from_snapshot(&snapshot).unwrap()).unwrap();
        let kept = row(&v, "A");
        // The same history compacted without the records has no created time.
        assert!(kept.created.unwrap().abs_diff(began) <= 2, "{kept:?}");
        assert!(kept.modified >= kept.created, "{kept:?}");
    }

    #[test]
    fn a_duplicate_journals_commit_dates_count_for_the_one_shown() {
        let day = "2026-10-26".parse().unwrap();
        let g = Graph::new();
        let kept = quiddity_core::create_journal(&g, day).unwrap();
        let dup = quiddity_core::create_journal(&g, day).unwrap();
        note(&g, kept, "kept");
        let twin = note(&g, dup, "twin");
        g.commit();
        let cut = |session| {
            g.cut_commits(g.node_id(), session, Timestamp::UNIX_EPOCH)
                .unwrap()
        };
        // What was made so far names no entity: it is all structure.
        for commit in cut(quiddity_core::Session::Begins) {
            g.record_commit(&commit).unwrap();
        }
        g.splice_text(twin, 0, 0, "x").unwrap();
        g.commit();
        // Only the duplicate's edit has a record, so the dates can only come
        // from it, whichever of the two the view shows.
        for commit in cut(quiddity_core::Session::Continues) {
            assert_eq!(commit.entity, Some(dup));
            g.record_commit(&commit).unwrap();
        }
        let snapshot = g.shallow_snapshot(&g.version()).unwrap();

        let v = View::new(Graph::from_snapshot(&snapshot).unwrap()).unwrap();
        let shown = v
            .summaries()
            .unwrap()
            .into_iter()
            .find(|s| s.journal)
            .expect("the journal");
        assert!(shown.created.is_some(), "{shown:?}");
    }

    #[test]
    fn identical_tags_cannot_be_told_apart_and_show_none() {
        let v = view_with(|g| {
            for _ in 0..2 {
                let e = g.create_entity("Twin", &[]).unwrap();
                note(g, e, "#same");
            }
        });
        assert!(v.summaries().unwrap().iter().all(|s| s.tags.is_empty()));
    }

    #[test]
    fn distinguishing_takes_the_tag_that_rules_out_most_rivals() {
        let set = |t: &[&str]| t.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
        let own = set(&["a", "b", "c"]);
        let (r1, r2, r3) = (set(&["a", "b"]), set(&["a", "c"]), set(&["a"]));
        // "b" and "c" each rule out two rivals, "a" none; "b" first, then "c".
        assert_eq!(distinguishing(&own, &[&r1, &r2, &r3]), ["b", "c"]);
        assert!(distinguishing(&own, &[]).is_empty());
    }
}

mod property_links {
    use super::*;

    fn definitions(v: &View, page: &str) -> Vec<Option<String>> {
        let blocks = v.entity(page).unwrap().blocks;
        blocks
            .iter()
            .flat_map(|b| &b.properties)
            .map(|p| p.definition.clone())
            .collect()
    }

    #[test]
    fn a_property_points_at_the_entity_that_defines_it() {
        let mut status = String::new();
        let v = view_with(|g| {
            let defined = g.create_entity("Status", &[]).unwrap();
            status = defined.to_string();
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "status:: done");
            note(g, page, "later #STATUS(open) and #mood");
        });
        let page = id_of(&v, "Page");
        assert_eq!(
            definitions(&v, &page),
            [Some(status.clone()), Some(status), None],
            "found by name, ignoring case; mood has no definition"
        );
    }

    #[test]
    fn defining_a_property_makes_its_entity_once() {
        let (v, page, _) = page(&["mood:: calm"]);
        assert_eq!(
            definitions(&v, &page),
            [Some("~mood".to_owned())],
            "its virtual entity, until it is made"
        );
        let id = v.define_property("mood").unwrap();
        let e = v.entity(&id).unwrap();
        assert_eq!(e.title, "mood");
        assert!(e.renamable, "a rename keeps the old key as an alias");
        assert_eq!(texts(&e.blocks), [""]);
        assert_eq!(definitions(&v, &page), [Some(id.clone())]);
        assert_eq!(v.define_property(" Mood ").unwrap(), id, "once");
        assert_eq!(v.entities().unwrap().len(), 2);
    }

    #[test]
    fn defining_a_property_that_is_defined_changes_nothing() {
        let v = view_with(|g| {
            g.create_entity("Status", &[]).unwrap();
        });
        let id = id_of(&v, "Status");
        assert_eq!(v.define_property("status").unwrap(), id);
        assert_eq!(v.entities().unwrap().len(), 1);
    }

    #[test]
    fn a_property_with_no_name_cannot_be_defined() {
        let (v, _page, _) = page(&[]);
        assert!(v.define_property("  ").is_err());
        assert_eq!(v.entities().unwrap().len(), 1);
    }

    #[test]
    fn defining_a_property_is_one_undo_step() {
        let (v, _page, _) = page(&[]);
        v.graph().enable_undo();
        v.define_property("mood").unwrap();
        assert!(v.undo().unwrap());
        assert_eq!(v.entities().unwrap().len(), 1);
    }
}

mod undo {
    use super::*;

    /// A page whose edits can be undone.
    fn undoable(blocks: &[&str]) -> (View, String, Vec<String>) {
        let (v, page, ids) = page(blocks);
        v.graph().enable_undo();
        (v, page, ids)
    }

    #[test]
    fn a_burst_of_typing_is_one_step_until_it_pauses() {
        let (v, page, ids) = undoable(&["x"]);
        for (i, c) in ["a", "b", "c"].iter().enumerate() {
            v.splice_text(&ids[0], 1 + i, 0, c).unwrap();
        }
        v.end_typing();
        v.splice_text(&ids[0], 4, 0, "!").unwrap();
        assert_eq!(top_level(&v, &page), ["xabc!"]);
        assert!(v.undo().unwrap());
        assert_eq!(
            top_level(&v, &page),
            ["xabc"],
            "the pause started a new step"
        );
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["x"], "and the burst came away whole");
        assert!(!v.undo().unwrap());
        assert!(v.redo().unwrap() && v.redo().unwrap());
        assert_eq!(top_level(&v, &page), ["xabc!"]);
    }

    #[test]
    fn typing_then_structure_are_separate_steps() {
        let (v, page, ids) = undoable(&["hello world"]);
        v.splice_text(&ids[0], 11, 0, "!").unwrap();
        v.split(&ids[0], 5).unwrap();
        assert_eq!(top_level(&v, &page), ["hello", " world!"]);
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["hello world!"], "the split alone");
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["hello world"], "then the typing");
    }

    #[test]
    fn a_merge_undoes_as_one_step_and_brings_both_blocks_back() {
        let (v, page, ids) = undoable(&["first", "second"]);
        v.merge_into_previous(&ids[1]).unwrap().unwrap();
        assert_eq!(top_level(&v, &page), ["firstsecond"]);
        assert!(v.undo().unwrap());
        assert_eq!(top_level(&v, &page), ["first", "second"]);
        assert!(v.redo().unwrap());
        assert_eq!(top_level(&v, &page), ["firstsecond"]);
    }

    #[test]
    fn moves_and_new_blocks_undo() {
        let (v, page, ids) = undoable(&["a", "b", "c"]);
        v.indent(&ids[1]).unwrap();
        v.move_sibling(&ids[2], -1).unwrap();
        v.create_block(&page, None, "d").unwrap();
        assert!(v.undo().unwrap());
        assert!(v.undo().unwrap());
        assert!(v.undo().unwrap());
        let e = v.entity(&page).unwrap();
        assert_eq!(texts(&e.blocks), ["a", "b", "c"]);
        assert!(e.blocks[0].children.is_empty(), "outdented again");
    }

    #[test]
    fn undo_refreshes_the_index() {
        let (v, _page, ids) = undoable(&["no link"]);
        v.create_entity("Target").unwrap();
        let target = id_of(&v, "Target");
        v.splice_text(&ids[0], 0, 7, "see [[Target]]").unwrap();
        assert_eq!(titles(&v.references(&target).unwrap()), ["Page"]);
        assert!(v.undo().unwrap());
        assert!(v.references(&target).unwrap().is_empty());
        assert!(v.redo().unwrap());
        assert_eq!(titles(&v.references(&target).unwrap()), ["Page"]);
    }

    #[test]
    fn a_new_entity_is_one_step() {
        let (v, _page, _ids) = undoable(&[]);
        v.create_entity("Fresh").unwrap();
        assert_eq!(v.entities().unwrap().len(), 2);
        assert!(v.undo().unwrap());
        assert_eq!(
            titles_of(&v),
            ["Page"],
            "entity and its first block together"
        );
    }

    fn titles_of(v: &View) -> Vec<String> {
        v.entities().unwrap().into_iter().map(|e| e.title).collect()
    }

    #[test]
    fn nothing_to_undo_is_not_an_error() {
        let (v, _page, _ids) = page(&["x"]);
        assert!(!v.undo().unwrap() && !v.redo().unwrap(), "undo not enabled");
        v.graph().enable_undo();
        assert!(!v.undo().unwrap() && !v.redo().unwrap(), "nothing yet");
    }
}

mod text {
    use super::super::query::{contains_word, without_links};

    #[test]
    fn links_and_block_refs_are_blanked_where_they_are() {
        assert_eq!(
            without_links("see [[Not alpha]] ok ((id)) end"),
            "see   ok   end"
        );
        assert_eq!(without_links("[[a]][[b]]tail"), "  tail");
        assert_eq!(without_links("an [[unclosed link"), "an [[unclosed link");
        assert_eq!(
            without_links("a ((open and [[x]] done"),
            "a ((open and   done"
        );
        assert_eq!(without_links("é[[é]]é"), "é é");
    }

    #[test]
    fn words_are_whole() {
        assert!(contains_word("an alpha here", "alpha"));
        assert!(contains_word("alpha", "alpha"));
        assert!(contains_word("(alpha)", "alpha"));
        assert!(!contains_word("alphabet", "alpha"));
        assert!(!contains_word("an_alpha", "alpha"));
        assert!(!contains_word("alphas", "alpha"));
        assert!(
            contains_word("alphabet alpha", "alpha"),
            "a later whole word counts"
        );
        assert!(contains_word("éalpha alpha", "alpha"));
    }
}

mod deleting_entities {
    use super::*;

    fn names(v: &View) -> Vec<String> {
        v.entities().unwrap().into_iter().map(|e| e.title).collect()
    }

    fn three() -> View {
        let v = view_with(|g| {
            for name in ["A", "B", "C"] {
                let e = g.create_entity(name, &[]).unwrap();
                note(g, e, "text");
            }
        });
        v.graph().enable_undo();
        v
    }

    #[test]
    fn the_chosen_entities_go_and_the_rest_stay() {
        let v = three();
        let gone = [id_of(&v, "A"), id_of(&v, "C")];
        assert_eq!(v.delete_entities(&gone, Timestamp::UNIX_EPOCH).unwrap(), 2);
        assert_eq!(names(&v), ["B"]);
        assert!(v.entity(&gone[0]).is_err(), "and the entity is no more");
        assert_eq!(v.delete_entities(&[], Timestamp::UNIX_EPOCH).unwrap(), 0);
    }

    #[test]
    fn a_bad_id_stops_everything() {
        let (v, page, ids) = page(&["x"]);
        for bad in [ids[0].clone(), "junk".to_owned()] {
            assert!(matches!(
                v.delete_entities(&[page.clone(), bad], Timestamp::UNIX_EPOCH),
                Err(Error::NotAnEntity(_))
            ));
        }
        assert_eq!(
            names(&v),
            ["Page"],
            "a block isn't an entity, so nothing went"
        );
    }

    #[test]
    fn deleting_the_same_entity_twice_counts_it_once() {
        let v = three();
        let a = id_of(&v, "A");
        assert_eq!(
            v.delete_entities(&[a.clone(), a], Timestamp::UNIX_EPOCH)
                .unwrap(),
            1
        );
    }

    #[test]
    fn one_undo_brings_them_all_back() {
        let v = three();
        let gone = [id_of(&v, "A"), id_of(&v, "B")];
        v.delete_entities(&gone, Timestamp::UNIX_EPOCH).unwrap();
        assert!(v.undo().unwrap());
        assert_eq!(names(&v), ["A", "B", "C"]);
        let a = id_of(&v, "A");
        assert_eq!(
            texts(&v.entity(&a).unwrap().blocks),
            ["text"],
            "with their blocks"
        );
        assert!(v.redo().unwrap());
        assert_eq!(names(&v), ["C"]);
    }

    #[test]
    fn a_duplicate_journal_goes_with_its_twin() {
        let day = "2026-10-26".parse().unwrap();
        let v = view_with(|g| {
            quiddity_core::create_journal(g, day).unwrap();
            quiddity_core::create_journal(g, day).unwrap();
        });
        let day = id_of(&v, "2026-10-26");
        assert_eq!(v.delete_entities(&[day], Timestamp::UNIX_EPOCH).unwrap(), 1);
        assert_eq!(
            names(&v),
            Vec::<String>::new(),
            "or the twin would show instead"
        );
    }

    #[test]
    fn what_depends_on_an_entity_is_counted_once_and_only_outside_it() {
        let v = view_with(|g| {
            let [a, b, c, _] = ["A", "B", "C", "Lonely"].map(|n| g.create_entity(n, &[]).unwrap());
            note(g, a, "a page of its own [[A]] and [[B]]");
            note(g, b, "born:: 1\nalso:: 2");
            note(g, b, "both [[A]] and [[C]]");
            note(g, b, "#A");
            note(g, c, "born:: 2\n#A");
            let born = g.create_entity("born", &[]).unwrap();
            note(g, born, "alias:: also\nborn:: itself");
        });
        let uses = |names: &[&str]| {
            let ids: Vec<_> = names.iter().map(|n| id_of(&v, n)).collect();
            let uses = v.dependents(&ids).unwrap();
            (uses.links, uses.properties)
        };
        assert_eq!(uses(&["A"]), (3, 0), "a tag is a link, not a property");
        assert_eq!(uses(&["C"]), (1, 0));
        assert_eq!(
            uses(&["A", "C"]),
            (2, 0),
            "a block that links to both is one, and C's own tag goes with it"
        );
        assert_eq!(uses(&["A", "B"]).0, 1, "links between them go with them");
        assert_eq!(uses(&["Lonely"]), (0, 0));
        assert_eq!(
            uses(&["born"]).1,
            2,
            "an entity with two of its names is one"
        );
        assert_eq!(uses(&["born", "C"]).1, 1);
    }

    /// A link that several entities match goes to whichever is left.
    #[test]
    fn a_link_counts_only_if_nothing_it_matches_will_be_left() {
        let mut ids = Vec::new();
        let v = view_with(|g| {
            let twins = [(); 2].map(|()| g.create_entity("Twin", &[]).unwrap());
            let other = g.create_entity("Other", &[]).unwrap();
            let from = g.create_entity("From", &[]).unwrap();
            note(g, from, "to [[Twin]]");
            note(g, from, "to [[Twin]] and [[Other]]");
            note(g, from, "to [[Twin]] and [[Nobody]]");
            ids = [twins[0], twins[1], other]
                .map(|id| id.to_string())
                .to_vec();
        });
        let links = |ids: &[String]| v.dependents(ids).unwrap().links;
        assert_eq!(links(&ids[..1]), 0, "the other twin is left");
        assert_eq!(links(&ids[..2]), 3);
        assert_eq!(links(&[ids[0].clone(), ids[2].clone()]), 1, "for Other's");
    }

    #[test]
    fn a_name_nobody_has_made_is_nothing_to_delete() {
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            note(g, a, "[[Nobody]]");
        });
        let ids = [id_of(&v, "A"), id_of(&v, "Nobody")];
        assert_eq!(v.dependents(&ids[1..]).unwrap().entities, 0);
        assert_eq!(v.dependents(&ids).unwrap().entities, 1);
    }

    #[test]
    fn a_deleted_entity_is_listed_in_the_trash_and_can_be_put_back() {
        let v = three();
        let [a, b] = [id_of(&v, "A"), id_of(&v, "B")];
        let block = v.entity(&a).unwrap().blocks[0].id.clone();
        let when = Timestamp::from_second(7).unwrap();
        v.delete_entities(&[a.clone(), b.clone()], when).unwrap();
        let trash = v.trash().unwrap();
        assert_eq!(trash.len(), 2);
        let item = trash.iter().find(|item| item.id == a).unwrap();
        assert_eq!((item.title.as_str(), item.deleted), ("A", Some(7)));
        assert!(!item.changed);
        assert!(
            v.splice_text(&block, 0, 0, "more").is_err(),
            "nothing in the trash is edited"
        );

        assert_eq!(v.restore_entities(&[a.clone(), a.clone()]).unwrap(), 1);
        assert_eq!(names(&v), ["A", "C"]);
        assert_eq!(texts(&v.entity(&a).unwrap().blocks), ["text"]);
        assert_eq!(
            v.restore_entities(&[a]).unwrap(),
            0,
            "one already back isn't counted"
        );
        assert!(v.restore_entities(&["junk".to_owned()]).is_err());
    }

    #[test]
    fn what_was_rescued_is_told_from_what_was_deleted() {
        let v = three();
        let a = id_of(&v, "A");
        v.delete_entities(&[a], Timestamp::UNIX_EPOCH).unwrap();
        assert!(!v.trash().unwrap()[0].rescued);
        let g = v.graph();
        let page = g.roots()[0];
        let there = Graph::from_snapshot(&g.snapshot().unwrap()).unwrap();
        there.create_block(Some(page), None, "late").unwrap();
        there.commit();
        g.delete_block(page).unwrap();
        g.commit();
        g.import(&there.updates_since(&g.version()).unwrap())
            .unwrap();
        g.rescue(Timestamp::from_second(1).unwrap()).unwrap();
        g.commit();
        let trash = v.trash().unwrap();
        assert_eq!((trash[0].title.as_str(), trash[0].rescued), ("late", true));
    }

    #[test]
    fn only_what_is_in_the_trash_is_deleted_for_good() {
        let v = three();
        let [a, b] = [id_of(&v, "A"), id_of(&v, "B")];
        v.delete_entities(std::slice::from_ref(&a), Timestamp::UNIX_EPOCH)
            .unwrap();
        assert_eq!(v.purge_entities(&[a, b]).unwrap(), 1);
        assert_eq!(names(&v), ["B", "C"]);
        assert!(v.trash().unwrap().is_empty());
        assert!(v.undo().unwrap(), "undo is the last way back");
        assert_eq!(v.trash().unwrap().len(), 1);
    }
}

mod start {
    use quiddity_core::{Home, Settings};

    use super::*;

    fn starting_at(home: Option<&str>) -> View {
        view_with(|g| {
            g.create_entity("Quiddity", &[("type", text("project"))])
                .unwrap();
            g.create_entity("Twin", &[]).unwrap();
            g.create_entity("Twin", &[]).unwrap();
            g.apply_settings(&Settings {
                home: home.map(|h| h.parse::<Home>().unwrap()),
                ..Settings::default()
            })
            .unwrap();
        })
    }

    #[test]
    fn views_are_as_set() {
        assert_eq!(starting_at(None).start().unwrap(), Start::Journals);
        assert_eq!(
            starting_at(Some("journals")).start().unwrap(),
            Start::Journals
        );
        assert_eq!(starting_at(Some("all")).start().unwrap(), Start::All);
        assert_eq!(starting_at(Some("graph")).start().unwrap(), Start::Graph);
    }

    #[test]
    fn a_link_opens_its_entity() {
        for link in ["[[Quiddity]]", "[[quiddity#type(project)]]"] {
            let v = starting_at(Some(link));
            let id = id_of(&v, "Quiddity");
            assert_eq!(v.start().unwrap(), Start::Entity { id }, "{link}");
        }
    }

    #[test]
    fn a_link_to_no_one_entity_opens_the_journals() {
        for link in ["[[Nobody]]", "[[Twin]]", "[[Quiddity#type(person)]]"] {
            assert_eq!(
                starting_at(Some(link)).start().unwrap(),
                Start::Journals,
                "{link}"
            );
        }
    }
}

mod meta {
    use super::*;
    use crate::{INVERSE_LIMIT, InverseNode, PropertyValue};

    /// Makes an entity whose properties block is `props`.
    fn entity(graph: &Graph, name: &str, props: &str) -> BlockId {
        let id = graph.create_block(None, None, name).unwrap();
        if !props.is_empty() {
            note(graph, id, props);
        }
        id
    }

    #[test]
    fn meta_properties_are_chips_in_order() {
        let v = view_with(|g| {
            entity(
                g,
                "parent",
                "type:: property\n##inverse(children)\n##transitive",
            );
        });
        let e = v.entity(&id_of(&v, "parent")).unwrap();
        let chips: Vec<_> = e.blocks[0]
            .properties
            .iter()
            .map(|p| (p.key.as_str(), p.meta, p.flags.len()))
            .collect();
        assert_eq!(
            chips,
            [
                ("type", false, 0),
                ("inverse", true, 0),
                ("transitive", true, 0)
            ]
        );
        assert_eq!(
            e.blocks[0].properties[1].value,
            Some(PropertyValue::Text {
                text: "children".into()
            }),
            "a parameter is its value, as text"
        );
        assert_eq!(e.blocks[0].properties[2].value, None);
        assert_eq!(e.blocks[0].properties[1].start, "type:: property\n".len());
    }

    #[test]
    fn flags_go_on_their_chips() {
        let v = view_with(|g| {
            entity(
                g,
                "rating",
                "type:: property\n##value-type(number)\n##colour(red)",
            );
            entity(
                g,
                "born in",
                "type:: property\n##applies-to(#type(person))\n##cardinality(1)",
            );
            entity(g, "Film", "rating:: lots\ntype:: person");
            entity(
                g,
                "Odd",
                "Rating:: 1\nrating:: 2\nrating:: many\ntype:: animal\ntype:: #person\nseen:: a\nseen:: [a, b (c]",
            );
            // Two entities of one name: neither is the property's, so the
            // meta-property on the first means nothing.
            entity(g, "Twin", "##transitive");
            entity(g, "Twin", "");
            let page = entity(g, "Notes", "");
            note(g, page, "Prose first, so the next isn't a properties block");
            note(g, page, "##transitive");
        });
        let film = v.entity(&id_of(&v, "Film")).unwrap();
        let flags: Vec<_> = film.blocks[0]
            .properties
            .iter()
            .map(|p| (p.key.as_str(), p.flags.clone()))
            .collect();
        assert_eq!(flags[0], ("rating", vec!["Not a number".to_owned()]));
        assert_eq!(flags[1].1, Vec::<String>::new());
        assert_eq!(
            film.flags,
            ["Should have born in: 1".to_owned(),],
            "flags with no chip of their own"
        );
        let odd = v.entity(&id_of(&v, "Odd")).unwrap();
        // On the one it is about, where a key is written more than once.
        let says = [
            "",
            "",
            "Not a number",
            "",
            "called #person",
            "",
            "Not a list",
        ];
        for (chip, says) in odd.blocks[0].properties.iter().zip(says) {
            assert_eq!(chip.flags.len(), usize::from(!says.is_empty()), "{chip:?}");
            assert!(chip.flags.iter().all(|f| f.contains(says)), "{chip:?}");
        }
        let twin = v.entity(&id_of(&v, "Twin")).unwrap();
        assert_eq!(
            twin.flags,
            ["Meta-properties mean something only on an entity that is the only one with its name"],
        );

        let rating = v.entity(&id_of(&v, "rating")).unwrap();
        let colour = rating.blocks[0]
            .properties
            .iter()
            .find(|p| p.key == "colour")
            .unwrap();
        assert_eq!(colour.flags, ["Not a meta-property Quiddity knows"]);

        let notes = v.entity(&id_of(&v, "Notes")).unwrap();
        assert_eq!(
            notes.blocks[1].properties[0].flags,
            ["Has no effect outside a property's properties block"]
        );
    }

    #[test]
    fn inherited_values_say_where_they_are_from() {
        let v = view_with(|g| {
            entity(g, "Kind Of", "type:: property\n##inherits\n##transitive");
            entity(g, "living thing", "#alive\nhabitat:: [[Earth]]");
            entity(g, "plant", "kind of:: living thing");
            entity(g, "tree", "kind of:: plant");
            entity(g, "Earth", "");
        });
        let tree = v.entity(&id_of(&v, "tree")).unwrap();
        let inherited: Vec<_> = tree
            .inherited
            .iter()
            .map(|i| (i.key.as_str(), i.value.is_some(), i.from.title.as_str()))
            .collect();
        assert_eq!(
            inherited,
            [
                ("alive", false, "living thing"),
                ("habitat", true, "living thing"),
                ("Kind Of", true, "plant"),
            ]
        );
        assert!(
            matches!(tree.links["Earth"].target, LinkTarget::Entity { .. }),
            "inherited links resolve"
        );
    }

    fn titles_of(nodes: &[InverseNode]) -> Vec<String> {
        nodes
            .iter()
            .map(|n| {
                let children = titles_of(&n.children);
                if children.is_empty() {
                    n.entity.title.clone()
                } else {
                    format!("{} [{}]", n.entity.title, children.join(", "))
                }
            })
            .collect()
    }

    /// Entities with a day come first, latest first, whether a journal or
    /// given theirs by a `##date-for`; the rest follow by name.
    #[test]
    fn references_are_dated_by_date_for() {
        let v = view_with(|g| {
            entity(g, "on-date", "type:: property\n##date-for(#class(Sermon))");
            entity(g, "Topic", "");
            let journal = quiddity_core::create_journal(g, "2026-11-20".parse().unwrap()).unwrap();
            note(g, journal, "Thought about [[Topic]]");
            for (name, props) in [
                ("Zed", ""),
                ("Old", "class:: Sermon\non-date:: 2026-01-04"),
                ("New", "class:: Sermon\non-date:: 2026-12-04"),
                ("Two", "class:: Sermon\non-date:: [2026-01-01, 2026-02-02]"),
                ("Other", "on-date:: 2027-01-01"),
            ] {
                let e = entity(g, name, props);
                note(g, e, "About [[Topic]]");
            }
        });
        let refs = v.references(&id_of(&v, "Topic")).unwrap();
        let shown: Vec<_> = refs
            .iter()
            .map(|r| (r.source.title.as_str(), r.date.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                ("New", Some("2026-12-04")),
                ("2026-11-20", Some("2026-11-20")),
                ("Old", Some("2026-01-04")),
                ("Other", None),
                ("Two", None),
                ("Zed", None),
            ]
        );
    }

    #[test]
    fn inverses_are_trees() {
        let v = view_with(|g| {
            entity(
                g,
                "parent",
                "type:: property\n##transitive\n##inverse(Children)",
            );
            entity(g, "UK", "parent:: Edinburgh");
            entity(g, "Scotland", "parent:: UK");
            entity(g, "Edinburgh", "parent:: Scotland");
            entity(g, "Wales", "parent:: UK");
        });
        let uk = v.entity(&id_of(&v, "UK")).unwrap();
        assert_eq!(uk.inverses.len(), 1);
        assert_eq!(uk.inverses[0].label, "Children");
        assert_eq!(
            titles_of(&uk.inverses[0].tree),
            ["Scotland [Edinburgh]", "Wales"],
            "direct relations only, and none repeated beneath itself"
        );
        assert!(v.entity(&id_of(&v, "Wales")).unwrap().inverses.is_empty());
    }

    #[test]
    fn instances_of_subclasses_nest_under_their_class() {
        let v = view_with(|g| {
            entity(g, "parent", "type:: property\n##inverse(children)");
            entity(
                g,
                "type",
                "type:: property\n##through(parent)\n##inverse(Instances)",
            );
            entity(g, "Persons", "");
            entity(g, "Biblical figures", "parent:: Persons");
            entity(g, "Prophets", "parent:: Biblical figures");
            entity(g, "Empty class", "parent:: Persons");
            entity(g, "Ada", "type:: Persons");
            entity(g, "Eve", "type:: Biblical figures");
            entity(g, "Moses", "type:: Prophets");
        });
        let persons = v.entity(&id_of(&v, "Persons")).unwrap();
        let instances = persons
            .inverses
            .iter()
            .find(|i| i.label == "Instances")
            .unwrap();
        assert_eq!(
            titles_of(&instances.tree),
            ["Ada", "Biblical figures [Eve, Prophets [Moses]]"],
            "a subclass with instances holds them; one without is left out"
        );
        let direct: Vec<_> = instances
            .tree
            .iter()
            .map(|n| (n.entity.title.as_str(), n.direct))
            .collect();
        assert_eq!(direct, [("Ada", true), ("Biblical figures", false)]);
        assert!(instances.tree[1].children[0].direct, "Eve is written");
        assert!(!instances.tree[1].children[1].direct, "Prophets is a class");
    }

    #[test]
    fn a_class_with_only_indirect_instances_lists_them() {
        let v = view_with(|g| {
            entity(g, "parent", "type:: property\n##value-type(ref)");
            entity(
                g,
                "type",
                "type:: property\n##through(parent)\n##inverse(instances)",
            );
            entity(g, "Persons", "");
            entity(g, "Biblical figures", "parent:: Persons");
            entity(g, "Moses", "type:: Biblical figures");
        });
        let persons = v.entity(&id_of(&v, "Persons")).unwrap();
        assert_eq!(
            titles_of(&persons.inverses[0].tree),
            ["Biblical figures [Moses]"]
        );
    }

    #[test]
    fn inverse_trees_stop_at_the_limit() {
        let v = view_with(|g| {
            entity(g, "parent", "type:: property\n##inverse(children)");
            entity(g, "Root", "");
            entity(g, "Big", "parent:: Root");
            for i in 0..INVERSE_LIMIT {
                entity(g, &format!("k{i}"), "parent:: Big");
            }
            entity(g, "Small", "parent:: Root");
            entity(g, "Leaf", "parent:: Small");
        });
        let root = v.entity(&id_of(&v, "Root")).unwrap();
        let tree = &root.inverses[0].tree;
        let count = |nodes: &[InverseNode]| -> usize {
            fn walk(nodes: &[InverseNode]) -> usize {
                nodes.iter().map(|n| 1 + walk(&n.children)).sum()
            }
            walk(nodes)
        };
        assert_eq!(count(tree), INVERSE_LIMIT, "no more than the limit");
        let titles: Vec<_> = tree.iter().map(|n| n.entity.title.as_str()).collect();
        assert_eq!(titles, ["Big", "Small"], "the first level comes first");
        assert_eq!(
            (tree[0].children.len() + tree[0].hidden, tree[1].hidden),
            (INVERSE_LIMIT, 1),
            "what isn't shown is counted"
        );
    }
}

#[test]
fn devices_are_listed_most_recently_seen_first() {
    let v = view_with(|_| {});
    assert!(v.devices().is_empty(), "a new graph has recorded no device");

    let graph = v.graph();
    graph
        .record_stored("old", "2026-10-01T00:00:00Z".parse().unwrap())
        .unwrap();
    graph
        .record_stored("new", "2026-10-03T12:30:00Z".parse().unwrap())
        .unwrap();
    graph
        .vouch_for(
            "also-old",
            &Version::default(),
            "2026-10-01T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
    // Devices are metadata beside the blocks, not entities.
    v.changed();
    assert_eq!(v.entities().unwrap().len(), 0);

    let listed: Vec<(String, String)> = v.devices().into_iter().map(|d| (d.id, d.seen)).collect();
    assert_eq!(
        listed,
        [
            ("new".to_owned(), "2026-10-03T12:30:00Z".to_owned()),
            ("also-old".to_owned(), "2026-10-01T00:00:00Z".to_owned()),
            ("old".to_owned(), "2026-10-01T00:00:00Z".to_owned()),
        ],
        "newest first, ties by ID"
    );

    assert!(v.name_device("old", " Laptop ").unwrap());
    assert!(!v.name_device("nobody", "x").unwrap());
    let names: Vec<Option<String>> = v.devices().into_iter().map(|d| d.name).collect();
    assert_eq!(names, [None, None, Some("Laptop".to_owned())]);
    assert!(v.remove_device("old").unwrap());
    assert!(!v.remove_device("old").unwrap());
    let left: Vec<String> = v.devices().into_iter().map(|d| d.id).collect();
    assert_eq!(left, ["new", "also-old"]);
}

#[test]
fn a_device_can_be_listed_and_a_listed_one_is_left_as_it_is() {
    let v = view_with(|_| {});
    let first = "2026-10-01T00:00:00Z".parse().unwrap();
    v.list_device("peer", first).unwrap();
    assert!(v.name_device("peer", "Phone").unwrap());
    v.list_device("peer", "2026-11-01T00:00:00Z".parse().unwrap())
        .unwrap();
    let listed = v.devices();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].seen, "2026-10-01T00:00:00Z", "not seen again");
    assert_eq!(listed[0].name.as_deref(), Some("Phone"), "name kept");
}

#[test]
fn a_replica_that_has_joined_nothing_is_blank() {
    let blank = View::new(Graph::blank()).unwrap();
    assert!(blank.is_blank());
    // Anything in it, from a new graph or from another device, is not.
    assert!(!view_with(|_| {}).is_blank());
    let source = Graph::new();
    blank.graph().import(&source.snapshot().unwrap()).unwrap();
    assert!(!blank.is_blank());
}

/// A view that has been edited for a while answers as one made afresh from
/// the same graph would. It keeps the text of the blocks between revisions
/// and reads again only what an edit says it changed, so this is what
/// catches an edit that says too little.
mod revisions {
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::*;

    #[derive(Debug, Clone)]
    enum Step {
        Type(Index, &'static str),
        Create(Index, &'static str),
        Split(Index),
        Indent(Index),
        Outdent(Index),
        Move(Index, bool),
        Merge(Index),
        Undo,
        Redo,
        /// Edited behind the view's back, as an import is, then reported.
        Direct(Index, &'static str),
        /// Asks everything, and checks it against a fresh view. Edits between
        /// looks pile up, which is how a text edit comes to be followed by a
        /// structural one before anything has read the first.
        Look,
    }

    fn step() -> impl Strategy<Value = Step> {
        let words = prop::sample::select(vec![
            "alpha ",
            "[[Beta]] ",
            "#gamma ",
            "[[Topic 1]] beta ",
            "id:: one\n",
        ]);
        prop_oneof![
            4 => (any::<Index>(), words.clone()).prop_map(|(i, w)| Step::Type(i, w)),
            2 => (any::<Index>(), words.clone()).prop_map(|(i, w)| Step::Create(i, w)),
            1 => any::<Index>().prop_map(Step::Split),
            1 => any::<Index>().prop_map(Step::Indent),
            1 => any::<Index>().prop_map(Step::Outdent),
            1 => (any::<Index>(), any::<bool>()).prop_map(|(i, up)| Step::Move(i, up)),
            1 => any::<Index>().prop_map(Step::Merge),
            1 => Just(Step::Undo),
            1 => Just(Step::Redo),
            1 => (any::<Index>(), words).prop_map(|(i, w)| Step::Direct(i, w)),
            3 => Just(Step::Look),
        ]
    }

    fn start() -> View {
        let v = view_with(|g| {
            for name in ["Beta", "Topic 1", "Plain"] {
                let page = g.create_entity(name, &[]).unwrap();
                note(g, page, "alpha beta");
                note(g, page, "links to [[Beta]]");
            }
        });
        v.graph().enable_undo();
        v
    }

    /// A view made afresh from the graph `v` is on.
    fn fresh_of(v: &View) -> View {
        View::new(Graph::from_snapshot(&v.graph().snapshot().unwrap()).unwrap()).unwrap()
    }

    /// Everything that reads the whole graph, and each entity's page and
    /// references, which are what the index's backlinks and links answer.
    fn answers(v: &View) -> impl PartialEq + std::fmt::Debug {
        let entities = v.entities().unwrap();
        let pages: Vec<_> = entities
            .iter()
            .map(|e| (v.entity(&e.id).unwrap(), v.references(&e.id).unwrap()))
            .collect();
        (
            entities,
            pages,
            v.summaries().unwrap(),
            v.connections().unwrap(),
            v.search_text("alpha", 100).unwrap(),
            v.search_text("beta", 100).unwrap(),
        )
    }

    fn texts_of(hits: &[BlockHit]) -> Vec<&str> {
        hits.iter().map(|h| h.text.as_str()).collect()
    }

    /// What `settled` makes: an entity "Page" with a properties block and two
    /// notes, and a note in "Other", with undo on.
    struct Settled {
        view: View,
        props: BlockId,
        notes: Vec<BlockId>,
        elsewhere: BlockId,
    }

    /// A view with everything asked once, so that nothing is left to do.
    fn settled() -> Settled {
        let mut parts = None;
        let view = view_with(|g| {
            let other = g.create_entity("Other", &[]).unwrap();
            let elsewhere = note(g, other, "alpha");
            let page = g.create_entity("Page", &[("kind", text("a"))]).unwrap();
            let props = g.children(page)[0];
            let notes = vec![note(g, page, "alpha"), note(g, page, "beta")];
            parts = Some((props, notes, elsewhere));
        });
        let (props, notes, elsewhere) = parts.unwrap();
        view.graph().enable_undo();
        view.summaries().unwrap();
        Settled {
            view,
            props,
            notes,
            elsewhere,
        }
    }

    #[test]
    fn typing_in_a_note_reads_and_builds_nothing_again() {
        let Settled {
            view: v,
            notes,
            elsewhere,
            ..
        } = settled();
        let before = v.work();
        v.splice_text(&elsewhere.to_string(), 0, 0, "[[Page]] ")
            .unwrap();
        v.splice_text(&notes[0].to_string(), 0, 0, "x").unwrap();
        // Everything that reads the corpus or the index.
        v.summaries().unwrap();
        v.connections().unwrap();
        v.search_text("alpha", 5).unwrap();
        let after = v.work();
        assert_eq!(after.scans, before.scans);
        assert_eq!(after.index_builds, before.index_builds);
        // Nor were blocks asked where they were put, or any text but the two typed in.
        assert_eq!(after.placements_read, before.placements_read);
        assert_eq!(after.blocks_summed, before.blocks_summed + 2);
        // And it was seen: the new link is a reference.
        let page = id_of(&v, "Page");
        assert_eq!(titles(&v.references(&page).unwrap()), ["Other"]);
    }

    #[test]
    fn typing_in_what_defines_an_entity_builds_the_index_but_reads_no_more() {
        let Settled { view: v, props, .. } = settled();
        let before = v.work();
        v.splice_text(&props.to_string(), 0, 0, "alias:: Pagey\n")
            .unwrap();
        v.summaries().unwrap();
        let after = v.work();
        assert_eq!(after.scans, before.scans);
        assert_eq!(after.index_builds, before.index_builds + 1);
        // The alias is known: following it finds the page, rather than making one.
        let page = id_of(&v, "Page");
        assert_eq!(v.follow_link("Pagey").unwrap(), page);
    }

    #[test]
    fn making_moving_and_undoing_read_the_structure_again() {
        let Settled { view: v, notes, .. } = settled();
        let page = id_of(&v, "Page");
        let mut scans = v.work().scans;
        let mut again = |what: &str| {
            v.summaries().unwrap();
            scans += 1;
            assert_eq!(v.work().scans, scans, "{what}");
        };
        v.create_block(&page, None, "new").unwrap();
        again("a new block");
        assert!(v.indent(&notes[1].to_string()).unwrap());
        again("an indent");
        assert!(v.undo().unwrap());
        again("an undo");
    }

    /// A text edit followed by a structural one, with nothing reading between:
    /// the typed text must not be taken for what the block said before.
    #[test]
    fn typing_before_a_structural_edit_is_not_forgotten() {
        let Settled { view: v, notes, .. } = settled();
        let page = id_of(&v, "Page");
        v.splice_text(&notes[0].to_string(), 0, 0, "typed ")
            .unwrap();
        v.create_block(&page, None, "new").unwrap();
        let hits = v.search_text("typed", 5).unwrap();
        assert_eq!(texts_of(&hits), ["typed alpha"]);
    }

    #[test]
    fn summaries_read_only_what_changed() {
        let Settled { view: v, notes, .. } = settled();
        let page = id_of(&v, "Page");
        let mut before = v.work();
        let mut step = |what: &str, summed: u32, placements: u32| {
            v.summaries().unwrap();
            let after = v.work();
            assert_eq!(
                after.blocks_summed - before.blocks_summed,
                summed,
                "{what}: blocks read"
            );
            assert_eq!(
                after.placements_read - before.placements_read,
                placements,
                "{what}: placements"
            );
            before = after;
        };
        step("asked again", 0, 0);
        v.splice_text(&notes[0].to_string(), 0, 0, "x").unwrap();
        step("a block typed in", 1, 0);
        v.create_block(&page, None, "new").unwrap();
        step("a block made", 1, 1);
        assert!(v.indent(&notes[1].to_string()).unwrap());
        step("a block moved", 0, 1);
        v.changed();
        step("an import", 5, 1);
    }

    #[test]
    fn listing_journals_reads_only_what_changed() {
        let Settled { view: v, notes, .. } = settled();
        let today = "2026-01-05".parse().unwrap();
        let summed = || v.work().blocks_summed;
        v.journals(today).unwrap();
        v.journal_days().unwrap();
        let before = summed();
        v.journals(today).unwrap();
        v.journal_days().unwrap();
        v.summaries().unwrap();
        assert_eq!(summed(), before, "asked again");
        v.splice_text(&notes[0].to_string(), 0, 0, "x").unwrap();
        v.journals(today).unwrap();
        v.journal_days().unwrap();
        assert_eq!(summed(), before + 1, "a block typed in");
    }

    /// The corpus can be brought up to date more than once before the index
    /// is: the index must still be told what the text was when it last looked,
    /// not what it was between.
    #[test]
    fn the_index_is_told_the_text_it_last_saw() {
        let mut linking = None;
        let v = view_with(|g| {
            g.create_entity("Page", &[]).unwrap();
            let other = g.create_entity("Other", &[]).unwrap();
            linking = Some(note(g, other, "[[Page]] x").to_string());
        });
        let linking = linking.unwrap();
        let page = id_of(&v, "Page");
        assert_eq!(titles(&v.references(&page).unwrap()), ["Other"]);

        v.splice_text(&linking, 0, 9, "").unwrap();
        drop(v.corpus().unwrap());
        v.splice_text(&linking, 1, 0, "y").unwrap();
        drop(v.corpus().unwrap());
        assert!(v.references(&page).unwrap().is_empty(), "the link is gone");
        assert_eq!(v.block_text(&linking).unwrap(), "xy");
    }

    /// Typing says whether the entities are as they were, from what has
    /// been read, without reading anything to find out.
    #[test]
    fn typing_says_whether_it_kept_the_entities() {
        let (v, page, notes) = page(&["alpha [[Nowhere]]", "beta"]);
        v.entities().unwrap();
        let (linking, plain) = (&notes[0], &notes[1]);
        let before = v.work();
        // Words in an ordinary block, however often.
        assert!(v.splice_text(plain, 0, 0, "x").unwrap());
        assert!(v.splice_text(plain, 1, 0, "y").unwrap());
        assert!(v.splice_text(linking, 0, 0, "x").unwrap());
        // A link made, in progress, and gone: each is a different set of names.
        assert!(!v.splice_text(plain, 2, 0, " [[Beta]]").unwrap());
        assert!(
            !v.splice_text(plain, 7, 0, "!").unwrap(),
            "the link isn't read until it is asked for"
        );
        assert_eq!(v.work(), before, "nothing was read or built to say so");
        // A name is a root's text, which entities are made of.
        assert!(!v.splice_text(&page, 0, 0, "x").unwrap());
        // After a read the text it read is the one compared with.
        v.entities().unwrap();
        assert!(v.splice_text(plain, 0, 0, "z").unwrap());
        // Structure ends it until the corpus is read again, whether it says
        // only that blocks were made or moved, or that anything may have changed.
        v.entities().unwrap();
        v.create_block(&page, Some(0), "made").unwrap();
        assert!(!v.splice_text(plain, 0, 0, "w").unwrap());
        v.entities().unwrap();
        assert!(v.splice_text(plain, 0, 0, "v").unwrap());
        v.changed();
        assert!(!v.splice_text(plain, 0, 0, "u").unwrap());
        v.entities().unwrap();
        v.split(plain, 1).unwrap();
        assert!(!v.splice_text(plain, 0, 0, "t").unwrap());
    }

    /// An edit that fails changes nothing, so says nothing was kept.
    #[test]
    fn a_failed_splice_keeps_nothing() {
        let (v, _, notes) = page(&["alpha"]);
        v.entities().unwrap();
        assert!(v.splice_text(&notes[0], 99, 0, "x").is_err());
        assert!(v.splice_text("not a block", 0, 0, "x").is_err());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn a_view_edited_for_a_while_agrees_with_a_fresh_one(steps in vec(step(), 1..25)) {
            let v = start();
            // The entities as last read, while nothing but typing that kept
            // them has happened since: what a list held by a caller still says.
            let mut known = None;
            for step in &steps {
                let blocks: Vec<String> =
                    v.graph().blocks().into_iter().map(|b| b.to_string()).collect();
                let pick = |i: &Index| blocks[i.index(blocks.len())].clone();
                if !matches!(step, Step::Type(..) | Step::Look) {
                    known = None;
                }
                // An edit that doesn't apply changes nothing, which is fine.
                match step {
                    Step::Type(i, w) => {
                        if v.splice_text(&pick(i), 0, 0, w).unwrap_or(false) {
                            if let Some(before) = &known {
                                prop_assert_eq!(
                                    before,
                                    &v.entities().unwrap(),
                                    "typing that kept the entities, in {:?}",
                                    steps
                                );
                            }
                        } else {
                            known = None;
                        }
                    }
                    Step::Create(i, w) => { drop(v.create_block(&pick(i), None, w)); }
                    Step::Split(i) => { drop(v.split(&pick(i), 0)); }
                    Step::Indent(i) => { drop(v.indent(&pick(i))); }
                    Step::Outdent(i) => { drop(v.outdent(&pick(i))); }
                    Step::Move(i, up) => { drop(v.move_sibling(&pick(i), if *up { -1 } else { 1 })); }
                    Step::Merge(i) => { drop(v.merge_into_previous(&pick(i))); }
                    Step::Undo => { drop(v.undo()); }
                    Step::Redo => { drop(v.redo()); }
                    Step::Direct(i, w) => {
                        let block: BlockId = pick(i).parse().unwrap();
                        v.graph().set_text(block, w).unwrap();
                        v.graph().commit();
                        v.changed();
                    }
                    Step::Look => {}
                }
                if matches!(step, Step::Look) {
                    let fresh = fresh_of(&v);
                    prop_assert_eq!(answers(&v), answers(&fresh), "after {:?}", step);
                    known = Some(v.entities().unwrap());
                    let check = v.check().unwrap();
                    prop_assert_eq!(check.faults(), 0, "{:?} after {:?}", check.integrity, step);
                }
            }
            let fresh = fresh_of(&v);
            prop_assert_eq!(answers(&v), answers(&fresh), "after all of {:?}", steps);
            let check = v.check().unwrap();
            prop_assert_eq!(check.faults(), 0, "{:?} after all of {:?}", check.integrity, steps);
        }
    }
}

mod stats {
    use std::collections::BTreeSet;

    use quiddity_core::Index;

    use super::*;
    use crate::stats::{
        Check, LISTED, Outcome, Problem, dangling, diff_blocks, diff_indexes, malformed, outcome,
    };
    use crate::virtual_entity::Virtual;

    /// A graph with every kind of link: to an entity, to nowhere, by a tag and
    /// by a property key, an entity nothing links to, and a journal made twice.
    fn busy() -> View {
        view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            note(g, a, "[[Nowhere]] and [[Nowhere]]");
            note(g, a, "[[B]]");
            let b = g.create_entity("B", &[]).unwrap();
            note(g, b, "[[nowhere]]");
            g.create_entity("Lonely", &[]).unwrap();
            // Linked to itself only, which connects it to nothing.
            let me = g.create_entity("Introspective", &[]).unwrap();
            note(g, me, "[[Introspective]]");
            let c = g.create_entity("C", &[("mood", text("x"))]).unwrap();
            note(g, c, "#tagged");
            quiddity_core::create_journal(g, today()).unwrap();
            quiddity_core::create_journal(g, today()).unwrap();
        })
    }

    fn found<'a>(check: &'a Check, name: &str) -> &'a Outcome {
        check
            .integrity
            .iter()
            .chain(&check.content)
            .find(|o| o.name.contains(name))
            .unwrap()
    }

    fn said(outcome: &Outcome) -> Vec<&str> {
        outcome
            .problems
            .iter()
            .map(|p| p.message.as_str())
            .collect()
    }

    #[test]
    fn an_empty_graph_has_nothing_to_count() {
        let stats = view_with(|_| {}).stats().unwrap();
        assert_eq!(
            (stats.blocks, stats.entities, stats.links, stats.orphans),
            (0, 0, 0, 0)
        );
        assert!(stats.virtuals.is_empty());
    }

    #[test]
    fn it_counts_what_the_graph_holds() {
        let v = busy();
        let stats = v.stats().unwrap();
        assert_eq!(stats.blocks, v.graph().blocks().len());
        assert_eq!(
            stats.entities, 6,
            "A, B, Lonely, Introspective, C and one journal"
        );
        assert_eq!(stats.journals, 1);
        assert_eq!(stats.merged_duplicates, 1, "the journal made twice");
        assert_eq!(stats.links, 2, "A to B, and Introspective to itself");
        assert_eq!(
            stats.links_to_nowhere, 4,
            "Nowhere three times, tagged once"
        );
        assert_eq!(stats.ambiguous, 0);
        assert_eq!(stats.blobs, 0);
        assert_eq!(
            stats.orphans, 2,
            "Lonely, and Introspective that links only to itself: A and B link, \
             C links to nowhere, and a journal is none"
        );
    }

    #[test]
    fn virtual_entities_are_listed_most_linked_first_with_who_links() {
        let v = busy();
        let virtuals = v.stats().unwrap().virtuals;
        let rows: Vec<_> = virtuals
            .iter()
            .map(|s| {
                (
                    s.id.as_str(),
                    s.title.as_str(),
                    s.links,
                    s.linked_from,
                    s.key_uses,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("~nowhere", "Nowhere", 3, 2, 0),
                ("~tagged", "tagged", 1, 1, 0),
                ("~mood", "mood", 0, 0, 1),
            ]
        );
        // What All entities says is incoming is what this says.
        for s in &virtuals {
            let row = v
                .summaries()
                .unwrap()
                .into_iter()
                .find(|r| r.id == s.id)
                .unwrap();
            assert_eq!(row.incoming, s.links, "{}", s.id);
        }
    }

    #[test]
    fn equally_linked_virtual_entities_are_in_name_order() {
        let v = view_with(|g| {
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "[[b]] [[C]] [[a]]");
        });
        let titles: Vec<_> = v
            .stats()
            .unwrap()
            .virtuals
            .into_iter()
            .map(|s| s.title)
            .collect();
        assert_eq!(titles, ["a", "b", "C"]);
    }

    #[test]
    fn a_link_that_matches_several_entities_is_counted_once_per_block() {
        let v = view_with(|g| {
            g.create_entity("Same", &[]).unwrap();
            g.create_entity("Same", &[]).unwrap();
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "[[Same]] and [[Same]]");
            note(g, page, "[[Page]]");
        });
        assert_eq!(v.stats().unwrap().ambiguous, 1);
    }

    #[test]
    fn a_blob_is_counted() {
        let (v, entity, _) = page(&[]);
        v.attach_blob(&entity, HASH, "image/png", 12, None).unwrap();
        assert_eq!(v.stats().unwrap().blobs, 1);
    }

    #[test]
    fn faults_are_the_integrity_problems_and_not_the_content_ones() {
        let problems = |n: usize| (0..n).map(|i| Problem::new(i.to_string())).collect();
        let outcome = |name: &str, n| Outcome {
            name: name.to_owned(),
            problems: problems(n),
        };
        let check = Check {
            integrity: vec![outcome("a", 2), outcome("b", 1), outcome("c", 0)],
            content: vec![outcome("d", 4)],
        };
        assert_eq!(check.faults(), 3);
    }

    /// The check reads the graph afresh, so an edit that the view was never
    /// told of is what it finds.
    #[test]
    fn an_edit_the_view_was_not_told_of_is_a_fault() {
        let (v, _, blocks) = page(&["held"]);
        v.stats().unwrap();
        let block: BlockId = blocks[0].parse().unwrap();
        v.graph().set_text(block, "edited behind its back").unwrap();
        v.graph().commit();
        let check = v.check().unwrap();
        assert_eq!(check.faults(), 1, "{check:?}");
        assert_eq!(
            said(found(&check, "blocks held")),
            [format!("{block} holds old text: \"held\"")]
        );
        v.changed();
        assert_eq!(v.check().unwrap().faults(), 0, "once it is told");
    }

    #[test]
    fn a_graph_that_has_been_edited_for_a_while_has_no_faults() {
        let v = busy();
        let check = v.check().unwrap();
        assert_eq!(check.faults(), 0, "{check:?}");
        assert_eq!(check.integrity.len(), 5);
        assert!(check.content.iter().all(|o| o.problems.is_empty()));
    }

    #[test]
    fn content_that_doesnt_fit_its_schema_is_reported_with_its_entity() {
        let v = view_with(|g| {
            let rating = g.create_entity("rating", &[]).unwrap();
            note(g, rating, "type:: property\n##value-type(number)");
            let film = g.create_block(None, None, "Film").unwrap();
            note(g, film, "rating:: lots");
        });
        let check = v.check().unwrap();
        let flagged = found(&check, "schemas");
        assert_eq!(said(flagged), ["Film: Not a number"]);
        assert_eq!(flagged.problems[0].id, Some(id_of(&v, "Film")));
        assert_eq!(
            check.faults(),
            0,
            "text that is wrong is not a fault in the graph"
        );
    }

    #[test]
    fn a_page_an_earlier_merge_may_have_folded_into_a_journal_is_reported() {
        let v = view_with(|g| {
            let day = g.create_block(None, None, "2026-10-25").unwrap();
            note(g, day, "##journal(2026-10-25)");
            let diary = g.create_block(None, None, "Trip diary").unwrap();
            note(g, diary, "##journal(2026-10-25)");
        });
        let check = v.check().unwrap();
        let left = found(&check, "merges");
        assert_eq!(left.problems.len(), 1, "{left:?}");
        assert!(left.problems[0].message.starts_with("Trip diary: "));
        assert_eq!(left.problems[0].id, Some(id_of(&v, "Trip diary")));
        assert_eq!(
            check.faults(),
            0,
            "it is in the text, not a fault in the graph"
        );
    }

    #[test]
    fn a_hidden_copy_holding_content_is_reported_without_a_link() {
        let v = view_with(|g| {
            let day = g.create_block(None, None, "2026-10-25").unwrap();
            note(g, day, "##journal(2026-10-25)");
            let copy = g.create_block(None, None, "2026-10-25").unwrap();
            note(g, copy, "##journal(2026-10-25)");
            g.create_block(Some(copy), None, "Walked up the hill")
                .unwrap();
        });
        let check = v.check().unwrap();
        let left = found(&check, "merges");
        assert_eq!(left.problems.len(), 1, "{left:?}");
        assert!(left.problems[0].message.contains("hidden as a duplicate"));
        // It would open as the page it was merged into.
        assert_eq!(left.problems[0].id, None);
    }

    #[test]
    fn a_blob_line_that_cant_be_read_is_a_problem() {
        let (v, entity, _) = page(&["##blob(nonsense)"]);
        let check = v.check().unwrap();
        assert_eq!(
            said(found(&check, "##blob")),
            ["1 of 1 ##blob lines can't be read"]
        );
        v.attach_blob(&entity, HASH, "image/png", 12, None).unwrap();
        let check = v.check().unwrap();
        assert_eq!(
            said(found(&check, "##blob")),
            ["1 of 2 ##blob lines can't be read"]
        );
        let (v, entity, _) = page(&[]);
        v.attach_blob(&entity, HASH, "image/png", 12, None).unwrap();
        assert!(found(&v.check().unwrap(), "##blob").problems.is_empty());
    }

    #[test]
    fn a_long_list_of_problems_is_cut_and_says_how_many_it_left_out() {
        let problems = |n: usize| (0..n).map(|i| Problem::new(i.to_string())).collect();
        assert_eq!(outcome("x", problems(LISTED)).problems.len(), LISTED);
        let cut = outcome("x", problems(LISTED + 10));
        assert_eq!(cut.problems.len(), LISTED + 1);
        assert_eq!(cut.problems[LISTED].message, "…and 10 more");
        assert_eq!(cut.problems[LISTED - 1].message, (LISTED - 1).to_string());
    }

    fn blocks_of(v: &View) -> Vec<Scanned> {
        v.corpus().unwrap().to_vec()
    }

    #[test]
    fn blocks_that_are_the_graphs_have_no_difference() {
        let blocks = blocks_of(&busy());
        assert!(diff_blocks(&blocks, &blocks).is_empty());
    }

    #[test]
    fn blocks_that_have_changed_are_each_named() {
        let blocks = blocks_of(&busy());
        let id = blocks[2].id;

        let mut old = blocks.clone();
        old[2].text.push_str(" edited");
        let said: Vec<_> = diff_blocks(&old, &blocks)
            .into_iter()
            .map(|p| p.message)
            .collect();
        assert_eq!(said, [format!("{id} holds old text: {:?}", old[2].text)]);

        let mut moved = blocks.clone();
        moved[2].parent = blocks
            .iter()
            .map(|b| b.id)
            .find(|b| Some(*b) != blocks[2].parent);
        let said: Vec<_> = diff_blocks(&moved, &blocks)
            .into_iter()
            .map(|p| p.message)
            .collect();
        assert_eq!(said, [format!("{id} is held under another parent")]);

        let said: Vec<_> = diff_blocks(&blocks[..2], &blocks[..3])
            .into_iter()
            .map(|p| p.message)
            .collect();
        assert_eq!(
            said,
            [
                "2 blocks held, and 3 in the graph".to_owned(),
                format!("{id} is in the graph and not held")
            ]
        );

        let said: Vec<_> = diff_blocks(&blocks[..3], &blocks[..2])
            .into_iter()
            .map(|p| p.message)
            .collect();
        assert_eq!(
            said,
            [
                "3 blocks held, and 2 in the graph".to_owned(),
                format!("{id} is held and no longer in the graph")
            ]
        );
    }

    #[test]
    fn the_same_blocks_in_another_order_are_a_difference_too() {
        let blocks = blocks_of(&busy());
        let mut swapped = blocks.clone();
        swapped.swap(1, 2);
        let said: Vec<_> = diff_blocks(&swapped, &blocks)
            .into_iter()
            .map(|p| p.message)
            .collect();
        assert_eq!(said, ["the same blocks, in another order"]);
    }

    /// The index of `v`'s graph, now.
    fn index_of(v: &View) -> Index {
        Index::build(v.graph()).unwrap()
    }

    fn differences(live: &Index, fresh: &Index) -> Vec<String> {
        diff_indexes(live, fresh)
            .into_iter()
            .map(|p| p.message)
            .collect()
    }

    #[test]
    fn indexes_of_the_same_graph_agree() {
        let v = busy();
        assert!(differences(&index_of(&v), &index_of(&v)).is_empty());
    }

    #[test]
    fn a_missing_backlink_is_named_by_its_entity() {
        let mut ids = None;
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            let b = g.create_entity("B", &[]).unwrap();
            ids = Some((a, b));
        });
        let (a, b) = ids.unwrap();
        let before = index_of(&v);
        note(v.graph(), b, "[[A]]");
        let after = index_of(&v);
        assert_eq!(
            differences(&before, &after),
            ["A has 0 backlinks, and 1 in a fresh index"]
        );
        assert_eq!(diff_indexes(&before, &after)[0].id, Some(a.to_string()));
        assert_eq!(
            differences(&after, &before),
            ["A has 1 backlinks, and 0 in a fresh index"]
        );
    }

    #[test]
    fn a_virtual_entity_linked_a_different_number_of_times_is_named_by_its_id() {
        let mut page = None;
        let v =
            view_with(|g| page = Some(g.create_entity("Page", &[("mood", text("x"))]).unwrap()));
        let page = page.unwrap();
        note(v.graph(), page, "[[Nowhere]]");
        let before = index_of(&v);
        note(v.graph(), page, "[[nowhere]] [[Elsewhere]]");
        let after = index_of(&v);
        let said = diff_indexes(&before, &after);
        let rows: Vec<_> = said
            .iter()
            .map(|p| (p.id.as_deref(), p.message.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (
                    Some("~elsewhere"),
                    "elsewhere is linked 0 times, and 1 in a fresh index"
                ),
                (
                    Some("~nowhere"),
                    "nowhere is linked 1 times, and 2 in a fresh index"
                ),
            ]
        );
    }

    #[test]
    fn a_property_key_used_a_different_number_of_times_is_a_difference() {
        let v = view_with(|g| {
            g.create_entity("C", &[("mood", text("x"))]).unwrap();
        });
        let before = index_of(&v);
        v.graph()
            .create_entity("D", &[("mood", text("y"))])
            .unwrap();
        let after = index_of(&v);
        let said = differences(&before, &after);
        assert!(
            said.contains(&"mood is used as a key 1 times, and 2 in a fresh index".to_owned()),
            "{said:?}"
        );
        assert!(
            said.iter()
                .any(|m| m == "D is an entity in a fresh index only"),
            "{said:?}"
        );
        assert!(
            differences(&after, &before)
                .iter()
                .any(|m| m == "D isn't an entity in a fresh index")
        );
    }

    #[test]
    fn an_entity_with_another_name_or_other_properties_is_a_difference() {
        let mut ids = None;
        let v = view_with(|g| {
            let a = g.create_entity("A", &[]).unwrap();
            let p = g.create_entity("P", &[("x", text("1"))]).unwrap();
            ids = Some((a, g.children(p)[0]));
        });
        let (a, props) = ids.unwrap();
        let before = index_of(&v);
        v.graph().set_text(a, "A2").unwrap();
        assert_eq!(
            differences(&before, &index_of(&v)),
            ["A is called A2 in a fresh index"]
        );
        v.graph().set_text(a, "A").unwrap();
        v.graph().set_text(props, "x:: 2").unwrap();
        assert_eq!(
            differences(&before, &index_of(&v)),
            ["P has other properties in a fresh index"]
        );
    }

    #[test]
    fn a_blob_one_index_lists_and_the_other_doesnt_is_a_difference() {
        let (v, entity, _) = page(&[]);
        let before = index_of(&v);
        v.attach_blob(&entity, HASH, "image/png", 12, None).unwrap();
        assert_eq!(
            differences(&before, &index_of(&v)),
            ["the blobs listed differ from a fresh index's"]
        );
    }

    fn all_blocks(v: &View) -> BTreeSet<BlockId> {
        v.corpus().unwrap().iter().map(|b| b.id).collect()
    }

    #[test]
    fn links_from_blocks_that_are_there_dangle_nowhere() {
        let v = busy();
        let index = index_of(&v);
        assert!(dangling(&index, &all_blocks(&v)).is_empty());
        let none = dangling(&index, &BTreeSet::new());
        let mut who: Vec<_> = none.iter().map(|p| p.id.clone().unwrap()).collect();
        who.sort();
        let mut linked = vec![id_of(&v, "B"), id_of(&v, "Introspective")];
        linked.sort();
        assert_eq!(who, linked, "A's link to B, and Introspective's to itself");
        assert!(
            none.iter().all(|p| p.message.contains(" has a link from ")),
            "{none:?}"
        );
    }

    fn virtual_of(id: &str, title: &str, sources: &[BlockId]) -> Virtual {
        Virtual {
            id: id.to_owned(),
            title: title.to_owned(),
            sources: sources.to_vec(),
        }
    }

    fn malformed_said(v: &Virtual, index: &Index, blocks: &BTreeSet<BlockId>) -> Vec<String> {
        malformed(v, index, blocks)
            .into_iter()
            .map(|p| p.message)
            .collect()
    }

    #[test]
    fn a_virtual_entity_that_couldnt_be_one_says_why() {
        let v = busy();
        let index = index_of(&v);
        let blocks = all_blocks(&v);
        for real in v.virtuals().unwrap() {
            assert!(
                malformed_said(&real, &index, &blocks).is_empty(),
                "{}",
                real.id
            );
        }
        let source = index.mention("nowhere")[0].source;

        assert_eq!(
            malformed_said(&virtual_of("~x", "Y", &[source]), &index, &blocks),
            ["~x: its title, \"Y\", makes another ID"]
        );
        assert_eq!(
            malformed_said(&virtual_of("~a", "A", &[source]), &index, &blocks),
            ["~a: an entity has this name, so it is not virtual"]
        );
        assert_eq!(
            malformed_said(&virtual_of("~y", "Y", &[]), &index, &blocks),
            ["~y: nothing links to it or uses it as a key"]
        );
        assert!(
            malformed_said(&virtual_of("~mood", "mood", &[]), &index, &blocks).is_empty(),
            "a key needs no link"
        );
        assert_eq!(
            malformed_said(&virtual_of("~y", "Y", &[source]), &index, &BTreeSet::new()),
            [format!("~y: linked from {source}, which is in no entity")]
        );
        let problem = &malformed(&virtual_of("~y", "Y", &[]), &index, &blocks)[0];
        assert_eq!(problem.id.as_deref(), Some("~y"));
    }
}

const HASH: &str = "ea8f163db38682925e4491c5e58d4bb3506ef8c14eb78a86e908c5624a67200f";

/// A file added to a page is a block at its end that says what the file is,
/// and an ordinary block says nothing of the kind. The UI is told this, not
/// left to read the line. Nothing else is made: it has no page of its own.
#[test]
fn a_blob_block_says_what_the_file_is() {
    let (v, page, _) = page(&["first"]);
    let entities = v.entities().unwrap().len();
    let id = v
        .attach_blob(&page, HASH, "Image/PNG", 12_345, Some("cat.png"))
        .unwrap();
    let blocks = v.entity(&page).unwrap().blocks;
    let (plain, blob) = (&blocks[0], blocks.last().unwrap());
    assert_eq!(blob.id, id);
    assert_eq!(
        blob.blob,
        Some(BlobInfo {
            hash: HASH.into(),
            mime: "image/png".into(),
            size: 12_345,
            name: Some("cat.png".into()),
        })
    );
    assert_eq!(plain.blob, None);
    assert_eq!(v.entities().unwrap().len(), entities, "no entity is made");
    // Its line is a chip, unflagged: the UI draws the file and leaves it out.
    assert_eq!(blob.properties.len(), 1);
    assert_eq!(blob.properties[0].key, "blob");
    assert!(blob.properties[0].meta && blob.properties[0].flags.is_empty());
    assert_eq!(v.entity(&page).unwrap().flags, Vec::<String>::new());
}

/// Each file is listed with the page it is on and the device it was added on, if
/// the graph lists that device, since that is where to look for one that isn't
/// here.
#[test]
fn files_say_where_they_came_from() {
    let (v, page, _) = page(&["not a file"]);
    let block = v
        .attach_blob(&page, HASH, "image/png", 12, Some("cat.png"))
        .unwrap();
    let files = v.files().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].block, block);
    assert_eq!(files[0].entity.id, page);
    assert_eq!(files[0].blob.name.as_deref(), Some("cat.png"));
    assert_eq!(files[0].device, None, "nobody has claimed the node");

    v.list_device("other", Timestamp::now()).unwrap();
    v.list_device("laptop", Timestamp::now()).unwrap();
    v.graph.claim_node(v.graph.node_id(), "laptop").unwrap();
    let device = v.files().unwrap().remove(0).device.unwrap();
    assert_eq!(device.id, "laptop");
}

/// A file with no name has none, and a block whose line can't be read is not
/// a file: it says so on its chip.
#[test]
fn a_file_with_no_name_and_a_line_that_is_wrong() {
    let (v, page, ids) = page(&["words"]);
    let id = v
        .attach_blob(&page, HASH, "application/pdf", 0, None)
        .unwrap();
    let nameless = v.entity(&page).unwrap().blocks.pop().unwrap();
    assert_eq!(nameless.id, id);
    assert_eq!(nameless.blob.unwrap().name, None);

    v.splice_text(&ids[0], 0, 0, "##blob(not a hash)\n")
        .unwrap();
    let broken = v.entity(&page).unwrap().blocks.remove(0);
    assert_eq!(broken.blob, None);
    assert_eq!(broken.properties[0].key, "blob");
    assert_eq!(
        broken.properties[0].flags,
        ["the hash must be 64 hexadecimal digits"]
    );
}

/// A blob's line has to be first in its block: anywhere else it is flagged,
/// and the block is not a file.
#[test]
fn a_blob_line_that_is_not_first_is_flagged() {
    let line = format!("##blob({HASH}, image/png, 1)");
    let (v, page, _) = page(&[&format!("words\n{line}")]);
    let block = v.entity(&page).unwrap().blocks.remove(0);
    assert_eq!(block.blob, None);
    assert_eq!(
        block.properties[0].flags,
        ["A blob's line has to be the first line of its block"]
    );
}

/// A blob can be the first block of a page, where a properties block would
/// be: it isn't taken for one.
#[test]
fn a_blob_first_on_a_page_is_not_its_properties_block() {
    let line = format!("##blob({HASH}, image/png, 1)");
    let (v, page, _) = page(&[&line]);
    let entity = v.entity(&page).unwrap();
    assert!(entity.blocks[0].blob.is_some());
    assert!(entity.blocks[0].properties[0].flags.is_empty());
    assert_eq!(entity.flags, Vec::<String>::new());
}

/// A file the UI describes wrongly changes nothing, so a bad answer from the
/// shell can't leave a block behind.
#[test]
fn a_file_described_wrongly_is_not_added() {
    let (v, page, _) = page(&["first"]);
    for (hash, mime) in [("nope", "image/png"), (HASH, "png")] {
        assert!(v.attach_blob(&page, hash, mime, 1, Some("x.png")).is_err());
    }
    assert!(
        v.attach_blob("not a page", HASH, "image/png", 1, None)
            .is_err()
    );
    assert_eq!(v.entity(&page).unwrap().blocks.len(), 1);
}

/// Adding a file is one undo step.
#[test]
fn adding_a_file_is_one_undo_step() {
    let (v, page, _) = page(&["first"]);
    v.graph().enable_undo();
    v.attach_blob(&page, HASH, "image/png", 9, Some("a.png"))
        .unwrap();
    assert_eq!(v.entity(&page).unwrap().blocks.len(), 2);
    assert!(v.undo().unwrap());
    assert_eq!(v.entity(&page).unwrap().blocks.len(), 1);
}

/// A date property's value goes to that day's journal, and a link to a
/// journal is as good as the day it is for.
mod dates {
    use super::*;

    /// A page with a `born` property of the given value, where `born` is a
    /// date and only 2026-10-20 has a journal.
    fn born(value: &str) -> (View, Entity) {
        let v = view_with(|g| {
            let property = g.create_entity("born", &[]).unwrap();
            note(g, property, "##value-type(date)");
            quiddity_core::create_journal(g, "2026-10-20".parse().unwrap()).unwrap();
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, &format!("born:: {value}"));
        });
        let page = v.entity(&id_of(&v, "Page")).unwrap();
        (v, page)
    }

    fn value(page: &Entity) -> &PropertyValue {
        page.blocks[0].properties[0].value.as_ref().unwrap()
    }

    #[test]
    fn a_day_with_a_journal_links_to_it() {
        let (v, page) = born("2026-10-20");
        let journal = id_of(&v, "2026-10-20");
        assert_eq!(
            value(&page),
            &PropertyValue::Link {
                name: "2026-10-20".into(),
                key: "2026-10-20".into()
            }
        );
        assert_eq!(
            page.links["2026-10-20"].target,
            LinkTarget::Entity { id: journal }
        );
        assert!(page.blocks[0].properties[0].flags.is_empty());
    }

    #[test]
    fn a_day_without_a_journal_stays_text() {
        let (_, page) = born("2026-10-21");
        assert_eq!(
            value(&page),
            &PropertyValue::Text {
                text: "2026-10-21".into()
            }
        );
        assert!(page.links.is_empty());
    }

    #[test]
    fn a_list_links_the_days_that_have_journals() {
        let (_, page) = born("[2026-10-20, 2026-10-21]");
        let PropertyValue::List { items } = value(&page) else {
            panic!("{:?}", value(&page));
        };
        assert!(matches!(items[0], PropertyValue::Link { .. }));
        assert!(matches!(items[1], PropertyValue::Text { .. }));
    }

    #[test]
    fn a_link_to_a_journal_is_its_day() {
        let (_, page) = born("[[2026-10-20]]");
        assert!(page.blocks[0].properties[0].flags.is_empty());
        assert!(!page.flags.iter().any(|f| f.contains("date")));
    }

    #[test]
    fn a_link_to_anything_else_is_not_a_day() {
        let (_, page) = born("[[Elsewhere]]");
        assert_eq!(page.blocks[0].properties[0].flags.len(), 1);
    }

    /// A page with `birthday` a day and `wed` an anniversary, and journals
    /// for two Marches.
    fn annual() -> (View, Entity) {
        let v = view_with(|g| {
            let day = g.create_entity("birthday", &[]).unwrap();
            note(g, day, "##value-type(day)");
            let wed = g.create_entity("wed", &[]).unwrap();
            note(g, wed, "##value-type(anniversary)");
            for date in ["2025-03-01", "2026-03-01"] {
                quiddity_core::create_journal(g, date.parse().unwrap()).unwrap();
            }
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "birthday:: Mar 1\nwed:: 2026-03-01");
        });
        let page = v.entity(&id_of(&v, "Page")).unwrap();
        (v, page)
    }

    #[test]
    fn a_day_is_shown_in_its_canonical_form() {
        let (_, page) = annual();
        assert_eq!(
            page.blocks[0].properties[0].value,
            Some(PropertyValue::Text {
                text: "1st March".into()
            })
        );
    }

    #[test]
    fn an_anniversary_links_to_its_own_journal() {
        let (_, page) = annual();
        assert!(matches!(
            page.blocks[0].properties[1].value,
            Some(PropertyValue::Link { .. })
        ));
    }

    #[test]
    fn every_years_journal_lists_the_page_as_a_reference() {
        let (v, _) = annual();
        for day in ["2025-03-01", "2026-03-01"] {
            let references = v.references(&id_of(&v, day)).unwrap();
            assert_eq!(references.len(), 1, "{day}");
            assert_eq!(references[0].source.title, "Page");
        }
    }

    /// Each item of a union is shown as the member that reads it: `died` is
    /// a boolean, a day or an anniversary, or a name.
    #[test]
    fn a_union_shows_each_item_as_its_own_member() {
        let v = view_with(|g| {
            let died = g.create_entity("died", &[]).unwrap();
            note(g, died, "##value-type(boolean | day | anniversary | ref)");
            quiddity_core::create_journal(g, "2026-03-01".parse().unwrap()).unwrap();
            g.create_entity("Iona", &[]).unwrap();
            let page = g.create_entity("Page", &[]).unwrap();
            note(g, page, "died:: yes, Mar 1, 2026-03-01, Iona");
        });
        let page = v.entity(&id_of(&v, "Page")).unwrap();
        let Some(PropertyValue::List { items }) = &page.blocks[0].properties[0].value else {
            panic!("a list");
        };
        assert_eq!(
            items,
            &[
                PropertyValue::Text { text: "yes".into() },
                PropertyValue::Text {
                    text: "1st March".into()
                },
                PropertyValue::Link {
                    key: "2026-03-01".into(),
                    name: "2026-03-01".into()
                },
                PropertyValue::Link {
                    key: "Iona".into(),
                    name: "Iona".into()
                },
            ]
        );
        assert!(page.blocks[0].properties[0].flags.is_empty());
    }

    #[test]
    fn the_journal_is_connected_to_the_property() {
        let (v, _) = born("2026-10-20");
        let connections = v.connections().unwrap();
        let id = |t: &str| id_of(&v, t);
        assert!(
            connections
                .edges
                .iter()
                .any(|e| e.weak && e.source == id("2026-10-20") && e.target == id("born"))
        );
    }
}

/// What the shell sends back, and what other devices do, is mostly records
/// about the graph. Taking them in mustn't read the graph again, which on a
/// large graph stops the page for most of a second each time.
mod arrivals {
    use jiff::Timestamp;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use quiddity_core::{AvailabilityTier, Session, Version};

    use super::*;

    #[derive(Debug, Clone, Copy)]
    enum Sent {
        Commits,
        Named,
        Tier,
        Held,
        Horizon,
        Typed,
        Made,
        Titled,
        Aliased,
    }

    fn sent() -> impl Strategy<Value = Sent> {
        prop_oneof![
            Just(Sent::Commits),
            Just(Sent::Named),
            Just(Sent::Tier),
            Just(Sent::Held),
            Just(Sent::Horizon),
            Just(Sent::Typed),
            Just(Sent::Made),
            Just(Sent::Titled),
            Just(Sent::Aliased),
        ]
    }

    fn send(shell: &Graph, what: Sent) {
        let block = || {
            *shell
                .blocks()
                .last()
                .expect("the start has blocks to type in")
        };
        match what {
            Sent::Commits => {
                shell.commit();
                for commit in shell
                    .cut_commits(shell.node_id(), Session::Begins, Timestamp::UNIX_EPOCH)
                    .unwrap()
                {
                    shell.record_commit(&commit).unwrap();
                }
            }
            Sent::Named => {
                shell.name_device("shell", "A computer").unwrap();
            }
            Sent::Tier => {
                shell
                    .record_tier("shell", AvailabilityTier::Always)
                    .unwrap();
            }
            Sent::Held => {
                shell.record_held("shell", Some(&shell.version())).unwrap();
            }
            Sent::Horizon => {
                let heads = shell.heads_of(&shell.version());
                shell.record_horizon("shell", "phone", &heads).unwrap();
            }
            Sent::Typed => shell.splice_text(block(), 0, 0, "gamma ").unwrap(),
            Sent::Made => {
                let page = shell.create_entity("Arrived", &[]).unwrap();
                note(shell, page, "links to [[Beta]]");
            }
            Sent::Titled => {
                let beta = Index::build(shell).unwrap().named("Beta")[0];
                // A change of case, so the title differs and the name still finds it.
                let title = if shell.text(beta).unwrap() == "Beta" {
                    "BETA"
                } else {
                    "Beta"
                };
                shell.set_text(beta, title).unwrap();
            }
            Sent::Aliased => {
                shell
                    .apply_settings(&Settings {
                        journal_aliases: Some(vec!["dd/MM/yyyy".to_owned()]),
                        ..Settings::default()
                    })
                    .unwrap();
            }
        }
        shell.commit();
    }

    fn pair() -> (View, Graph) {
        let v = view_with(|g| {
            let page = g.create_entity("Beta", &[]).unwrap();
            note(g, page, "alpha beta");
            // Listed, or what is recorded about it would not be written.
            g.record_stored("shell", Timestamp::UNIX_EPOCH).unwrap();
        });
        let shell = Graph::from_snapshot(&v.graph().snapshot().unwrap()).unwrap();
        (v, shell)
    }

    fn take(v: &View, shell: &Graph) {
        let before = v.graph().version();
        let updates = shell.updates_since(&before).unwrap();
        v.graph().import(&updates).unwrap();
        v.imported(&before);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn a_view_that_takes_arrivals_agrees_with_a_fresh_one(
            batches in vec(vec(sent(), 1..4), 1..6),
        ) {
            let (v, shell) = pair();
            v.entities().unwrap();
            for batch in &batches {
                for &what in batch {
                    send(&shell, what);
                }
                take(&v, &shell);
                let fresh =
                    View::new(Graph::from_snapshot(&v.graph().snapshot().unwrap()).unwrap())
                        .unwrap();
                prop_assert_eq!(v.entities().unwrap(), fresh.entities().unwrap(), "{:?}", batch);
                prop_assert_eq!(v.summaries().unwrap(), fresh.summaries().unwrap(), "{:?}", batch);
                prop_assert_eq!(
                    v.connections().unwrap(),
                    fresh.connections().unwrap(),
                    "{:?}",
                    batch
                );
                prop_assert_eq!(v.check().unwrap().faults(), 0, "{:?}", batch);
            }
        }
    }

    #[test]
    fn records_alone_read_nothing_again_and_typing_only_its_block() {
        let (v, shell) = pair();
        // Something of the shell's own writing, for its commits to record.
        send(&shell, Sent::Typed);
        take(&v, &shell);
        v.entities().unwrap();
        let work = v.work();
        for what in [
            Sent::Commits,
            Sent::Named,
            Sent::Tier,
            Sent::Held,
            Sent::Horizon,
        ] {
            let before = v.graph().version();
            send(&shell, what);
            take(&v, &shell);
            assert_ne!(v.graph().version(), before, "{what:?} wrote nothing");
            v.entities().unwrap();
            assert_eq!(v.work(), work, "{what:?}");
        }
        send(&shell, Sent::Typed);
        send(&shell, Sent::Commits);
        take(&v, &shell);
        v.entities().unwrap();
        assert_eq!(v.work(), work, "typing");
    }

    #[test]
    fn a_view_with_nothing_to_compare_with_reads_it_all() {
        let (v, _) = pair();
        v.entities().unwrap();
        let scans = v.work().scans;
        v.imported(&Version::default());
        v.entities().unwrap();
        assert_eq!(v.work().scans, scans + 1);
    }
}

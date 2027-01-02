//! Text nested past what the syntax reads.

use quiddity_core::Graph;
use quiddity_core::outline::{Indent, export_entity, import_outline, parse_outline};

// Brackets past what is read as links and queries are only text, which has to
// come through import, sync and export as it was.
#[test]
fn brackets_nested_past_any_limit_are_kept_as_they_are() {
    let links = "[[a#k(".repeat(100) + "x" + &")]]".repeat(100);
    let query = "##query(".to_owned() + &"~".repeat(1000) + "a)";
    let src = format!("title:: Deep\n\n- {links}\n- {query}\n");
    let graph = Graph::new();
    let outline = parse_outline(&src, Indent::Tabs);
    let page = import_outline(&graph, &outline, "Deep").unwrap();
    let other = Graph::blank();
    graph.commit();
    other
        .import(&graph.updates_since(&other.version()).unwrap())
        .unwrap();
    for graph in [&graph, &other] {
        assert_eq!(export_entity(graph, page).unwrap(), src);
    }
}

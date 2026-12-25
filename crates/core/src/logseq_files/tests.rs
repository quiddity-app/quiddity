use super::*;
use crate::NodeId;

/// What a file is described by, whatever is in it.
fn asset(name: &str) -> Asset {
    Asset::new(&"ab".repeat(32), Asset::type_of(name), 3, None).unwrap()
}

/// A page with these blocks, and the graph it is in.
fn page(blocks: &[&str]) -> (Graph, BlockId) {
    let graph = Graph::new_as(NodeId::new(1));
    let page = graph.create_entity("Page", &[]).unwrap();
    for text in blocks {
        graph.create_block(Some(page), None, text).unwrap();
    }
    graph.commit();
    (graph, page)
}

fn attach(graph: &Graph, names: &[&str]) -> usize {
    let files = names.iter().map(|n| ((*n).to_owned(), asset(n))).collect();
    attach_files(graph, &files).unwrap()
}

fn texts(graph: &Graph, under: BlockId) -> Vec<String> {
    (graph.children(under).into_iter())
        .map(|b| graph.text(b).unwrap())
        .collect()
}

/// The `##blob` line of a file, by its name.
fn line(path: &str, name: &str) -> String {
    Asset {
        name: Some(name.to_owned()),
        ..asset(path)
    }
    .line()
}

#[test]
fn a_block_that_is_a_link_becomes_the_file() {
    let (graph, page) = page(&[
        "![cat.png](../assets/cat_1650_0.png)",
        "  ![](../assets/cat_1650_0.png){:height 10, :width 20} ",
        "![A cat, asleep](../assets/cat_1650_0.png)\nid:: abc",
        "[paper](../assets/paper.pdf)",
    ]);
    assert_eq!(attach(&graph, &["cat_1650_0.png", "paper.pdf"]), 4);
    let cat = "cat_1650_0.png";
    assert_eq!(
        texts(&graph, page),
        [
            line(cat, "cat.png"),
            line(cat, cat),
            format!("{}\nA cat, asleep\nid:: abc", line(cat, cat)),
            format!("{}\npaper", line("paper.pdf", "paper.pdf")),
        ]
    );
    assert_eq!(attach(&graph, &["cat_1650_0.png", "paper.pdf"]), 0, "again");
}

#[test]
fn a_link_among_words_goes_to_a_file_under_the_block() {
    let (graph, page) = page(&[
        "é 🐈 see [the cat](../assets/cat.png) and ![](../assets/dog.png).",
        "again: [cat.png](../assets/cat.png)",
    ]);
    assert_eq!(attach(&graph, &["cat.png", "dog.png"]), 3);
    let [first, second] = graph.children(page)[..] else {
        panic!("two blocks")
    };
    let files = graph.children(first);
    let ids: Vec<_> = (files.iter())
        .map(|&b| graph.ensure_ref_id(b).unwrap())
        .collect();
    assert_eq!(
        texts(&graph, first),
        [
            format!("{}\n##id({})", line("cat.png", "cat.png"), ids[0]),
            format!("{}\n##id({})", line("dog.png", "dog.png"), ids[1]),
        ]
    );
    assert_eq!(
        graph.text(first).unwrap(),
        format!(
            "é 🐈 see [the cat]((({}))) and [dog.png]((({}))).",
            ids[0], ids[1]
        )
    );
    // The same file, so the same block.
    assert_eq!(
        graph.text(second).unwrap(),
        format!("again: [cat.png]((({})))", ids[0])
    );
    assert!(graph.children(second).is_empty());
}

/// A block that is a file already keeps its first line, and a second link in a
/// block that becomes one is a link.
#[test]
fn a_file_can_have_links_to_others() {
    let already = line("dog.png", "dog.png");
    let (graph, page) = page(&[
        "![](../assets/cat.png)\nlike [the dog](../assets/dog.png)",
        &format!("{already}\n![](../assets/cat.png)"),
    ]);
    assert_eq!(attach(&graph, &["cat.png", "dog.png"]), 3);
    let texts = texts(&graph, page);
    assert!(texts[0].starts_with(&format!(
        "{}\nlike [the dog](((",
        line("cat.png", "cat.png")
    )));
    assert!(texts[1].starts_with(&format!("{already}\n[cat.png](((")));
}

#[test]
fn what_is_not_a_link_to_a_file_is_left() {
    let blocks = [
        "[a](https://example.com/assets/cat.png)",
        "[a](../assets/)",
        "[a](../assetscat.png)",
        "[a](../assets/lost.png)",
        "`![](../assets/cat.png)`",
        "../assets/cat.png",
    ];
    let (graph, page) = page(&blocks);
    // Properties have no place for a file.
    graph
        .create_block(Some(page), Some(0), "cover:: [a](../assets/cat.png)")
        .unwrap();
    assert_eq!(attach(&graph, &["cat.png"]), 0);
    assert_eq!(texts(&graph, page)[1..], blocks);
}

#[test]
fn a_label_is_the_name_if_it_could_be() {
    for (label, path, name) in [
        ("Cat.PNG", "cat_1_0.png", "Cat.PNG"),
        ("a cat", "cat.png", "cat.png"),
        ("cat.jpg", "in/a/cat.png", "cat.png"),
        ("README", "x/README", "README"),
        ("", "a[1.png", "a(1.png"),
        ("", "a]1.png", "a)1.png"),
    ] {
        assert_eq!(file_name(label, path), name, "{label}, {path}");
    }
}

#[test]
fn files_are_found_by_the_paths_they_are_linked_to_by() {
    let dir = tempfile::tempdir().unwrap();
    let assets = dir.path().join("assets");
    fs::create_dir_all(assets.join("in/side")).unwrap();
    for name in [
        "cat.png",
        "in/side/My cat.png",
        "Cafe\u{301}.png",
        "50%25.png",
        "unused.png",
        ".hidden",
    ] {
        fs::write(assets.join(name), "x").unwrap();
    }
    let (graph, _) = page(&[
        "![](../assets/cat.png) ![](./assets/in/side/My%20cat.png) ![](/assets/Caf\u{e9}.png)",
        "![](assets/50%25.png) ![](../assets/lost.png) ![](../assets/../secret.png)",
    ]);
    let linked = linked_files(&graph, dir.path()).unwrap();
    let found: Vec<_> = linked.found.keys().map(String::as_str).collect();
    assert_eq!(
        found,
        [
            "50%25.png",
            "Caf\u{e9}.png",
            "cat.png",
            "in/side/My cat.png"
        ]
    );
    for path in linked.found.values() {
        assert_eq!(fs::read_to_string(path).unwrap(), "x");
    }
    let missing: Vec<_> = linked.missing.iter().map(String::as_str).collect();
    assert_eq!(missing, ["../secret.png", "lost.png"]);
    let unlinked: Vec<_> = linked.unlinked.iter().map(String::as_str).collect();
    assert_eq!(unlinked, ["unused.png"]);

    // No directory of files is no files.
    let none = linked_files(&graph, &assets).unwrap();
    assert_eq!((none.found.len(), none.missing.len()), (0, 6));
}

/// Someone else's graph can't bring in a file from outside it.
#[cfg(unix)]
#[test]
fn symbolic_links_are_not_followed() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let (outside, graph_dir) = (dir.path().join("outside"), dir.path().join("graph"));
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(graph_dir.join("assets")).unwrap();
    fs::write(outside.join("secret"), "x").unwrap();
    symlink(outside.join("secret"), graph_dir.join("assets/file")).unwrap();
    symlink(&outside, graph_dir.join("assets/dir")).unwrap();
    let (graph, _) = page(&["[a](../assets/file) [b](../assets/dir/secret)"]);
    let linked = linked_files(&graph, &graph_dir).unwrap();
    assert_eq!((linked.found.len(), linked.unlinked.len()), (0, 0));

    let linked_whole = dir.path().join("linked");
    fs::create_dir(&linked_whole).unwrap();
    symlink(&outside, linked_whole.join("assets")).unwrap();
    let (graph, _) = page(&["[a](../assets/secret)"]);
    assert!(
        linked_files(&graph, &linked_whole)
            .unwrap()
            .found
            .is_empty()
    );
}

#[test]
fn a_type_is_told_by_the_extension() {
    for (name, mime) in [
        ("a.JPEG", "image/jpeg"),
        ("a.b.pdf", "application/pdf"),
        ("pdf", "application/octet-stream"),
        ("a.odd", "application/octet-stream"),
    ] {
        assert_eq!(Asset::type_of(name), mime, "{name}");
    }
}

//! A graph's content is the same on every replica that holds the same changes,
//! whatever order it imported them in, and differs when the graph does.

mod common;

use common::{Op, apply, config, layout, op, sync};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{Content, Graph};

fn edits() -> impl Strategy<Value = Vec<Op>> {
    vec(op(), 0..12)
}

proptest! {
    #![proptest_config(config(48))]

    /// Two replicas edit apart, then meet in either order, and a third takes
    /// everything in one update: all three have one content.
    #[test]
    fn replicas_with_the_same_changes_have_the_same_content(a in edits(), b in edits()) {
        let (x, y, z) = (Graph::new(), Graph::blank(), Graph::blank());
        sync(&x, &y).unwrap();
        for op in &a { apply(&x, op); }
        for op in &b { apply(&y, op); }
        x.import(&y.updates_since(&x.version()).unwrap()).unwrap();
        y.import(&x.updates_since(&y.version()).unwrap()).unwrap();
        z.import(&x.snapshot().unwrap()).unwrap();
        let (cx, cy, cz) = (
            Content::of(&x).unwrap(),
            Content::of(&y).unwrap(),
            Content::of(&z).unwrap(),
        );
        prop_assert_eq!(&cx, &cy);
        prop_assert_eq!(&cx, &cz);
        prop_assert_eq!(cx.hash(), cz.hash());
    }

    /// The hash tells states apart exactly as their blocks, IDs, text and
    /// order do.
    #[test]
    fn the_hash_is_equal_exactly_when_the_layout_is(a in edits(), b in edits()) {
        let (x, y) = (Graph::new(), Graph::new());
        for op in &a { apply(&x, op); }
        for op in &b { apply(&y, op); }
        prop_assert_eq!(
            Content::of(&x).unwrap().hash() == Content::of(&y).unwrap().hash(),
            layout(&x) == layout(&y)
        );
    }
}

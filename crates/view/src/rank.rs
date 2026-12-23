//! Choosing the best few of many candidates.
//!
//! Every list the view offers (titles, property keys and their values, the
//! ways to qualify a link, the keys a block lacks) is ranked the same way. A
//! candidate has a key that compares smaller the better it is: a tuple of
//! tiers, most important first, with [`std::cmp::Reverse`] around a tier where
//! more is better, and the last tiers a name and an ID so that equal
//! candidates come out in an order that doesn't depend on how they arrived.
//! The ways to qualify a link have neither, so their ties keep the order of
//! their normalised keys, which isn't natural order.

/// The `limit` best of `items`, best first, by `key`.
pub(crate) fn best<T, K: Ord>(items: Vec<T>, limit: usize, key: impl Fn(&T) -> K) -> Vec<T> {
    best_pruned(items, limit, |_| (), key)
}

/// The `limit` best of `items`, best first, by `key`, when `key` is dear to
/// make (a collation key for a title, say) and `coarse` is cheap: the
/// candidates that `coarse` can already tell are out of the running are set
/// aside before any `key` is made.
///
/// `key` must order candidates as `coarse` does wherever `coarse` tells them
/// apart (it is `coarse` followed by more tiers), or the best could be set
/// aside. Candidates that `key` can't tell apart stay in the order they were
/// given.
pub(crate) fn best_pruned<T, C: Ord, K: Ord>(
    mut items: Vec<T>,
    limit: usize,
    coarse: impl Fn(&T) -> C,
    key: impl Fn(&T) -> K,
) -> Vec<T> {
    if let Some(last) = limit.checked_sub(1).filter(|&last| last < items.len()) {
        // The `coarse` of the last one wanted says which can be set aside;
        // those that tie with it stay, for `key` to settle.
        // Found among copies, so that the candidates keep their order.
        let mut tiers: Vec<C> = items.iter().map(&coarse).collect();
        let (_, cutoff, _) = tiers.select_nth_unstable(last);
        items.retain(|item| coarse(item) <= *cutoff);
    }
    items.sort_by_cached_key(key);
    items.truncate(limit);
    items
}

#[cfg(test)]
mod tests {
    use std::cmp::Reverse;

    use proptest::prelude::*;

    use super::*;

    /// Items with few distinct tiers, so that ties are the rule.
    fn items() -> impl Strategy<Value = Vec<(u8, u8, u16)>> {
        prop::collection::vec((0..4u8, 0..3u8, any::<u16>()), 0..30)
    }

    proptest! {
        /// The best are the first `limit` of everything sorted, whether or
        /// not the candidates are pruned first.
        #[test]
        fn the_best_are_the_head_of_the_sorted_list(items in items(), limit in 0..35usize) {
            let key = |&(a, b, _): &(u8, u8, u16)| (Reverse(a), b);
            let mut sorted = items.clone();
            sorted.sort_by_key(key);
            sorted.truncate(limit);
            prop_assert_eq!(&best(items.clone(), limit, key), &sorted);
            let pruned = best_pruned(items, limit, |&(a, ..)| Reverse(a), key);
            prop_assert_eq!(&pruned, &sorted);
        }
    }

    proptest! {
        /// A larger limit gives the smaller one's answer and more after it, so
        /// a list can grow without being asked for again from the start.
        #[test]
        fn a_larger_limit_extends_a_smaller_one(
            items in items(), small in 0..35usize, more in 0..10usize,
        ) {
            let key = |&(a, b, _): &(u8, u8, u16)| (Reverse(a), b);
            let coarse = |&(a, ..): &(u8, u8, u16)| Reverse(a);
            let few = best_pruned(items.clone(), small, coarse, key);
            let many = best_pruned(items, small + more, coarse, key);
            prop_assert_eq!(&many[..few.len()], &few[..]);
        }
    }

    #[test]
    fn nothing_is_wanted_of_nothing() {
        assert!(best(vec![3, 1, 2], 0, |&n| n).is_empty());
        assert_eq!(best(vec![3, 1, 2], 2, |&n| n), [1, 2]);
        assert_eq!(best(vec![3, 1, 2], 9, |&n| Reverse(n)), [3, 2, 1]);
    }
}

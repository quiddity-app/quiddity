use std::collections::HashMap;
use std::rc::Rc;

use quiddity_core::syntax::natural_key;

/// The collation keys of the titles last sorted, kept so that sorting the
/// same titles again (as `summaries` does after every keystroke, with one
/// title changed at most) doesn't collate each of them afresh.
#[derive(Debug, Default)]
pub(crate) struct TitleKeys {
    keys: HashMap<String, Rc<[u8]>>,
}

impl TitleKeys {
    /// Sorts `items` by title in natural order, then by id. The cache is
    /// cleared out once it holds twice as many titles as are being sorted, so
    /// it doesn't outgrow the graph.
    pub(crate) fn sort<T>(
        &mut self,
        items: Vec<T>,
        title: impl Fn(&T) -> &str,
        id: impl Fn(&T) -> &str,
    ) -> Vec<T> {
        if self.keys.len() > 2 * items.len() {
            self.keys.clear();
        }
        let mut order: Vec<(Rc<[u8]>, usize)> = items
            .iter()
            .enumerate()
            .map(|(at, item)| {
                let title = title(item);
                let key = if let Some(key) = self.keys.get(title) {
                    Rc::clone(key)
                } else {
                    let key: Rc<[u8]> = Rc::from(natural_key(title));
                    self.keys.insert(title.to_owned(), Rc::clone(&key));
                    key
                };
                (key, at)
            })
            .collect();
        order.sort_unstable_by(|(a, x), (b, y)| {
            a.cmp(b).then_with(|| id(&items[*x]).cmp(id(&items[*y])))
        });
        let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
        order
            .into_iter()
            .filter_map(|(_, at)| slots[at].take())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_naturally_then_by_id_and_forgets_what_is_gone() {
        let mut keys = TitleKeys::default();
        let items = vec![
            ("b", "2"),
            ("Note 10", "1"),
            ("Note 9", "9"),
            ("Note 9", "3"),
        ];
        let mut items = keys.sort(items, |i| i.0, |i| i.1);
        assert_eq!(
            items,
            [
                ("b", "2"),
                ("Note 9", "3"),
                ("Note 9", "9"),
                ("Note 10", "1")
            ]
        );
        assert_eq!(keys.keys.len(), 3);
        // With far fewer titles than are kept, what went is forgotten.
        items.truncate(1);
        let items = keys.sort(items, |i| i.0, |i| i.1);
        assert_eq!(items, [("b", "2")]);
        assert_eq!(keys.keys.len(), 1);
    }

    #[test]
    fn keeps_up_to_twice_as_many_titles_as_are_sorted() {
        let mut keys = TitleKeys::default();
        let both = keys.sort(vec![("a", "1"), ("b", "2")], |i| i.0, |i| i.1);
        assert_eq!(keys.keys.len(), 2);
        // Twice as many kept as sorted is the limit, not over it.
        keys.sort(both[..1].to_vec(), |i| i.0, |i| i.1);
        assert_eq!(keys.keys.len(), 2);
    }
}

use std::cmp::Ordering;

use icu_collator::options::CollatorOptions;
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};

// The collator isn't `Sync`, so each thread builds its own, once.
thread_local! {
    static COLLATOR: CollatorBorrowed<'static> = {
        let mut prefs = CollatorPreferences::default();
        prefs.numeric_ordering = Some(CollationNumericOrdering::True);
        Collator::try_new(prefs, CollatorOptions::default())
            .expect("the root collation is compiled in")
    };
}

/// Compares two titles in the order people expect to read them in: by the
/// Unicode Collation Algorithm's root order, with runs of decimal digits
/// compared by value, so `1 Corinthians 9` comes before `1 Corinthians 11`.
///
/// The root order is used rather than the reader's locale. Every device
/// then lists the same graph in the same order, wherever the list is made. (The
/// UI doesn't compare titles itself: `Intl.Collator` has no way to ask for the
/// root locale, so it keeps the order the core gives it.) Digits
/// of any script count as digits (`١٢` is twelve, and sorts after `٩`), and
/// letters of every script have a place. Titles the collation can't tell
/// apart (a difference it ignores, such as an unassigned character) compare
/// equal, so callers break ties themselves, by id.
#[must_use]
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    COLLATOR.with(|c| c.compare(a, b))
}

/// A key whose byte order is [`natural_cmp`]'s order, for sorting many titles
/// at once: making a key costs more than one comparison, but a sort makes
/// many comparisons of each title, so `sort_by_cached_key` comes out ahead.
#[must_use]
pub fn natural_key(title: &str) -> Vec<u8> {
    let mut key = Vec::new();
    COLLATOR.with(|c| {
        let Ok(()) = c.write_sort_key_to(title, &mut key);
    });
    key
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn sorted(titles: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = titles.iter().map(ToString::to_string).collect();
        v.sort_by(|a, b| natural_cmp(a, b));
        v
    }

    #[test]
    fn numbers_compare_by_value() {
        assert_eq!(
            sorted(&["1 Corinthians 11", "1 Corinthians 9", "1 Corinthians 10"]),
            ["1 Corinthians 9", "1 Corinthians 10", "1 Corinthians 11"],
        );
        assert_eq!(sorted(&["a10", "a2", "a1"]), ["a1", "a2", "a10"]);
    }

    #[test]
    fn digits_of_other_scripts_compare_by_value() {
        // Arabic-Indic, Devanagari and fullwidth digits.
        assert_eq!(sorted(&["سورة ١٢", "سورة ٩"]), ["سورة ٩", "سورة ١٢"]);
        assert_eq!(sorted(&["अध्याय १०", "अध्याय ९"]), ["अध्याय ९", "अध्याय १०"]);
        assert_eq!(sorted(&["第１２章", "第９章"]), ["第９章", "第１２章"]);
    }

    #[test]
    fn digit_scripts_agree_on_value() {
        assert_eq!(natural_cmp("x 12", "x ١٢"), Ordering::Equal);
        assert_eq!(natural_cmp("x 9", "x ١٢"), Ordering::Less);
        assert_eq!(sorted(&["x ١٠", "x 9", "x ٢"]), ["x ٢", "x 9", "x ١٠"]);
    }

    #[test]
    fn scripts_are_ordered_and_case_is_not_ascii() {
        // Not by code point: `Z` is before `a` there.
        assert_eq!(sorted(&["b", "Z", "a"]), ["a", "b", "Z"]);
        assert_eq!(sorted(&["я", "б", "а", "z"]), ["z", "а", "б", "я"]);
        assert_eq!(
            sorted(&["éclair", "eclair", "ezra"]),
            ["eclair", "éclair", "ezra"]
        );
    }

    #[test]
    fn keys_order_as_comparisons_do() {
        let titles = [
            "1 Corinthians 11",
            "1 Corinthians 9",
            "x ١٢",
            "x 12",
            "x ٩",
            "Z",
            "a",
            "é",
            "e",
            "я",
            "第１２章",
            "第９章",
            "",
        ];
        for a in titles {
            for b in titles {
                assert_eq!(
                    natural_key(a).cmp(&natural_key(b)),
                    natural_cmp(a, b),
                    "{a:?} {b:?}"
                );
            }
        }
    }

    proptest! {
        // Mostly digits, in several scripts, and a few letters.
        #[test]
        fn is_a_total_order(
            a in "[a-cA-Cé0-9٠-٩०-९ ]{0,6}",
            b in "[a-cA-Cé0-9٠-٩०-९ ]{0,6}",
            c in "[a-cA-Cé0-9٠-٩०-९ ]{0,6}",
        ) {
            prop_assert_eq!(natural_cmp(&a, &b), natural_cmp(&b, &a).reverse());
            if natural_cmp(&a, &b) != Ordering::Greater && natural_cmp(&b, &c) != Ordering::Greater {
                prop_assert_ne!(natural_cmp(&a, &c), Ordering::Greater);
            }
        }

        #[test]
        fn keys_agree_with_comparisons(
            a in "[a-cA-Cé0-9٠-٩०-९ ]{0,6}",
            b in "[a-cA-Cé0-9٠-٩०-९ ]{0,6}",
        ) {
            prop_assert_eq!(natural_key(&a).cmp(&natural_key(&b)), natural_cmp(&a, &b));
        }

        #[test]
        fn leading_zeros_do_not_change_the_value(n in 0u32..10_000, m in 0u32..10_000) {
            let plain = natural_cmp(&format!("x {n}"), &format!("x {m}"));
            let padded = natural_cmp(&format!("x 00{n}"), &format!("x {m}"));
            // Equal values may differ only in the padding.
            if n != m {
                prop_assert_eq!(padded, plain);
            }
            prop_assert_eq!(plain, n.cmp(&m));
        }
    }
}

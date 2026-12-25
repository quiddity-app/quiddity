use std::borrow::Cow;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark, is_nfc};

/// Text in the form Quiddity stores: Unicode NFC (canonical composition), so
/// that `é` typed as one character or as `e` plus an accent is stored the same
/// way. Borrows when the text is already NFC, which is nearly always.
#[must_use]
pub fn nfc(text: &str) -> Cow<'_, str> {
    if is_nfc(text) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.nfc().collect())
    }
}

/// Whether `c` is a combining mark: part of the letter before it.
#[must_use]
pub fn is_mark(c: char) -> bool {
    is_combining_mark(c)
}

/// Whether `c` is part of a word for names, tags and search: a letter or
/// digit, or a combining mark, which belongs to the letter before it.
#[must_use]
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c)
}

/// Whether `c` is of a script written without spaces between its words:
/// Chinese, Japanese, Thai, Lao, Burmese and Khmer. Where one word ends and the
/// next begins takes a dictionary to say. (Korean has spaces.)
#[must_use]
pub fn is_unspaced(c: char) -> bool {
    // Most text has nothing past here, and search asks of every character.
    c >= '\u{e00}'
        && matches!(c,
            '\u{e00}'..='\u{eff}' // Thai and Lao
            | '\u{1000}'..='\u{109f}' // Myanmar
            | '\u{1780}'..='\u{17ff}' // Khmer
            | '\u{2e80}'..='\u{2fdf}' // Han radicals
            | '\u{3005}'..='\u{3007}' | '\u{3021}'..='\u{3029}' | '\u{3038}'..='\u{303b}'
            | '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' // kana
            | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' // Han
            | '\u{ff66}'..='\u{ff9f}' // half-width katakana
            | '\u{1aff0}'..='\u{1b16f}' // more kana
            | '\u{20000}'..='\u{3ffff}' // more Han
        )
}

/// Whether `c` is written on the character before it, and is no character of
/// its own: a combining mark, or a half-width voicing mark, which folding
/// joins to its kana.
#[must_use]
pub fn joins_previous(c: char) -> bool {
    is_mark(c) || matches!(c, '\u{ff9e}' | '\u{ff9f}')
}

/// Characters that take no space and are not part of a name: the zero-width
/// space, the word joiner and the byte order mark. (The zero-width joiner and
/// non-joiner are kept: emoji sequences and some scripts need them.)
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}')
}

/// The form in which words are compared and indexed: NFKC (so compatibility
/// forms such as `ﬁ` and `Ａ` match their plain spellings), case folded (so
/// `Straße` matches `STRASSE`), and without invisible characters.
#[must_use]
pub fn fold(word: &str) -> String {
    // ASCII has no invisible characters, NFKC leaves it alone and its case
    // folding is lowercasing, so most names skip the Unicode tables. (The
    // index folds every name and key each time it is built.)
    if word.is_ascii() {
        return word.to_ascii_lowercase();
    }
    fold_unicode(word)
}

/// [`fold`] for any text: what the fast path for ASCII must agree with.
fn fold_unicode(word: &str) -> String {
    let plain: String = word.chars().filter(|&c| !is_invisible(c)).nfkc().collect();
    // Folding can denormalise, so compose again.
    caseless::default_case_fold_str(&plain).nfkc().collect()
}

/// Normalises an entity or property name for comparison.
///
/// Names compare ignoring case, leading, trailing and repeated whitespace,
/// and differences of Unicode form (see [`fold`]), so `[[Jane  Doe]]` and
/// `[[jane doe]]` refer to the same names, and so do a composed and a
/// decomposed `Café`.
#[must_use]
pub fn normalise_name(name: &str) -> String {
    // Fold before splitting: invisible characters can't hide or make a
    // boundary, and NFKC can itself make whitespace (`¯` is a space and a
    // combining macron), which must be collapsed too or a second pass would
    // find more to do.
    fold(name).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn collapses_whitespace_and_case() {
        assert_eq!(normalise_name("  Jane \t Doe "), "jane doe");
        assert_eq!(normalise_name("ÉCOLE"), "école");
        assert_eq!(normalise_name(""), "");
    }

    #[test]
    fn identical_looking_names_are_the_same() {
        assert_eq!(normalise_name("Caf\u{e9}"), normalise_name("Cafe\u{301}"));
        assert_eq!(normalise_name("Straße"), normalise_name("STRASSE"));
        assert_eq!(normalise_name("a\u{200b}b"), "ab");
        assert_eq!(normalise_name("\u{fb01}x"), "fix");
        assert_eq!(normalise_name("\u{ff21}"), "a");
        assert_eq!(normalise_name("İ"), normalise_name("i\u{307}"));
    }

    #[test]
    fn whitespace_made_by_folding_is_collapsed_too() {
        // NFKC turns a spacing accent such as `¯` into a space and a combining
        // mark, so the space has to be dealt with after folding, not before.
        assert_eq!(normalise_name("\u{af}"), "\u{304}");
        assert_eq!(normalise_name("a\u{a8} "), "a \u{308}");
        assert_eq!(normalise_name("\u{a8}\u{b4}"), "\u{308} \u{301}");
    }

    #[test]
    fn nfc_composes_and_borrows() {
        assert_eq!(nfc("Cafe\u{301}"), "Caf\u{e9}");
        assert!(matches!(nfc("Caf\u{e9}"), Cow::Borrowed(_)));
        // Compatibility forms are not NFC's business: they stay as written.
        assert_eq!(nfc("\u{fb01}"), "\u{fb01}");
    }

    #[test]
    fn marks_are_word_characters() {
        assert!(is_word_char('\u{301}'));
        assert!(is_word_char('é'));
        assert!(!is_word_char(' '));
        assert!(!is_word_char('#'));
    }

    #[test]
    fn scripts_without_spaces() {
        for c in "東京々〇がガーｶไລမខ⼀\u{20000}\u{1b000}".chars() {
            assert!(is_unspaced(c), "{c}");
        }
        for c in "aéßя한글אअ1 、。".chars() {
            assert!(!is_unspaced(c), "{c}");
        }
    }

    #[test]
    fn marks_join_what_they_are_on() {
        for c in ['\u{301}', '\u{3099}', '\u{ff9e}', '\u{ff9f}'] {
            assert!(joins_previous(c), "{c:?}");
        }
        for c in ['a', 'カ', 'ー', ' '] {
            assert!(!joins_previous(c), "{c:?}");
        }
    }

    /// Strings weighted towards what normalisation changes.
    fn text() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            prop_oneof![
                3 => proptest::char::range('a', 'f'),
                2 => proptest::sample::select(vec![
                    '\u{e9}', '\u{301}', '\u{327}', '\u{df}', 'ẞ', 'İ', '\u{fb01}', '\u{ff21}',
                    '\u{200b}', '\u{200d}', '\u{feff}', ' ', '\t', 'Σ', 'ς', '\u{212b}', 'Å',
                ]),
                1 => any::<char>(),
            ],
            0..12,
        )
        .prop_map(|cs| cs.into_iter().collect())
    }

    proptest! {
        #[test]
        fn normalising_a_name_is_idempotent(s in text()) {
            let once = normalise_name(&s);
            prop_assert_eq!(normalise_name(&once), once);
        }

        /// The ASCII fast path of `fold` is the full folding, only quicker.
        #[test]
        fn folding_ascii_takes_the_same_path_as_unicode(
            s in proptest::collection::vec(0u8..128, 0..16)
        ) {
            let s: String = s.into_iter().map(char::from).collect();
            prop_assert_eq!(fold(&s), fold_unicode(&s));
        }

        #[test]
        fn nfc_is_idempotent(s in text()) {
            let once = nfc(&s).into_owned();
            prop_assert_eq!(nfc(&once), Cow::Borrowed(once.as_str()));
        }

        #[test]
        fn canonically_equivalent_names_match(s in text()) {
            let decomposed: String = s.nfd().collect();
            prop_assert_eq!(normalise_name(&decomposed), normalise_name(&s));
        }
    }
}

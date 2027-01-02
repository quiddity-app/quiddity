alias:: [caseless, unicode-normalization]

- Text is kept in one form and compared in another, so that text which looks the same is the same.
- Storage is NFC
	- Block text is composed (NFC) when it is written to the graph: creating a block, setting its text, and the text inserted by an edit. `é` typed as one character or as `e` and an accent is stored the same way, whichever device or input method made it.
	- NFC changes only canonically equivalent text. Compatibility forms such as `ﬁ` and `Ａ` are stored as written.
	- An edit is composed on its own, not with the text around it: an accent inserted after an `e` by a separate [edit]([[Editing]]) stays decomposed in storage until the block's text is next set. Comparison and search still treat it as `é`.
- Comparison and search are NFKC and case folded
	- Names (links, aliases, property keys, tags) and the words of [[Text search]] are put through NFKC, so compatibility forms match their plain spellings, and then Unicode case folding, so `Straße` matches `STRASSE`. `normalise_name` and `fold` in [[quiddity-syntax]] do it.
	- ASCII text takes a shortcut, lowercasing alone, because NFKC leaves it unchanged and it has no invisible characters. A property test checks that it agrees with the full folding. It matters because the index folds every name and property key each time it is rebuilt.
	- Whitespace is collapsed after folding, not before, because NFKC can make whitespace of its own: `¯` becomes a space and a combining macron. Collapsing first left a name that changed again when normalised a second time.
	- Zero-width spaces, word joiners and byte order marks are dropped from names. The zero-width joiner and non-joiner are kept, because emoji sequences and some scripts need them.
	- Combining marks belong to the letter before them, in tag keys as well as in search words: `#cafe\u0301` is the tag `café`.
	- What is stored is not changed by this: a name keeps the spelling it was written with, and only the comparison key is folded.
- [[Title matching]] folds the same way, and matches aliases too.
- [Export file names]([[Export and import]]) are compared this way too, so two entities whose names differ only in case or Unicode form (`Café` composed and decomposed) are numbered apart (`Café.md`, `Café 2.md`) and can't overwrite each other on a file system, such as macOS's, that treats them as one path.
- quiddity-syntax does it with two libraries: [unicode-normalization](https://github.com/unicode-rs/unicode-normalization) for NFC and NFKC, and [caseless](https://github.com/unicode-rs/rust-caseless) for case folding.

alias:: [Unicode collation, UCA, ICU4X]

- How lists of titles are sorted: by the Unicode Collation Algorithm (the standard way to order text, so that letters of every script, accents and case have a place), with runs of digits compared by value, so `1 Corinthians 9` comes before `1 Corinthians 11`, and `Chapter ٩` (Arabic-Indic digits) before `Chapter ١٢`.
	- What the user sees
		- Every list of titles uses it: [[All entities]], favourites, the lists of what uses a property, search results of equal score, key and value completion, the graphs of the library and the `list` operation of the [[MCP server]].
		- Letters are ordered as the Unicode root collation orders them, not by code point: `a`, `b`, `Z`, then Cyrillic after Latin, and `é` beside `e`. Case and accents only decide between titles that are otherwise the same. Digits of any script count as digits, and `12` and `١٢` are equal in value.
		- The reader's language is not used. A language's own order (Swedish puts `å` after `z`) would make two devices list one graph differently, and the core and the UI would disagree about the rows they hand each other. If it is ever wanted, it should be a setting of the graph, not of the browser.
	- How it works
		- `quiddity_syntax::natural_cmp` is the one comparison, built on the collator of [ICU4X](https://github.com/unicode-org/icu4x), Unicode's internationalisation library for Rust (`icu_collator`, with compiled data), with numeric ordering on, in the root locale. Where titles tie it says so (`Equal`), and the caller breaks the tie, by ID or name, so the order is total.
		- The UI's table doesn't compare titles itself: sorting by title keeps the order the core listed them in, or reverses it. `Intl.Collator` can't be asked for the root locale (`und` falls back to the reader's own), so a second implementation in the browser could disagree. Only the tags column uses `Intl.Collator`, in the reader's language.
		- The collation data is compiled in, which adds to the size of the [[quiddity-wasm]] build.
		- Splitting a title into runs of digits and non-digits and comparing the pieces was the alternative. It is simple, but it needs its own idea of what a digit is and of how to order the text between them, and would still need the collation for the latter.

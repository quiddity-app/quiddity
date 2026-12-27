//! Search: fuzzy matching of names, and the title search built on it.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use quiddity_core::syntax::{
    Link, Qualifier, Value, fold, format_qualifier, is_mark, is_word_char, natural_key, nfc,
    normalise_name,
};
use quiddity_core::{BlockId, EntityInfo, Index, Resolution};
use serde::Serialize;

use crate::query::{EntityRef, link_key, link_qualifiers};
use crate::rank;
use crate::{Picked, Result, View};

/// What a matched character is worth, before bonuses.
const MATCH: i32 = 10;
/// For matching the first character of a word.
pub(crate) const WORD_START: i32 = 15;
/// For matching straight after the previous character, so that a run typed
/// together beats the same letters scattered.
const ADJACENT: i32 = 20;
/// For starting at the first character of the name.
const PREFIX: i32 = 10;
/// For each stretch of skipped characters between two matches.
const GAP: i32 = 8;
/// For matching the case that was typed, which settles ties.
const SAME_CASE: i32 = 1;

/// Where a query matched a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Match {
    /// Higher is better, and only means anything beside the scores of other
    /// names for the same query.
    pub score: i32,
    /// The matched text as `[start, end)` runs, in UTF-16 units of the name
    /// and ascending, for highlighting.
    pub ranges: Vec<(usize, usize)>,
}

struct QueryChar {
    /// What it matches, ignoring case.
    folded: char,
    /// As typed.
    typed: char,
    /// Must match the first character of a word (or, for a capital, the same
    /// capital): typed as a capital, or a letter or digit straight after a space.
    word_start: bool,
}

/// Pushes what `c` compares as (see `quiddity_core::syntax::fold`), which is
/// more than one character for `ß` and `ﬁ` and none for a zero-width space.
fn push_folded(c: char, out: &mut Vec<char>) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
    } else {
        out.extend(fold(c.encode_utf8(&mut [0; 4])).chars());
    }
}

/// A character of the name as it is matched. One character of the name is
/// several when it folds to several, and none when it folds to nothing.
struct Unit {
    folded: char,
    /// The index in the name's characters, which tell what was typed, where
    /// words start, and where it is in the text.
    src: usize,
    /// Whether this is the first of the units of its character: the one that
    /// can start a word or be the same capital.
    first: bool,
}

/// The characters of `name` with where each is in `name`, in UTF-16 units.
///
/// A name that isn't NFC, as one made before text was stored composed may not
/// be, is composed here, a letter with its marks at a time. The characters of
/// one such group share its span, so a highlight covers whatever was written.
fn compose(name: &str) -> (Vec<char>, Vec<(usize, usize)>) {
    let mut chars = Vec::with_capacity(name.len());
    let mut spans = Vec::with_capacity(name.len());
    let mut units = 0;
    if matches!(nfc(name), Cow::Borrowed(_)) {
        for c in name.chars() {
            chars.push(c);
            spans.push((units, units + c.len_utf16()));
            units += c.len_utf16();
        }
        return (chars, spans);
    }
    let mut group = String::new();
    let mut start = 0;
    let flush = |group: &mut String,
                 start: usize,
                 end: usize,
                 chars: &mut Vec<char>,
                 spans: &mut Vec<(usize, usize)>| {
        for c in nfc(group).chars() {
            chars.push(c);
            spans.push((start, end));
        }
        group.clear();
    };
    for c in name.chars() {
        if !group.is_empty() && !is_mark(c) {
            flush(&mut group, start, units, &mut chars, &mut spans);
            start = units;
        }
        group.push(c);
        units += c.len_utf16();
    }
    flush(&mut group, start, units, &mut chars, &mut spans);
    (chars, spans)
}

/// The characters that must be matched: whitespace separates and is never
/// matched itself, but makes the next character start a word.
fn query_chars(query: &str) -> Vec<QueryChar> {
    let mut out = Vec::new();
    let mut after_space = false;
    let mut folded = Vec::new();
    for c in nfc(query).chars() {
        if c.is_whitespace() {
            after_space = true;
            continue;
        }
        let word_start =
            c.is_uppercase() || (after_space && c.is_alphanumeric() && !out.is_empty());
        folded.clear();
        push_folded(c, &mut folded);
        // Only the first of the characters a letter folds to starts a word.
        for (k, &f) in folded.iter().enumerate() {
            out.push(QueryChar {
                folded: f,
                typed: c,
                word_start: word_start && k == 0,
            });
        }
        after_space = false;
    }
    out
}

/// Whether each character begins a word: the first letter or digit after
/// anything else, a capital after a lower-case letter (`camelCase`), and the
/// last capital of a run that a lower-case letter follows (`HTTPServer`).
fn word_starts(chars: &[char]) -> Vec<bool> {
    (0..chars.len())
        .map(|i| {
            let c = chars[i];
            let Some(&prev) = i.checked_sub(1).map(|p| &chars[p]) else {
                return c.is_alphanumeric();
            };
            c.is_alphanumeric()
                && (!is_word_char(prev)
                    || (c.is_uppercase() && prev.is_lowercase())
                    || (c.is_uppercase()
                        && prev.is_uppercase()
                        && chars.get(i + 1).is_some_and(|n| n.is_lowercase())))
        })
        .collect()
}

/// Matches `query` against `name` the way an IDE's "go to" does: the query's
/// characters must appear in order, ignoring case, except that
///
/// - a capital must be the first letter of a word (or the same capital), so
///   `QD` finds `Quiddity Design`, and
/// - a character after a space must also start a word, so `quid d` doesn't
///   find `Quiddity`.
///
/// Of the ways to line the query up, the best scoring is chosen: runs typed
/// together, word starts and the start of the name all count for more.
/// `None` if it doesn't match, or the query is only whitespace.
#[must_use]
pub fn fuzzy_match(query: &str, name: &str) -> Option<Match> {
    let query = query_chars(query);
    let (chars, spans) = compose(name);
    let name = Name::new(chars);
    let (m, n) = (query.len(), name.units.len());
    if m == 0 || m > n {
        return None;
    }

    let (best, from) = align(&query, &name);
    let (end, score) = best_end(&best[m - 1])?;

    let mut at = vec![0; m];
    at[m - 1] = end;
    for i in (1..m).rev() {
        at[i - 1] = from[i][at[i]];
    }
    Some(Match {
        // Shorter names beat longer ones that match the same way.
        score: score.saturating_sub(i32::try_from(name.chars.len()).unwrap_or(i32::MAX)),
        ranges: utf16_runs(
            &at.iter()
                .map(|&u| spans[name.units[u].src])
                .collect::<Vec<_>>(),
        ),
    })
}

/// A name prepared for matching: its characters, where its words start, and
/// the units it folds to.
struct Name {
    chars: Vec<char>,
    starts: Vec<bool>,
    units: Vec<Unit>,
}

impl Name {
    fn new(chars: Vec<char>) -> Self {
        let starts = word_starts(&chars);
        let mut units = Vec::with_capacity(chars.len());
        let mut folded = Vec::new();
        for (src, &c) in chars.iter().enumerate() {
            folded.clear();
            push_folded(c, &mut folded);
            units.extend(folded.iter().enumerate().map(|(k, &folded)| Unit {
                folded,
                src,
                first: k == 0,
            }));
        }
        Self {
            chars,
            starts,
            units,
        }
    }

    /// Whether the query's `i`th character may be matched at the `j`th unit.
    fn fits(&self, query: &[QueryChar], i: usize, j: usize) -> bool {
        let (q, u) = (&query[i], &self.units[j]);
        q.folded == u.folded
            && (!q.word_start
                || (u.first
                    && (self.starts[u.src]
                        || (q.typed.is_uppercase() && self.chars[u.src] == q.typed))))
    }

    /// What matching the query's `i`th character at the `j`th unit scores on
    /// its own.
    fn here(&self, query: &[QueryChar], i: usize, j: usize) -> i32 {
        let u = &self.units[j];
        MATCH
            + if u.first && self.starts[u.src] {
                WORD_START
            } else {
                0
            }
            + if u.first && self.chars[u.src] == query[i].typed {
                SAME_CASE
            } else {
                0
            }
    }
}

/// `best[i][j]`: the best score with `query[i]` matched at unit `j`;
/// `from[i][j]` is where `query[i - 1]` was in that alignment.
fn align(query: &[QueryChar], name: &Name) -> (Vec<Vec<Option<i32>>>, Vec<Vec<usize>>) {
    let (m, n) = (query.len(), name.units.len());
    let mut best = vec![vec![None::<i32>; n]; m];
    let mut from = vec![vec![0usize; n]; m];
    for j in (0..n).filter(|&j| name.fits(query, 0, j)) {
        best[0][j] = Some(name.here(query, 0, j) + if j == 0 { PREFIX } else { 0 });
    }
    for i in 1..m {
        // The best earlier match that leaves a gap before j, as j advances.
        let mut gapped: Option<(i32, usize)> = None;
        for j in i..n {
            if j >= 2 {
                let earlier = best[i - 1][j - 2].map(|s| (s, j - 2));
                gapped = gapped.into_iter().chain(earlier).max_by_key(|&(s, _)| s);
            }
            if !name.fits(query, i, j) {
                continue;
            }
            let adjacent = best[i - 1][j - 1].map(|s| (s + ADJACENT, j - 1));
            let gapped = gapped.map(|(s, k)| (s - GAP, k));
            let Some((score, k)) = [adjacent, gapped]
                .into_iter()
                .flatten()
                .max_by_key(|&(s, _)| s)
            else {
                continue;
            };
            best[i][j] = Some(score + name.here(query, i, j));
            from[i][j] = k;
        }
    }
    (best, from)
}

/// The earliest of the equally good ends, so the answer doesn't depend on
/// iteration order.
fn best_end(last: &[Option<i32>]) -> Option<(usize, i32)> {
    last.iter()
        .enumerate()
        .filter_map(|(j, s)| s.map(|s| (j, s)))
        .fold(None, |top: Option<(usize, i32)>, (j, s)| match top {
            Some((_, t)) if t >= s => top,
            _ => Some((j, s)),
        })
}

/// The spans of the matched characters, in order, as runs: spans that touch
/// or share text make one.
fn utf16_runs(matched: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &(start, end) in matched {
        match runs.last_mut() {
            Some(run) if start <= run.1 => run.1 = run.1.max(end),
            _ => runs.push((start, end)),
        }
    }
    runs
}

/// A property of an entity, for showing beside it in a list of choices.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HitProperty {
    pub key: String,
    /// The value as plain text, or `None` for a bare `#tag`.
    pub value: Option<String>,
}

/// An entity whose title matched a search.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TitleHit {
    pub entity: EntityRef,
    pub score: i32,
    /// As [`Match::ranges`], in the title, or in `alias` when there is one.
    pub ranges: Vec<(usize, usize)>,
    /// The alias this hit is for, when it is not the title: what the entity
    /// was called, or is also called. The `link` is to the alias, so that
    /// choosing it writes the name that was picked.
    pub alias: Option<String>,
    /// The entity's properties, without repeats, in the order written.
    pub properties: Vec<HitProperty>,
    /// The `#key(value)` qualifiers that make a link to this name reach this
    /// entity and no other, as they are written after the name. Empty when
    /// the title is not shared, or when nothing tells the entities apart.
    pub qualifiers: String,
    /// What to write between the brackets to link here: the title or alias,
    /// escaped as needed, then the qualifiers.
    pub link: String,
    /// What picking this says of how the person tells pages apart: the keys of
    /// its qualifiers, as names are compared, or none where this is the only
    /// way to qualify the name.
    pub keys: Vec<String>,
}

/// A value as plain text.
pub(crate) fn plain(value: &Value) -> String {
    match value {
        Value::Text(t) => t.clone(),
        Value::Link(l) => l.name.clone(),
        Value::BlockRef(id) => format!("(({id}))"),
        Value::List(items) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
    }
}

/// The properties of `id` as shown in a list of choices.
pub(crate) fn properties_of(index: &Index, id: BlockId) -> Vec<HitProperty> {
    let mut out: Vec<HitProperty> = Vec::new();
    for p in index.entity(id).map_or(&[][..], |e| &e.properties) {
        let shown = HitProperty {
            key: p.key.clone(),
            value: p.value.as_ref().map(plain),
        };
        if !out.contains(&shown) {
            out.push(shown);
        }
    }
    out
}

/// How many ways of narrowing a link the drop-down offers for one entity.
pub(crate) const MAX_OPTIONS: usize = 3;

/// What a link to the entity counts for, in ranking the keys that could pick it
/// out, per time it has been qualified by a key: those with this entity count
/// far more than those with any other.
const OWN_USE: usize = 20;

/// A way of narrowing a link to one entity, with what it is worth.
struct Candidate {
    qualifiers: Vec<Qualifier>,
    /// How much the keys have been picked to qualify links before, in points,
    /// summed.
    picked: i32,
    /// How many of the entities sharing the name have each key it uses, summed:
    /// the more that have it, the less likely a link is to break when one
    /// of them is edited, so the more it is favoured.
    present: usize,
    /// How many different values those keys have among the entities, summed.
    distinct: usize,
    /// How much the keys are used to qualify links, this entity's weighing most.
    used: usize,
}

/// Sets of qualifiers that, written after the title, each pick `id` out from
/// every other entity a link to that title could reach (those with the same
/// name or alias), best first and at most `limit`. There is one for each of
/// the entity's keys that rules out any of the others, finished greedily (the
/// qualifier that rules out most of those still in the running, preferring
/// `#key(value)` to a bare `#key`, which a rival may come to have).
///
/// They are ordered by how few qualifiers they take, then by how often their
/// keys have been picked before (see [`View::set_picked`]), then by how well the
/// keys serve: present on as many of the entities as possible, with different
/// values, and then by how often links have been qualified by them, much
/// more for this entity than for any. Empty if there are no rivals, or some
/// can't be told apart.
pub(crate) fn qualifier_options(
    index: &Index,
    picked: &Picked,
    id: BlockId,
    title: &str,
    limit: usize,
) -> Vec<Vec<Qualifier>> {
    let Some(own) = index.entity(id) else {
        return Vec::new();
    };
    let rivals: Vec<_> = index
        .named(title)
        .into_iter()
        .filter(|r| index.canonical(*r) != id)
        .filter_map(|r| index.entity(r))
        .collect();
    if rivals.is_empty() {
        return Vec::new();
    }
    let candidates = narrowings(own);
    // Each key is a way in.
    let mut keys: Vec<String> = candidates
        .values()
        .map(|q| normalise_name(&q.key))
        .collect();
    keys.sort();
    keys.dedup();
    let mut options: Vec<Candidate> = Vec::new();
    for key in keys {
        let Some(chosen) = chain_from(&candidates, &rivals, &key) else {
            continue;
        };
        // Qualifiers are worked out from what entities write, and a link also
        // matches what they inherit, so check that the link reaches this
        // entity and no other before it takes one of the places on offer.
        let made = Link {
            name: title.to_owned(),
            qualifiers: chosen.clone(),
        };
        if !reaches(index, &made, id) {
            continue;
        }
        if options
            .iter()
            .any(|o| written_sorted(&o.qualifiers) == written_sorted(&chosen))
        {
            continue;
        }
        options.push(weigh(index, picked, id, own, &rivals, chosen));
    }
    let options = rank::best(options, limit, |o| {
        (
            o.qualifiers.len(),
            Reverse(o.picked),
            Reverse(o.present),
            Reverse(o.distinct),
            Reverse(o.used),
        )
    });
    options.into_iter().map(|o| o.qualifiers).collect()
}

/// Every way of narrowing a link that `own` satisfies, by how it is written.
/// A reference to a block can't be written into a link.
fn narrowings(own: &EntityInfo) -> BTreeMap<String, Qualifier> {
    let mut candidates: BTreeMap<String, Qualifier> = BTreeMap::new();
    for p in &own.properties {
        let mut add = |value: Option<Value>| {
            let written = format_qualifier(&p.key, value.as_ref());
            candidates.entry(written).or_insert(Qualifier {
                key: p.key.clone(),
                value,
            });
        };
        add(None);
        let items = match &p.value {
            Some(Value::List(items)) => items.clone(),
            Some(v) => vec![v.clone()],
            None => vec![],
        };
        for item in items
            .into_iter()
            .filter(|i| !matches!(i, Value::BlockRef(_)))
        {
            // A link matches by its name alone, so it is written as the name:
            // `#class(foo)`, not `#class([[foo]])`, which is easier to read
            // and to parse than brackets inside a link.
            add(Some(match item {
                Value::Link(link) => Value::Text(link.name),
                item => item,
            }));
        }
    }
    candidates
}

/// The candidate that rules out most of the `rivals` still in the running,
/// preferring a value to a bare key, and among equals the first as written.
/// Whether `link` goes to `id` and nowhere else.
pub(crate) fn reaches(index: &Index, link: &Link, id: BlockId) -> bool {
    match index.resolve(link) {
        Resolution::Unique(found) => index.canonical(found) == id,
        _ => false,
    }
}

/// With `only`, among the candidates of that normalised key. `None` if none
/// rules out any.
fn best_narrowing(
    candidates: &BTreeMap<String, Qualifier>,
    rivals: &[&EntityInfo],
    only: Option<&str>,
) -> Option<Qualifier> {
    candidates
        .iter()
        .filter(|(_, q)| only.is_none_or(|k| normalise_name(&q.key) == k))
        .map(|(written, q)| {
            let ruled_out = rivals.iter().filter(|r| !r.matches(q)).count();
            (ruled_out, q.value.is_some(), Reverse(written), q)
        })
        .filter(|(n, ..)| *n > 0)
        .max_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)))
        .map(|(.., q)| q.clone())
}

/// Qualifiers that rule out every one of `rivals`, starting with the best of
/// the key `first` and finishing greedily. `None` if the key rules out
/// nothing, or the chain can't rule out them all.
fn chain_from(
    candidates: &BTreeMap<String, Qualifier>,
    rivals: &[&EntityInfo],
    first: &str,
) -> Option<Vec<Qualifier>> {
    let mut left = rivals.to_vec();
    let mut chosen = Vec::new();
    let mut next = best_narrowing(candidates, &left, Some(first));
    // Each step rules out at least one of the others, so there are at most
    // as many steps as there are others.
    for _ in 0..rivals.len() {
        let Some(q) = next.take() else {
            break;
        };
        left.retain(|r| r.matches(&q));
        chosen.push(q);
        next = if left.is_empty() {
            None
        } else {
            best_narrowing(candidates, &left, None)
        };
    }
    // Some key always rules out something, or no chain would have started,
    // so what is left is only ever those it couldn't.
    left.is_empty().then_some(chosen)
}

/// The keys of a way of qualifying a link, as names are compared.
fn distinct_keys(way: &[Qualifier]) -> BTreeSet<String> {
    way.iter().map(|q| normalise_name(&q.key)).collect()
}

/// The keys, as names are compared, that picking a way of qualifying a link says
/// are preferred, of those there were to pick from: each once, however many
/// values of it the way takes. None where there was only one way: taking it is
/// no choice.
pub(crate) fn picked_keys(way: &[Qualifier], ways: usize) -> Vec<String> {
    if ways > 1 {
        distinct_keys(way).into_iter().collect()
    } else {
        Vec::new()
    }
}

/// How the qualifiers are written, in a fixed order, to tell chains that say
/// the same thing apart from ones that don't.
fn written_sorted(qualifiers: &[Qualifier]) -> Vec<String> {
    let mut written: Vec<_> = qualifiers
        .iter()
        .map(|q| format_qualifier(&q.key, q.value.as_ref()))
        .collect();
    written.sort();
    written
}

/// What `qualifiers` are worth for picking `id` (`own`) out from `rivals`.
fn weigh(
    index: &Index,
    picked: &Picked,
    id: BlockId,
    own: &EntityInfo,
    rivals: &[&EntityInfo],
    qualifiers: Vec<Qualifier>,
) -> Candidate {
    // Picks are counted by key, so a key that is there with two values is
    // still one habit.
    let points = distinct_keys(&qualifiers)
        .iter()
        .map(|k| picked.qualifier_points(k))
        .sum();
    let (mut present, mut distinct, mut used) = (0, 0, 0);
    for q in &qualifiers {
        let k = normalise_name(&q.key);
        let mut values = Vec::new();
        for e in std::iter::once(own).chain(rivals.iter().copied()) {
            // A key with no value is still there.
            let has = e.properties.iter().any(|p| normalise_name(&p.key) == k);
            for v in e.values(&q.key) {
                let v = quiddity_core::canonical_value(v);
                if !values.contains(&v) {
                    values.push(v);
                }
            }
            present += usize::from(has);
        }
        distinct += values.len();
        // Links to this entity are among all the links, so count them once
        // at the higher weight and the rest at one.
        let own_uses = index.qualifier_uses(id, &k);
        used += OWN_USE * own_uses + index.key_qualifier_uses(&k) - own_uses;
    }
    Candidate {
        qualifiers,
        picked: points,
        present,
        distinct,
        used,
    }
}

impl View {
    /// The names that match `query` (see [`fuzzy_match`]), best first and at
    /// most `limit`: each title, and each alias of an entity, is a hit of its
    /// own, so an entity can be found by several names. An alias that is the
    /// title as names are compared, or one the entity repeats, is left out.
    /// Entities that have been picked before (see [`View::set_picked`]) score
    /// a little higher than their names match. Equal scores are in name order.
    ///
    /// `limit` counts names, not rows: a name that several pages share, or
    /// that a page can be told apart from its namesakes by several keys, comes
    /// back as one hit for each way of writing it (at most `MAX_OPTIONS` a
    /// page). That keeps a larger limit an extension of a smaller one's
    /// answer, and the choices for one name together.
    pub fn search_titles(&self, query: &str, limit: usize) -> Result<Vec<TitleHit>> {
        let index = self.index()?;
        let picked = self.picked.borrow();
        let points = picked.entity_points(&index);
        // Real entities come with the ID the index holds them by, so nothing
        // is asked of the graph for each one; a name nobody has made has no
        // ID, no aliases, no properties and no rivals to tell apart.
        let mut hits: Vec<(EntityRef, Option<BlockId>, Match, Option<String>)> = Vec::new();
        let mut consider = |entity: EntityRef, id: Option<BlockId>, aliases: Vec<&Value>| {
            let points = id.and_then(|id| points.get(&id)).copied().unwrap_or(0);
            let matched = |name: &str| {
                fuzzy_match(query, name).map(|m| Match {
                    score: m.score.saturating_add(points),
                    ..m
                })
            };
            if let Some(m) = matched(&entity.title) {
                hits.push((entity.clone(), id, m, None));
            }
            let mut seen = vec![normalise_name(&entity.title)];
            for alias in aliases {
                let alias = plain(alias);
                let name = normalise_name(&alias);
                if seen.contains(&name) {
                    continue;
                }
                seen.push(name);
                if let Some(m) = matched(&alias) {
                    hits.push((entity.clone(), id, m, Some(alias)));
                }
            }
        };
        for entity in index.entities() {
            let entity_ref = EntityRef {
                id: entity.id.to_string(),
                title: entity.name.clone(),
            };
            consider(entity_ref, Some(entity.id), entity.aliases());
        }
        for v in self.virtuals()? {
            let entity_ref = EntityRef {
                id: v.id,
                title: v.title,
            };
            consider(entity_ref, None, Vec::new());
        }
        // Best first, then in title order, as `entities` lists them. Ordering
        // titles is dear, so only those that score as well as the last one
        // wanted are put in order.
        let hits = rank::best_pruned(
            hits,
            limit,
            |(_, _, m, _)| Reverse(m.score),
            |(e, _, m, alias)| {
                let name = natural_key(alias.as_ref().unwrap_or(&e.title));
                (Reverse(m.score), name, e.id.clone())
            },
        );
        Ok(hits
            .into_iter()
            .flat_map(|(entity, id, m, alias)| {
                let name = alias.as_ref().unwrap_or(&entity.title);
                let properties = id.map_or_else(Vec::new, |id| properties_of(&index, id));
                // One way of writing the link for each key that picks the
                // entity out, or just the name where there are none.
                let mut ways = id.map_or_else(Vec::new, |id| {
                    qualifier_options(&index, &picked, id, name, MAX_OPTIONS)
                });
                if ways.is_empty() {
                    ways.push(Vec::new());
                }
                let count = ways.len();
                ways.into_iter()
                    .map(|qualifiers| {
                        let keys = picked_keys(&qualifiers, count);
                        let link = Link {
                            name: name.clone(),
                            qualifiers,
                        };
                        TitleHit {
                            properties: properties.clone(),
                            qualifiers: link_qualifiers(&link),
                            link: link_key(&link),
                            entity: entity.clone(),
                            score: m.score,
                            ranges: m.ranges.clone(),
                            alias: alias.clone(),
                            keys,
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests;

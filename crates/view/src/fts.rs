//! Full-text search over what is written in blocks.
//!
//! Words are runs of letters and digits, compared ignoring case. A block is
//! found when every word of the query matches one of its words, the last
//! also as a prefix, because the query is usually still being typed. Blocks
//! are ranked by BM25 (rarer words and shorter blocks count for more), with a
//! bonus when the words are together and in order. Every query reads every
//! block, as the index does when it is rebuilt.
//!
//! Chinese, Japanese and a few other scripts don't put spaces between words,
//! so there each character is a [`Token`] of its own, and a run of them in a
//! query is found wherever they are next to each other in that order.
//!
//! A block's `##id` line and an entity's `alias` lines aren't searched. An ID
//! is for the program, and other names are found with titles.

use rayon::prelude::*;
use serde::Serialize;

use quiddity_core::ref_id::is_id;
use quiddity_core::syntax::{
    PropertyStyle, fold, is_unspaced, is_word_char, joins_previous, normalise_name, parse_block,
};

use crate::query::EntityRef;
use crate::{Result, View};

/// BM25's weight of a word's repeats, and how far length counts.
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// What a block with a query's words together and in order is worth more.
const PHRASE: f64 = 1.5;

/// How rare a word is: `total` blocks, `df` of which have it.
/// A count as a float, for scoring. Counts above `u32::MAX` are the same to a
/// score, so they saturate rather than lose their low bits.
fn as_f64(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

fn idf(total: f64, df: f64) -> f64 {
    (1.0 + (total - df + 0.5) / (df + 0.5)).ln()
}

/// What a word found `tf` times in a block is worth, given how rare it is and
/// the block's length as a multiple of the average.
fn term_score(idf: f64, tf: f64, length: f64) -> f64 {
    idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * length))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Token {
    /// Folded, so that case and Unicode form don't matter.
    pub text: String,
    /// Where it is in the text, in UTF-16 units.
    pub start: usize,
    pub end: usize,
}

/// The words of `text`, and the characters of what is written without spaces.
pub(crate) fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut units = 0;
    // Where the token being read starts, in bytes and in UTF-16 units, and
    // whether it is a character of a script without spaces.
    let mut current = None;
    for (at, c) in text.char_indices() {
        let word = is_word_char(c);
        if let Some((from, start, unspaced)) = current {
            // A mark is part of what it is on, whatever script it is from, and
            // otherwise a token of a script without spaces is one character.
            // Every search reads every character, and looking up whether one is a
            // mark is slow, so that is only done where it matters.
            if !word || ((unspaced || is_unspaced(c)) && !joins_previous(c)) {
                out.push(token(&text[from..at], start, units));
                current = None;
            }
        }
        if word && current.is_none() {
            current = Some((at, units, is_unspaced(c)));
        }
        units += c.len_utf16();
    }
    out.extend(current.map(|(from, start, _)| token(&text[from..], start, units)));
    out
}

/// The token that is `written` at `start..end`, in the form it is matched in.
fn token(written: &str, start: usize, end: usize) -> Token {
    Token {
        text: fold(written),
        start,
        end,
    }
}

/// The words of a block that a search looks at.
fn searched(text: &str) -> Vec<Token> {
    let mut found = tokens(text);
    // Most blocks have neither, and every search reads every block.
    if !text.contains("##") && !text.contains("::") {
        return found;
    }
    let read = parse_block(text);
    let ids = read.meta.iter().filter(|m| is_id(m)).map(|m| &m.span);
    let aliases = read
        .properties
        .iter()
        .filter(|p| p.style == PropertyStyle::Line && normalise_name(&p.key) == "alias")
        .map(|p| &p.span);
    for skipped in ids.chain(aliases) {
        let start = text[..skipped.start].encode_utf16().count();
        let end = start + text[skipped.clone()].encode_utf16().count();
        found.retain(|t| t.start < start || t.start >= end);
    }
    found
}

/// A word of a query, or a run of characters written without spaces: tokens
/// that have to be found with nothing between them.
struct Term {
    /// All but the last: none, for a word.
    before: Vec<String>,
    end: String,
    /// Whether it is the query's last, so that `end` may be just the start of a
    /// word.
    last: bool,
}

impl Term {
    /// How many tokens it is.
    fn len(&self) -> usize {
        self.before.len() + 1
    }

    /// Whether this is what `tokens` start with.
    ///
    /// It is asked of every word of every block, so what rules most of them out
    /// comes first: the text of one token.
    fn starts(&self, tokens: &[Token]) -> bool {
        let is_end = |t: &Token| t.text == self.end || (self.last && t.text.starts_with(&self.end));
        let ends = self.before.len();
        tokens.get(ends).is_some_and(is_end)
            && self.before.iter().zip(tokens).all(|(b, t)| *b == t.text)
            && tokens[..=ends].windows(2).all(|w| w[0].end == w[1].start)
    }

    /// Where in `tokens` this is, each by the token it starts at.
    fn found(&self, tokens: &[Token]) -> impl Iterator<Item = usize> {
        (0..tokens.len()).filter(|&at| self.starts(&tokens[at..]))
    }
}

/// The terms of `query`, in order.
fn terms(query: &str) -> Vec<Term> {
    let mut out: Vec<Term> = Vec::new();
    let mut end = None;
    for token in tokens(query) {
        let joined = end == Some(token.start);
        end = Some(token.end);
        match out.last_mut() {
            Some(term) if joined => {
                term.before
                    .push(std::mem::replace(&mut term.end, token.text));
            }
            _ => out.push(Term {
                before: Vec::new(),
                end: token.text,
                last: false,
            }),
        }
    }
    if let Some(term) = out.last_mut() {
        term.last = true;
    }
    out
}

/// Whether `terms` are together and in order somewhere in `tokens`.
fn together(terms: &[Term], tokens: &[Token]) -> bool {
    (0..tokens.len()).any(|start| {
        let mut at = start;
        terms.iter().all(|term| {
            let here = tokens.get(at..).is_some_and(|rest| term.starts(rest));
            at += term.len();
            here
        })
    })
}

/// Where the text of `tokens` that `terms` match is: runs in order, with those
/// that touch or overlap made one.
fn matched(terms: &[Term], tokens: &[Token]) -> Vec<(usize, usize)> {
    let mut found: Vec<_> = terms
        .iter()
        .flat_map(|term| {
            let ends = term.len() - 1;
            term.found(tokens)
                .map(move |at| (tokens[at].start, tokens[at + ends].end))
        })
        .collect();
    found.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (start, end) in found {
        match runs.last_mut() {
            Some(run) if start <= run.1 => run.1 = run.1.max(end),
            _ => runs.push((start, end)),
        }
    }
    runs
}

/// A block whose text matched a search.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BlockHit {
    /// The entity the block is on.
    pub entity: EntityRef,
    pub block: String,
    pub text: String,
    pub score: f64,
    /// The words that matched, as ascending `[start, end)` runs of `text` in
    /// UTF-16 units.
    pub ranges: Vec<(usize, usize)>,
}

struct Candidate<'a> {
    block: quiddity_core::BlockId,
    entity: quiddity_core::BlockId,
    text: &'a str,
    tokens: Vec<Token>,
}

impl View {
    /// The blocks whose text matches `query`, best first and at most `limit`.
    /// An entity's own name is a title, not text: see `search_titles`.
    pub fn search_text(&self, query: &str, limit: usize) -> Result<Vec<BlockHit>> {
        let terms = terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let index = self.index()?;
        let mut blocks = Vec::new();
        let corpus = self.corpus()?;
        let mut entity = None;
        for scanned in corpus.iter() {
            if scanned.parent.is_none() {
                entity = Some(scanned.id);
                continue;
            }
            let Some(entity) = entity else {
                continue;
            };
            blocks.push((scanned.id, entity, scanned.text.as_str()));
        }
        let candidates: Vec<_> = blocks
            .into_par_iter()
            .with_min_len(crate::SPLIT)
            .map(|(block, entity, text)| Candidate {
                block,
                entity,
                text,
                tokens: searched(text),
            })
            .collect();

        let total = as_f64(candidates.len());
        let average = as_f64(candidates.iter().map(|c| c.tokens.len()).sum::<usize>()) / total;
        let idf: Vec<f64> = terms
            .iter()
            .map(|term| {
                let has = |c: &&Candidate<'_>| term.found(&c.tokens).next().is_some();
                let holding = candidates.par_iter().with_min_len(crate::SPLIT);
                let df = as_f64(holding.filter(has).count());
                idf(total, df)
            })
            .collect();

        let score = |c| -> Option<(&Candidate<'_>, f64)> {
            let c: &Candidate<'_> = c;
            let counts: Vec<usize> = terms.iter().map(|t| t.found(&c.tokens).count()).collect();
            if counts.contains(&0) {
                return None;
            }
            let length = as_f64(c.tokens.len()) / average;
            let mut score: f64 = counts
                .iter()
                .zip(&idf)
                .map(|(&tf, &idf)| term_score(idf, as_f64(tf), length))
                .sum();
            if terms.len() > 1 && together(&terms, &c.tokens) {
                score *= PHRASE;
            }
            Some((c, score))
        };
        let mut scored: Vec<_> = candidates
            .par_iter()
            .with_min_len(crate::SPLIT)
            .filter_map(score)
            .collect();
        // Equal scores keep a fixed order, whatever order the blocks came in.
        scored.sort_by(|(a, x), (b, y)| y.total_cmp(x).then_with(|| a.block.cmp(&b.block)));
        scored.truncate(limit);

        let entities: Vec<_> = scored
            .iter()
            .map(|(c, _)| index.canonical(c.entity))
            .collect();
        drop(index);
        scored
            .into_iter()
            .zip(entities)
            .map(|((c, score), entity)| {
                Ok(BlockHit {
                    entity: self.entity_ref(entity)?,
                    block: c.block.to_string(),
                    text: c.text.to_owned(),
                    score,
                    ranges: matched(&terms, &c.tokens),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;

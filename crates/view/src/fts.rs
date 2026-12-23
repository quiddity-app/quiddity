//! Full-text search over what is written in blocks.
//!
//! Words are runs of letters and digits, compared ignoring case. A block is
//! found when every word of the query matches one of its words, the last
//! also as a prefix, because the query is usually still being typed. Blocks
//! are ranked by BM25 (rarer words and shorter blocks count for more), with a
//! bonus when the words are together and in order. Every query reads every
//! block, as the index does when it is rebuilt.
//!
//! A block's `##id` line and an entity's `alias` lines aren't searched. An ID
//! is for the program, and other names are found with titles.

use serde::Serialize;

use quiddity_core::ref_id::is_id;
use quiddity_core::syntax::{PropertyStyle, fold, is_word_char, normalise_name, parse_block};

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

/// The words of `text`.
pub(crate) fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut units = 0;
    let mut current: Option<Token> = None;
    for c in text.chars() {
        let width = c.len_utf16();
        if is_word_char(c) {
            let token = current.get_or_insert_with(|| Token {
                text: String::new(),
                start: units,
                end: units,
            });
            token.text.push(c);
            token.end = units + width;
        } else if let Some(token) = current.take() {
            out.push(finish(token));
        }
        units += width;
    }
    out.extend(current.map(finish));
    out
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

/// Replaces a token's text, as written, with the form it is indexed and
/// matched in. Its place in the original text stays as it was.
fn finish(mut token: Token) -> Token {
    token.text = fold(&token.text);
    token
}

/// Whether a query word matches `token`; the last may be just its start.
fn matches(term: &str, last: bool, token: &Token) -> bool {
    token.text == term || (last && token.text.starts_with(term))
}

/// The words of `query`, each with whether it is the last.
fn terms(query: &str) -> Vec<(String, bool)> {
    let words = tokens(query);
    let n = words.len();
    words
        .into_iter()
        .enumerate()
        .map(|(i, t)| (t.text, i + 1 == n))
        .collect()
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
        let mut candidates = Vec::new();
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
            candidates.push(Candidate {
                block: scanned.id,
                entity,
                text: &scanned.text,
                tokens: searched(&scanned.text),
            });
        }

        let total = as_f64(candidates.len());
        let average = as_f64(candidates.iter().map(|c| c.tokens.len()).sum::<usize>()) / total;
        let found_in = |position: usize, c: &Candidate<'_>| {
            let (term, last) = &terms[position];
            c.tokens.iter().filter(|t| matches(term, *last, t)).count()
        };
        let idf: Vec<f64> = (0..terms.len())
            .map(|p| {
                let df = as_f64(candidates.iter().filter(|c| found_in(p, c) > 0).count());
                idf(total, df)
            })
            .collect();

        let mut scored = Vec::new();
        for c in &candidates {
            let counts: Vec<usize> = (0..terms.len()).map(|p| found_in(p, c)).collect();
            if counts.contains(&0) {
                continue;
            }
            let length = as_f64(c.tokens.len()) / average;
            let mut score: f64 = counts
                .iter()
                .zip(&idf)
                .map(|(&tf, &idf)| term_score(idf, as_f64(tf), length))
                .sum();
            let together = c.tokens.windows(terms.len()).any(|w| {
                w.iter()
                    .zip(&terms)
                    .all(|(t, (term, last))| matches(term, *last, t))
            });
            if terms.len() > 1 && together {
                score *= PHRASE;
            }
            scored.push((c, score));
        }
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
                let ranges = c
                    .tokens
                    .iter()
                    .filter(|t| terms.iter().any(|(term, last)| matches(term, *last, t)))
                    .map(|t| (t.start, t.end))
                    .collect();
                Ok(BlockHit {
                    entity: self.entity_ref(entity)?,
                    block: c.block.to_string(),
                    text: c.text.to_owned(),
                    score,
                    ranges,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;

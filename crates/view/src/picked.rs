use std::collections::HashMap;
use std::f64::consts::LN_2;

use quiddity_core::{BlockId, Index};
use serde::Deserialize;

use crate::search::WORD_START;

/// How much each thing has been picked from the lists on offer, for ranking
/// what is offered next. It comes from outside the graph, already faded and
/// added up over the devices, so a view has none until it is told.
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Picked {
    /// By entity ID. One the graph doesn't have counts for nothing.
    pub entities: HashMap<String, f64>,
    /// By the property key a link was qualified with, as names are compared.
    pub qualifiers: HashMap<String, f64>,
}

impl Picked {
    /// What each entity is worth in points of a match's score. What was picked
    /// before its entity was merged into another counts for that one.
    pub(crate) fn entity_points(&self, index: &Index) -> HashMap<BlockId, i32> {
        let mut counts: HashMap<BlockId, f64> = HashMap::new();
        for (id, count) in &self.entities {
            if let Ok(id) = id.parse() {
                *counts.entry(index.canonical(id)).or_default() += count;
            }
        }
        counts
            .into_iter()
            .map(|(id, count)| (id, points(count)))
            .collect()
    }

    /// What qualifying a link by `key`, as names are compared, is worth in
    /// points.
    pub(crate) fn qualifier_points(&self, key: &str) -> i32 {
        self.qualifiers.get(key).copied().map_or(0, points)
    }
}

/// What a count of picks is worth beside the score of a match. The first few
/// tell the most, and it is never more than one letter earns by starting a
/// word: enough to outweigh a shorter title, and not a clearly better match.
fn points(count: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a few tens at the very most, and `as` saturates"
    )]
    let points = (5.0 * count.max(0.0).ln_1p() / LN_2).round() as i32;
    points.min(WORD_START)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_picks_tell_the_most_and_there_is_a_most() {
        let of = [0.0, 0.1, 0.5, 1.0, 3.0, 7.0, 8.0, 1e300].map(points);
        assert_eq!(of, [0, 1, 3, 5, 10, 15, 15, 15]);
        assert_eq!([-1.0, f64::NAN].map(points), [0, 0]);
    }
}

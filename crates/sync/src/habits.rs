use std::collections::BTreeMap;

use jiff::Timestamp;
use quiddity_core::BlockId;
use quiddity_core::syntax::normalise_name;

use crate::DecodeError;
use crate::message::{put, put_len, take, take_string, take_u32};

const DAY: i32 = 24 * 60 * 60;
/// How long, in seconds, a count takes to halve.
const HALF_LIFE: i32 = 30 * DAY;
/// The most that one device can count for one choice, so that an old favourite
/// can be overtaken.
const MOST: f64 = 8.0;
/// How far past now the time kept for a choice can honestly be: the three
/// half-lives that [`MOST`] takes to fade to one, and a day for clocks that
/// disagree. Anything later was made by a clock that is wrong, and would count
/// for the most there is until that time came.
const AHEAD: i32 = 3 * HALF_LIFE + DAY;
/// How far before now it can be before the choice is forgotten: by then it
/// counts for less than a tenth.
const FORGOTTEN: i32 = 100 * DAY;
/// How many choices are kept for a device.
const KEPT: usize = 1000;
/// How many devices are kept: more than one person has. With [`KEPT`] and
/// [`LONGEST`] it bounds what there is to send, whatever a peer passes on, or
/// it could outgrow a message and end the connection that the graph needs.
const DEVICES: usize = 100;
/// The longest name of a device or a key that is kept, in bytes.
const LONGEST: usize = 200;

/// Something a person picks from a list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Choice {
    /// An entity, picked by any of its names.
    Entity(BlockId),
    /// A property key, picked as the way to qualify a link. It is the key as
    /// names are compared: see [`Choice::qualifier`].
    Qualifier(String),
}

const ENTITY: u8 = 1;
const QUALIFIER: u8 = 2;

impl Choice {
    /// The choice of `key`, however it is written, to qualify a link.
    #[must_use]
    pub fn qualifier(key: &str) -> Self {
        Self::Qualifier(normalise_name(key))
    }

    /// Whether it is short enough to keep.
    fn fits(&self) -> bool {
        match self {
            Self::Entity(_) => true,
            Self::Qualifier(key) => key.len() <= LONGEST,
        }
    }
}

/// What has been picked on each of a graph's devices, as counts that fade, for
/// ranking what is offered next time.
///
/// They are kept apart from the graph, where each pick would be history for
/// ever.
///
/// A count is kept as the time at which it will have faded to one. That time
/// stays the same as the count fades, and only moves later as more is picked.
/// Only the device itself adds to its own counts, so of two copies the later
/// time is the newer, and copies merge in any order, any number of times,
/// without counting a pick twice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Habits {
    /// For each device, when each choice's count is one, in seconds since the
    /// epoch.
    devices: BTreeMap<String, BTreeMap<Choice, i64>>,
}

impl Habits {
    /// Counts `choice`, picked on `device`.
    pub fn pick(&mut self, device: &str, choice: Choice, now: Timestamp) {
        let picked = self.devices.entry(device.to_owned()).or_default();
        let before = picked.get(&choice).copied();
        let count = before.and_then(|at| count(at, now)).unwrap_or(0.0) + 1.0;
        let at = one_at(count.min(MOST), now);
        // A clock that has been put back mustn't undo what was counted.
        picked.insert(choice, before.map_or(at, |before| before.max(at)));
        self.forget(now);
    }

    /// Takes in what `other` has that is newer.
    pub fn merge(&mut self, other: &Habits, now: Timestamp) {
        for (device, theirs) in &other.devices {
            let ours = self.devices.entry(device.clone()).or_default();
            for (choice, &at) in theirs.iter().filter(|&(_, &at)| count(at, now).is_some()) {
                let held = ours.entry(choice.clone()).or_insert(at);
                *held = at.max(*held);
            }
        }
        self.forget(now);
    }

    /// What a peer that has been told `told` has yet to hear. What it was told
    /// that can't be right any more, as this device's clock has since been put
    /// back, doesn't stand in the way of what can.
    #[must_use]
    pub fn newer_than(&self, told: &Habits, now: Timestamp) -> Habits {
        let mut newer = self.clone();
        for (device, picked) in &mut newer.devices {
            let told = told.devices.get(device);
            picked.retain(|choice, at| {
                let heard = told.and_then(|told| told.get(choice));
                heard.filter(|&&heard| count(heard, now).is_some()) < Some(&*at)
            });
        }
        newer.forget(now);
        newer
    }

    /// Whether nothing is counted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    /// How much each choice counts for now, over all the devices.
    #[must_use]
    pub fn totals(&self, now: Timestamp) -> BTreeMap<Choice, f64> {
        let mut totals = BTreeMap::new();
        for (choice, &at) in self.devices.values().flatten() {
            if let Some(count) = count(at, now) {
                *totals.entry(choice.clone()).or_default() += count;
            }
        }
        totals
    }

    /// Drops what has faded away, what can't be right, what is too long, and
    /// all but each device's strongest [`KEPT`] and the [`DEVICES`] that picked
    /// most lately. Every device goes by the same rules, so what one drops
    /// isn't brought back by another.
    fn forget(&mut self, now: Timestamp) {
        self.devices.retain(|device, picked| {
            picked.retain(|choice, at| choice.fits() && count(*at, now).is_some());
            let mut strongest: Vec<_> = std::mem::take(picked).into_iter().collect();
            strongest.sort_by(|(a, a_at), (b, b_at)| (b_at, a).cmp(&(a_at, b)));
            strongest.truncate(KEPT);
            picked.extend(strongest);
            device.len() <= LONGEST && !picked.is_empty()
        });
        let mut latest: Vec<_> = self
            .devices
            .iter()
            .map(|(device, picked)| (picked.values().max().copied(), device.clone()))
            .collect();
        latest.sort_by(|(a_at, a), (b_at, b)| (b_at, a).cmp(&(a_at, b)));
        for (_, device) in latest.into_iter().skip(DEVICES) {
            self.devices.remove(&device);
        }
    }

    /// These as bytes, for [`Habits::decode`].
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_len(&mut out, self.devices.len());
        for (device, picked) in &self.devices {
            put(&mut out, device.as_bytes());
            put_len(&mut out, picked.len());
            for (choice, at) in picked {
                let (kind, what) = match choice {
                    Choice::Entity(id) => (ENTITY, id.to_string()),
                    Choice::Qualifier(key) => (QUALIFIER, key.clone()),
                };
                out.push(kind);
                put(&mut out, what.as_bytes());
                out.extend_from_slice(&at.to_le_bytes());
            }
        }
        out
    }

    /// Reads what [`Habits::encode`] wrote. A kind of choice this build doesn't
    /// know is left out, so that newer versions can count more things.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut habits = Self::default();
        let (devices, mut rest) = take_u32(bytes)?;
        for _ in 0..devices {
            let (device, after) = take_string(rest)?;
            let (len, after) = take_u32(after)?;
            rest = after;
            let mut picked = BTreeMap::new();
            for _ in 0..len {
                let (&kind, after) = rest.split_first().ok_or(DecodeError::Malformed)?;
                let (what, after) = take(after)?;
                let (at, after) = after
                    .split_first_chunk::<8>()
                    .ok_or(DecodeError::Malformed)?;
                rest = after;
                let text = || str::from_utf8(what).map_err(|_| DecodeError::Malformed);
                let choice = match kind {
                    ENTITY => Choice::Entity(text()?.parse().map_err(|_| DecodeError::Malformed)?),
                    QUALIFIER => Choice::Qualifier(text()?.to_owned()),
                    _ => continue,
                };
                picked.insert(choice, i64::from_le_bytes(*at));
            }
            habits.devices.insert(device, picked);
        }
        if rest.is_empty() {
            Ok(habits)
        } else {
            Err(DecodeError::Malformed)
        }
    }
}

/// What a choice whose count is one at `at` counts for `now`, or `None` if it
/// is forgotten or `at` can't be right.
fn count(at: i64, now: Timestamp) -> Option<f64> {
    let ahead = i32::try_from(at.checked_sub(now.as_second())?).ok()?;
    (-FORGOTTEN..=AHEAD)
        .contains(&ahead)
        .then(|| (f64::from(ahead) / f64::from(HALF_LIFE)).exp2().min(MOST))
}

/// When what counts for `count` now, at least one and at most [`MOST`], will
/// count for one.
fn one_at(count: f64, now: Timestamp) -> i64 {
    let ahead = (count.log2() * f64::from(HALF_LIFE)).round();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "at most three half-lives, in whole seconds"
    )]
    let ahead = ahead as i64;
    now.as_second() + ahead
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const START: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn entity(n: u16) -> Choice {
        Choice::Entity(format!("{n}@7").parse().unwrap())
    }

    /// A few choices of both kinds, so that they are picked again and again.
    fn choice(n: u8) -> Choice {
        if n.is_multiple_of(2) {
            entity(n.into())
        } else {
            Choice::qualifier(&format!("key {n}"))
        }
    }

    fn total(habits: &Habits, choice: &Choice, now: i64) -> f64 {
        habits.totals(at(now)).get(choice).copied().unwrap_or(0.0)
    }

    #[derive(Debug, Clone)]
    enum Step {
        Pick { device: usize, choice: u8 },
        Merge { to: usize, from: usize },
    }

    const DEVICES: usize = 3;

    fn steps() -> impl Strategy<Value = Vec<(i64, Step)>> {
        let step = prop_oneof![
            (0..DEVICES, 0..4u8).prop_map(|(device, choice)| Step::Pick { device, choice }),
            (0..DEVICES, 0..DEVICES).prop_map(|(to, from)| Step::Merge { to, from }),
        ];
        prop::collection::vec((0..4 * DAY, step), 0..25)
    }

    proptest! {
        /// However copies pass between devices, once each has heard from the
        /// rest they agree, and count each pick once, by its age.
        #[test]
        fn devices_come_to_agree_on_what_was_picked(steps in steps()) {
            let mut devices = vec![Habits::default(); DEVICES];
            let mut picks = Vec::new();
            let mut now = START;
            for (wait, step) in steps {
                now += wait;
                match step {
                    Step::Pick { device, choice: n } => {
                        devices[device].pick(&device.to_string(), choice(n), at(now));
                        picks.push((device, n, now));
                    }
                    Step::Merge { to, from } => {
                        let from = devices[from].clone();
                        devices[to].merge(&from, at(now));
                    }
                }
            }
            for _ in 0..2 {
                for i in 0..DEVICES {
                    let from = devices[i].clone();
                    for to in &mut devices {
                        to.merge(&from, at(now));
                    }
                }
            }
            prop_assert_eq!(&devices[0], &devices[1]);
            prop_assert_eq!(&devices[1], &devices[2]);
            for n in 0..4 {
                let expected: f64 = (0..DEVICES)
                    .map(|device| {
                        let mut count: f64 = 0.0;
                        let mut last = START;
                        for &(_, _, when) in
                            picks.iter().filter(|&&(d, c, _)| (d, c) == (device, n))
                        {
                            count = (faded(count, when - last) + 1.0).min(8.0);
                            last = when;
                        }
                        faded(count, now - last)
                    })
                    .sum();
                let got = total(&devices[0], &choice(n), now);
                prop_assert!((got - expected).abs() < 1e-3, "{got} is not {expected}");
            }
        }

        /// Telling a peer only what is news to it leaves it as a whole copy
        /// would, and there is then no more to tell.
        #[test]
        fn news_is_what_a_peer_lacks(
            picks in prop::collection::vec((0..DEVICES, 0..4u8, any::<bool>()), 0..20),
        ) {
            let (mut ours, mut told) = (Habits::default(), Habits::default());
            for (device, n, heard) in picks {
                ours.pick(&device.to_string(), choice(n), at(START));
                if heard {
                    told.merge(&ours, at(START));
                }
            }
            let news = ours.newer_than(&told, at(START));
            for (device, picked) in &news.devices {
                for (choice, at) in picked {
                    let known = told.devices.get(device).and_then(|told| told.get(choice));
                    prop_assert!(known < Some(at), "{choice:?} is no news");
                }
            }
            told.merge(&news, at(START));
            prop_assert_eq!(&told, &ours);
            prop_assert!(ours.newer_than(&told, at(START)).is_empty());
        }

        #[test]
        fn decoding_gives_back_what_was_encoded(
            picks in prop::collection::vec((0..3u8, 0..6u8, 0..90 * DAY), 0..20),
        ) {
            let mut habits = Habits::default();
            for (device, n, when) in picks {
                habits.pick(&format!("device {device}"), choice(n), at(START + when));
            }
            prop_assert_eq!(Habits::decode(&habits.encode()), Ok(habits));
        }

        #[test]
        fn decoding_anything_does_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..60)) {
            drop(Habits::decode(&bytes));
        }
    }

    #[expect(clippy::cast_precision_loss, reason = "a few months, in seconds")]
    fn faded(count: f64, seconds: i64) -> f64 {
        count * 0.5f64.powf(seconds as f64 / (30 * DAY) as f64)
    }

    #[test]
    fn a_pick_halves_in_thirty_days_and_is_forgotten_after_a_hundred() {
        let mut habits = Habits::default();
        habits.pick("a", entity(1), at(START));
        assert!((total(&habits, &entity(1), START) - 1.0).abs() < 1e-9);
        assert!((total(&habits, &entity(1), START + 30 * DAY) - 0.5).abs() < 1e-9);
        assert!(total(&habits, &entity(1), START + 100 * DAY) > 0.0);
        assert!(habits.totals(at(START + 100 * DAY + 1)).is_empty());
        // And isn't kept, on the device or by one it is sent to.
        let mut other = Habits::default();
        other.merge(&habits, at(START + 100 * DAY + 1));
        assert_eq!(other, Habits::default());
        habits.pick("b", entity(2), at(START + 100 * DAY + 1));
        assert_eq!(habits.devices.keys().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn what_has_faded_away_is_no_news() {
        let mut habits = Habits::default();
        habits.pick("a", entity(1), at(START));
        let nothing = Habits::default();
        assert!(!habits.newer_than(&nothing, at(START)).is_empty());
        assert!(
            habits
                .newer_than(&nothing, at(START + 101 * DAY))
                .is_empty()
        );
    }

    /// Otherwise a peer told of a pick while the clock was wrong would never
    /// hear of those made since it was put right.
    #[test]
    fn what_was_told_with_a_wrong_clock_does_not_hide_what_is_new() {
        let mut told = Habits::default();
        told.pick("a", entity(1), at(START + 200 * DAY));
        let mut habits = Habits::default();
        habits.pick("a", entity(1), at(START));
        assert_eq!(habits.newer_than(&told, at(START)), habits);
    }

    /// A clock that was ahead can't make a favourite that never fades.
    #[test]
    fn a_time_too_far_ahead_counts_for_nothing() {
        let limit = START + 91 * DAY;
        let of = |time| Habits {
            devices: BTreeMap::from([("a".to_owned(), BTreeMap::from([(entity(1), time)]))]),
        };
        assert!((total(&of(limit), &entity(1), START) - 8.0).abs() < 1e-9);
        for time in [limit + 1, i64::MAX, i64::MIN] {
            assert!(of(time).totals(at(START)).is_empty());
            let mut habits = Habits::default();
            habits.merge(&of(time), at(START));
            assert_eq!(habits, Habits::default());
        }
    }

    #[test]
    fn a_clock_put_back_loses_nothing() {
        let mut habits = Habits::default();
        habits.pick("a", entity(1), at(START));
        habits.pick("a", entity(1), at(START));
        let before = habits.clone();
        // Within the day's grace, but too far for the most that can be counted.
        habits.pick("a", entity(1), at(START - 60 * DAY - DAY / 2));
        assert_eq!(habits, before);
    }

    #[test]
    fn only_the_strongest_of_a_device_are_kept() {
        let mut habits = Habits::default();
        for n in 0..=1000 {
            habits.pick("a", entity(n), at(START + i64::from(n)));
        }
        habits.pick("b", entity(0), at(START + 1000));
        assert_eq!(habits.devices["a"].len(), 1000);
        assert!(!habits.devices["a"].contains_key(&entity(0)));
        assert_eq!(habits.devices["b"].len(), 1);
    }

    #[test]
    fn only_the_devices_that_picked_latest_are_kept() {
        let device = |n: i64| format!("{n:03}");
        let mut habits = Habits::default();
        // The later its name, the longer ago it picked, but for two at once.
        for n in 0..=100 {
            habits.pick(&device(n), entity(1), at(START - n.min(99)));
        }
        let kept: Vec<_> = habits.devices.keys().cloned().collect();
        assert_eq!(kept, (0..100).map(device).collect::<Vec<_>>());
    }

    /// The most there can be fits in a message, whatever a peer has made up.
    #[test]
    fn what_is_kept_can_always_be_sent() {
        let long = |n: usize, len: usize| Choice::Qualifier(format!("{n:0len$}"));
        let mut habits = Habits::default();
        habits.pick(&"d".repeat(201), entity(1), at(START));
        habits.pick("a", long(0, 201), at(START));
        assert!(habits.is_empty());
        let most: BTreeMap<_, _> = (0..KEPT).map(|n| (long(n, 200), START)).collect();
        let theirs = Habits {
            devices: BTreeMap::from([("d".repeat(200), most)]),
        };
        habits.merge(&theirs, at(START));
        assert_eq!(habits, theirs);
        assert!(habits.encode().len() * DEVICES < crate::MAX_FRAME);
    }

    /// Which of the equally strong are kept doesn't depend on the order they
    /// came in, or two devices would never agree.
    #[test]
    fn equals_are_kept_in_order_of_what_they_are() {
        let picked = |ns: &mut dyn Iterator<Item = u16>| {
            let mut habits = Habits::default();
            ns.for_each(|n| habits.pick("a", entity(n), at(START)));
            habits
        };
        let up = picked(&mut (0..=1000));
        assert_eq!(up, picked(&mut (0..=1000).rev()));
        assert!(!up.devices["a"].contains_key(&entity(1000)));
    }

    #[test]
    fn a_key_is_the_same_choice_however_it_is_written() {
        assert_eq!(Choice::qualifier("Class"), Choice::qualifier("class"));
    }

    #[test]
    fn a_kind_from_a_newer_build_is_left_out() {
        let mut habits = Habits::default();
        habits.pick("a", choice(1), at(START));
        habits.pick("a", choice(3), at(START));
        let mut bytes = habits.encode();
        // Past two counts and the device's name is the first choice's kind.
        assert_eq!(bytes[13], QUALIFIER);
        bytes[13] = 99;
        let read = Habits::decode(&bytes).unwrap();
        assert_eq!(read.devices["a"].keys().collect::<Vec<_>>(), [&choice(3)]);
        bytes.push(0);
        assert_eq!(Habits::decode(&bytes), Err(DecodeError::Malformed));
    }
}

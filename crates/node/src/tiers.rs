//! Who a device dials, by [`AvailabilityTier`].
//!
//! A device dials the most available tier it can find, and only down to its
//! own: every device in the highest tier first, then, if none of them could be
//! reached, the next tier, until it has tried its own. Devices below its own
//! tier are never dialled, since they are the ones that dial it. So most of the
//! time everyone connects to the always-on nodes, which mesh with each other
//! because their own tier is the first they try; and where there are none,
//! the devices on mains sync among themselves, with the rest dialling them.
//!
//! This is only the rules, as functions of what is known about each device.
//! `Peer::dial_listed` keeps the state they read.

use std::collections::BTreeMap;

use quiddity_core::AvailabilityTier;

/// The tier to dial a device as, if it is to be dialled at all: `None` for
/// one below `own`.
///
/// A device that hasn't said which tier it is in is taken to be the highest.
/// That costs one failed attempt at worst, and it means a replica that has only
/// just been told of the device it will join through, and so knows nothing of it,
/// dials it straight away.
pub(crate) fn tier_dialled(
    own: AvailabilityTier,
    theirs: Option<AvailabilityTier>,
) -> Option<AvailabilityTier> {
    let theirs = theirs.unwrap_or(AvailabilityTier::Always);
    (theirs >= own).then_some(theirs)
}

/// Whether a device in `tier` may be dialled now: only once every device in a
/// higher tier, of those being dialled (`tiers`, by device), is unavailable.
/// Unavailable is a dial that failed, since the tiers were last started again;
/// one that is connected, or still being tried, is not.
///
/// Devices in one tier don't hold each other back, so the top tier is always
/// dialled, and a tier of devices that are all unavailable lets the next
/// through.
pub(crate) fn may_dial(
    tier: AvailabilityTier,
    tiers: &BTreeMap<String, AvailabilityTier>,
    unavailable: impl Fn(&str) -> bool,
) -> bool {
    tiers
        .iter()
        .filter(|&(_, &theirs)| theirs > tier)
        .all(|(device, _)| unavailable(device))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;
    use AvailabilityTier::{Always, Battery, Mains, McpServer, Phone};

    fn tier() -> impl Strategy<Value = AvailabilityTier> {
        prop_oneof![
            Just(Phone),
            Just(McpServer),
            Just(Battery),
            Just(Mains),
            Just(Always)
        ]
    }

    /// Up to eight devices with tiers, and which of them are unavailable. Few
    /// tiers and several devices, so that a tier often has more than one.
    fn devices() -> impl Strategy<Value = (BTreeMap<String, AvailabilityTier>, BTreeSet<String>)> {
        prop::collection::vec((tier(), any::<bool>()), 0..8).prop_map(|devices| {
            let mut tiers = BTreeMap::new();
            let mut unavailable = BTreeSet::new();
            for (n, (tier, down)) in devices.into_iter().enumerate() {
                tiers.insert(n.to_string(), tier);
                if down {
                    unavailable.insert(n.to_string());
                }
            }
            (tiers, unavailable)
        })
    }

    /// The rule as it is told: take the tiers from the top, dial every device
    /// in one, and stop descending at the first that has a device that isn't
    /// unavailable.
    fn dialled_by_descending(
        tiers: &BTreeMap<String, AvailabilityTier>,
        unavailable: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let mut levels: Vec<AvailabilityTier> = tiers.values().copied().collect();
        levels.sort_unstable();
        levels.dedup();
        let mut dialled = BTreeSet::new();
        for level in levels.into_iter().rev() {
            let here: Vec<&String> = tiers
                .iter()
                .filter(|&(_, &t)| t == level)
                .map(|(d, _)| d)
                .collect();
            dialled.extend(here.iter().map(|d| (*d).clone()));
            if here.iter().any(|d| !unavailable.contains(*d)) {
                break;
            }
        }
        dialled
    }

    proptest! {
        #[test]
        fn descending_through_the_tiers_dials_what_may_be_dialled(
            (tiers, unavailable) in devices(),
        ) {
            let may: BTreeSet<String> = tiers
                .iter()
                .filter(|&(_, &t)| may_dial(t, &tiers, |d| unavailable.contains(d)))
                .map(|(d, _)| d.clone())
                .collect();
            prop_assert_eq!(may, dialled_by_descending(&tiers, &unavailable));
        }

        #[test]
        fn the_highest_tier_is_always_dialled((tiers, unavailable) in devices()) {
            if let Some(&top) = tiers.values().max() {
                prop_assert!(may_dial(top, &tiers, |d| unavailable.contains(d)));
            }
        }

        /// With nothing reachable the tiers fall through to the last.
        #[test]
        fn every_tier_is_dialled_once_all_are_unavailable((tiers, _) in devices()) {
            for &tier in tiers.values() {
                prop_assert!(may_dial(tier, &tiers, |_| true));
            }
        }

        /// A device being available for a tier below it, or its own, changes
        /// nothing: only the tiers above hold a device back.
        #[test]
        fn only_higher_tiers_hold_a_device_back(
            (tiers, unavailable) in devices(),
            tier in tier(),
        ) {
            let down = |d: &str| unavailable.contains(d);
            let with_lower_up = |d: &str| {
                down(d) || tiers.get(d).is_some_and(|&t| t <= tier)
            };
            prop_assert_eq!(
                may_dial(tier, &tiers, down),
                may_dial(tier, &tiers, with_lower_up)
            );
        }

        #[test]
        fn a_device_is_dialled_if_it_is_unknown_or_at_least_our_own_tier(
            own in tier(),
            theirs in prop::option::of(tier()),
        ) {
            let dialled = tier_dialled(own, theirs);
            prop_assert_eq!(dialled.is_some(), theirs.is_none_or(|t| t >= own));
            if let Some(t) = dialled {
                prop_assert_eq!(Some(t), Some(theirs.unwrap_or(Always)));
            }
        }
    }

    #[test]
    fn an_always_on_node_holds_back_everything_below_it_until_it_is_unavailable() {
        let tiers = BTreeMap::from([
            ("node".to_owned(), Always),
            ("laptop".to_owned(), Mains),
            ("other laptop".to_owned(), Mains),
        ]);
        assert!(may_dial(Always, &tiers, |_| false));
        assert!(!may_dial(Mains, &tiers, |_| false));
        // Two laptops in one tier are both dialled, when the node is unavailable.
        assert!(may_dial(Mains, &tiers, |d| d == "node"));
    }

    #[test]
    fn a_device_that_has_not_said_is_dialled_as_the_highest() {
        assert_eq!(tier_dialled(Phone, None), Some(Always));
        assert_eq!(tier_dialled(Always, None), Some(Always));
        assert_eq!(tier_dialled(Mains, Some(Phone)), None);
        assert_eq!(tier_dialled(Mains, Some(Mains)), Some(Mains));
    }
}

//! The devices holding replicas of a graph, and what each has stored.
//!
//! This is sync metadata rather than content: it lives in its own map in the
//! graph's document, not in any block, so it is left out of what is published
//! ([`Graph::publishable_snapshot`]) and of the Markdown export. Each device
//! writes only its own entry, so entries never conflict.

use jiff::Timestamp;
use loro::{Container, LoroValue, ValueOrContainer};

use crate::{Graph, Result, Version};

pub(crate) const DEVICES: &str = "devices";
/// The devices that have been removed, by ID, apart from the list so that what
/// a removed device writes in its entry doesn't matter.
pub(crate) const REMOVED: &str = "removed_devices";
const STORED: &str = "stored";
const SEEN: &str = "seen";
const NAME: &str = "name";
const TIER: &str = "tier";
const HELD: &str = "held";

/// How reliably a device can be reached, which decides who dials whom: a
/// device dials the highest tier it can find, and only down to its own. The
/// tiers are ordered, so that a higher one compares greater.
///
/// A device's tier is chosen by what it runs (a headless node is always on, a
/// desktop app is on mains) and doesn't follow the battery, for now. Each device writes its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AvailabilityTier {
    /// Asleep much of the time, and not to be dialled: a phone, whether or not
    /// it is charging.
    Phone,
    /// A node that an AI assistant started as its MCP server, over standard
    /// input and output: awake, but only for as long as the assistant's session.
    McpServer,
    /// A laptop or desktop running on its battery.
    Battery,
    /// A laptop or desktop on mains power.
    Mains,
    /// A standalone node, which runs continually.
    Always,
}

impl AvailabilityTier {
    fn name(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::McpServer => "mcp",
            Self::Battery => "battery",
            Self::Mains => "mains",
            Self::Always => "always",
        }
    }

    /// The tier called `name`, if this build knows one: a later build may add
    /// tiers, which an earlier one reads as none recorded.
    fn from_name(name: &str) -> Option<Self> {
        [
            Self::Phone,
            Self::McpServer,
            Self::Battery,
            Self::Mains,
            Self::Always,
        ]
        .into_iter()
        .find(|tier| tier.name() == name)
    }
}

/// A device as it last recorded itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    /// The version the device had durably stored.
    pub stored: Version,
    /// When it recorded that.
    pub seen: Timestamp,
    /// What a person calls it, if anyone has said. The ID says which device
    /// it is; this says which one that is to somebody reading the list.
    pub name: Option<String>,
    /// How available it says it is, if it has said: a device that predates
    /// tiers, or one this build can't read the tier of, has none.
    pub tier: Option<AvailabilityTier>,
    /// The version up to which it says it holds the content of every commit
    /// that has any, or the changes to rebuild it from, if it has said.
    pub held: Option<Version>,
}

impl Graph {
    /// Records that the device `id` has stored this replica as it is now.
    /// The record is an edit, and syncs to other devices like any edit.
    pub fn record_stored(&self, id: &str, now: Timestamp) -> Result<()> {
        self.record_stored_at(id, &self.version(), now)
    }

    /// Records that the device `id` has stored `stored`, which the caller
    /// knows is already durable: other devices act on the record the moment
    /// it reaches them, by dropping history up to it, so it must never run
    /// ahead of what the device has. That is why a save records the version
    /// the file held before it, not the one it is about to write.
    ///
    /// Nothing is written for a device that has been removed.
    pub fn record_stored_at(&self, id: &str, stored: &Version, now: Timestamp) -> Result<()> {
        if self.is_removed(id) {
            return Ok(());
        }
        let entry = self.doc().get_map(DEVICES).ensure_mergeable_map(id)?;
        entry.insert(STORED, stored.encode())?;
        entry.insert(SEEN, now.as_millisecond())?;
        self.commit();
        Ok(())
    }

    /// Records the device `id`, which this replica is about to bring up to
    /// date from `stored`, unless it is already known. Until a newcomer
    /// records itself, this is what stops devices compacting past what it
    /// has: every record this replica made before is included in what the
    /// newcomer receives, and every later one arrives with this one. A device
    /// that has been removed is left out: see [`Graph::admit_device`].
    pub fn vouch_for(&self, id: &str, stored: &Version, now: Timestamp) -> Result<()> {
        self.list(id, stored, now)?;
        self.commit();
        Ok(())
    }

    /// Writes what [`Graph::vouch_for`] records, for the caller to commit.
    fn list(&self, id: &str, stored: &Version, now: Timestamp) -> Result<()> {
        let devices = self.doc().get_map(DEVICES);
        if devices.get(id).is_some() || self.is_removed(id) {
            return Ok(());
        }
        let entry = devices.ensure_mergeable_map(id)?;
        entry.insert(STORED, stored.encode())?;
        entry.insert(SEEN, now.as_millisecond())?;
        Ok(())
    }

    /// Names the listed device `id`, or clears its name if `name` is blank.
    /// Any device may name any other, so unlike a record this can race with
    /// another name: the later edit wins, as with any text. Returns false, and
    /// writes nothing, if the device isn't listed, since an entry with no
    /// record of what it stored would be read as no device at all.
    pub fn name_device(&self, id: &str, name: &str) -> Result<bool> {
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            self.doc().get_map(DEVICES).get(id)
        else {
            return Ok(false);
        };
        let name = name.trim();
        if name.is_empty() {
            entry.delete(NAME)?;
        } else {
            entry.insert(NAME, name)?;
        }
        self.commit();
        Ok(true)
    }

    /// Records that the device `id` is in `tier`, unless it already says so, so
    /// that a device calling this on every save adds nothing to the history.
    /// Returns whether it wrote anything, which is not the case for a device
    /// that hasn't recorded itself yet: it has no entry to say it in, and
    /// makes none, since an entry with no record of what it stored would be read
    /// as no device at all.
    pub fn record_tier(&self, id: &str, tier: AvailabilityTier) -> Result<bool> {
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            self.doc().get_map(DEVICES).get(id)
        else {
            return Ok(false);
        };
        if tier_of(&entry) == Some(tier) {
            return Ok(false);
        }
        entry.insert(TIER, tier.name())?;
        self.commit();
        Ok(true)
    }

    /// Records that the device `id` holds the content of every commit up to
    /// `held` that has any, or, given none, takes back what it said before. A
    /// device says so only once it is true, since others drop what they have on
    /// the strength of it. As [`Graph::record_tier`] does, it writes only what
    /// differs and only for a listed device, and returns whether it wrote.
    pub fn record_held(&self, id: &str, held: Option<&Version>) -> Result<bool> {
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            self.doc().get_map(DEVICES).get(id)
        else {
            return Ok(false);
        };
        if held_of(&entry).as_ref() == held {
            return Ok(false);
        }
        match held {
            Some(held) => entry.insert(HELD, held.encode())?,
            None => entry.delete(HELD)?,
        }
        self.commit();
        Ok(true)
    }

    /// Lists the device `id` because a person said to let it in, even if it was
    /// removed before: it is only this that undoes [`Graph::remove_device`].
    /// Like that, it isn't a step for [`Graph::undo`].
    pub fn admit_device(&self, id: &str, now: Timestamp) -> Result<()> {
        self.commit();
        if self.is_removed(id) {
            self.doc().get_map(REMOVED).delete(id)?;
        }
        self.list(id, &Version::default(), now)?;
        self.commit_apart();
        Ok(())
    }

    /// Whether the device `id` has been removed, and not let in again since.
    #[must_use]
    pub fn is_removed(&self, id: &str) -> bool {
        self.doc().get_map(REMOVED).get(id).is_some()
    }

    /// Takes the device `id` out of the list for good, which also stops it
    /// holding compaction back and, since the list says who may connect, stops
    /// it connecting. Returns whether it was listed.
    ///
    /// A device that is still running goes on recording itself, and one from
    /// before removals were kept would be listed again the next time it saved.
    /// So the removal is recorded too, and stands whatever the device writes,
    /// until somebody lets it in again ([`Graph::admit_device`]). Nor does
    /// [`Graph::undo`] take it back: that is for edits, and somebody undoing
    /// some would let the device in without knowing. It comes back
    /// without its name: the entry is a mergeable map, which Loro
    /// keeps under its key after the key is deleted, so the map is emptied
    /// first, or the name would stay in the document for anyone who knew the
    /// ID to read back (and in what [`Graph::publishable_snapshot`] publishes).
    pub fn remove_device(&self, id: &str) -> Result<bool> {
        let devices = self.doc().get_map(DEVICES);
        let Some(entry) = devices.get(id).filter(|_| !self.is_removed(id)) else {
            return Ok(false);
        };
        self.commit();
        if let ValueOrContainer::Container(Container::Map(entry)) = entry {
            entry.clear()?;
        }
        devices.delete(id)?;
        self.doc().get_map(REMOVED).insert(id, true)?;
        self.commit_apart();
        Ok(true)
    }

    /// Every device that has recorded itself and hasn't been removed, in no
    /// particular order. Entries this build can't read are skipped.
    pub fn devices(&self) -> Vec<Device> {
        let mut devices = Vec::new();
        self.doc().get_map(DEVICES).for_each(|id, entry| {
            let ValueOrContainer::Container(Container::Map(entry)) = entry else {
                return;
            };
            let stored = match entry.get(STORED) {
                Some(ValueOrContainer::Value(LoroValue::Binary(b))) => Version::decode(&b).ok(),
                _ => None,
            };
            let seen = match entry.get(SEEN) {
                Some(ValueOrContainer::Value(LoroValue::I64(ms))) => {
                    Timestamp::from_millisecond(ms).ok()
                }
                _ => None,
            };
            let name = match entry.get(NAME) {
                Some(ValueOrContainer::Value(LoroValue::String(n))) => Some(n.to_string()),
                _ => None,
            };
            if let (Some(stored), Some(seen)) = (stored, seen)
                && !self.is_removed(id)
            {
                devices.push(Device {
                    id: id.to_owned(),
                    stored,
                    seen,
                    name,
                    tier: tier_of(&entry),
                    held: held_of(&entry),
                });
            }
        });
        devices
    }

    /// The version this replica can safely compact at (see
    /// [`Graph::shallow_snapshot`]): what every device still being waited for
    /// has stored. It's only safe once this replica has everything any of them
    /// has stored, since an edit made before its device recorded itself may
    /// have been made on older history; after that, a device's edits are made
    /// on what it recorded. So until then, there is none.
    ///
    /// A device stops being waited for when it is more than `budget` changes
    /// behind: how many it would take to catch up is what holding it back
    /// costs, and needs no clock, so a quiet graph lets nobody go however
    /// long they have been away. If one returns with edits made on history
    /// others have dropped, they can't be applied.
    pub fn compaction_point(&self, budget: u64) -> Option<Version> {
        self.compaction_point_of(self.devices(), budget, None)
    }

    /// [`Graph::compaction_point`] as it will be once the device `id` has
    /// stored `stored`, which it is about to: a save compacts at what the file
    /// will then hold, though it may record only what it held before.
    ///
    /// It also measures how far behind a device is from the horizon `id`
    /// recorded for it (see [`Graph::record_horizon`]) when that is closer
    /// than what the device has stored: a device that has been heard from
    /// through others has caught up with more than it has stored.
    pub fn compaction_point_as(&self, budget: u64, id: &str, stored: &Version) -> Option<Version> {
        let mut devices = self.devices();
        devices.retain(|d| d.id != id);
        devices.push(Device {
            id: id.to_owned(),
            stored: stored.clone(),
            seen: Timestamp::UNIX_EPOCH,
            name: None,
            tier: None,
            held: None,
        });
        self.compaction_point_of(devices, budget, Some(id))
    }

    /// [`Graph::compaction_point`] with how far behind a device is measured as
    /// device `id` would on a save: from the horizon it recorded for each
    /// device when that is closer than what the device has stored. Unlike
    /// [`Graph::compaction_point_as`] it takes `id` at what it has stored,
    /// for a waiter that is not saving, as `gc` is not.
    pub fn compaction_point_by(&self, budget: u64, id: &str) -> Option<Version> {
        self.compaction_point_of(self.devices(), budget, Some(id))
    }

    /// What each device still being waited for has stored, by the same rule as
    /// [`Graph::compaction_point`]: the devices that are not more than `budget`
    /// changes behind, measured as that does from the horizons `by` recorded.
    /// Anything that waits for everyone, as compaction does, waits for these.
    pub fn waited_for(&self, budget: u64, by: &str) -> Vec<Version> {
        self.waited_for_of(self.devices(), budget, Some(by))
    }

    fn waited_for_of(&self, devices: Vec<Device>, budget: u64, by: Option<&str>) -> Vec<Version> {
        let behind = |d: &Device| {
            let stored = self.changes_beyond_version(&d.stored);
            let horizon = by
                .and_then(|by| self.horizon(by, &d.id))
                .and_then(|heads| self.version_of_heads(&heads))
                .map(|version| self.changes_beyond_version(&version));
            horizon.map_or(stored, |horizon| horizon.min(stored))
        };
        devices
            .into_iter()
            .filter(|d| behind(d) <= budget)
            .map(|d| d.stored)
            .collect()
    }

    fn compaction_point_of(
        &self,
        devices: Vec<Device>,
        budget: u64,
        by: Option<&str>,
    ) -> Option<Version> {
        let stored = self.waited_for_of(devices, budget, by);
        let everything = stored.iter().fold(Version::default(), |mut all, v| {
            all.merge(v);
            all
        });
        if !self.version().includes(&everything) {
            return None;
        }
        stored.into_iter().reduce(|a, b| a.meet(&b))
    }
}

fn tier_of(entry: &loro::LoroMap) -> Option<AvailabilityTier> {
    match entry.get(TIER) {
        Some(ValueOrContainer::Value(LoroValue::String(name))) => {
            AvailabilityTier::from_name(&name)
        }
        _ => None,
    }
}

fn held_of(entry: &loro::LoroMap) -> Option<Version> {
    match entry.get(HELD) {
        Some(ValueOrContainer::Value(LoroValue::Binary(b))) => Version::decode(&b).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn records_read_back_and_vouching_defers_to_them() -> Result<()> {
        let graph = Graph::new();
        graph.vouch_for("new", &Version::default(), at("2026-10-01T00:00Z"))?;
        let vouched = graph.version();
        graph.record_stored("me", at("2026-10-02T00:00Z"))?;
        graph.vouch_for("me", &Version::default(), at("2026-10-03T00:00Z"))?;

        let mut devices = graph.devices();
        devices.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(
            devices,
            [
                Device {
                    id: "me".into(),
                    stored: vouched,
                    seen: at("2026-10-02T00:00Z"),
                    name: None,
                    tier: None,
                    held: None,
                },
                Device {
                    id: "new".into(),
                    stored: Version::default(),
                    seen: at("2026-10-01T00:00Z"),
                    name: None,
                    tier: None,
                    held: None,
                },
            ]
        );
        Ok(())
    }

    /// A device vouched for at the version it says it has, before its edits
    /// have arrived, holds compaction back until they do.
    #[test]
    fn compaction_waits_for_everything_stored() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let (a, b) = (Graph::new(), Graph::blank());
        a.record_stored("a", now)?;
        b.import(&a.snapshot()?)?;
        b.create_block(None, None, "only on b")?;
        b.commit();

        a.vouch_for("b", &b.version(), now)?;
        assert_eq!(a.compaction_point(u64::MAX), None);
        a.import(&b.updates_since(&a.version())?)?;
        assert!(a.compaction_point(u64::MAX).is_some());
        Ok(())
    }

    /// Time away doesn't let a device go: only how far behind it falls does,
    /// so a quiet graph waits for a device however long it has been silent.
    #[test]
    fn a_silent_device_keeps_holding_compaction_back() -> Result<()> {
        let graph = Graph::new();
        graph.vouch_for("silent", &Version::default(), at("2026-01-01T00:00Z"))?;
        graph.record_stored_at("me", &graph.version(), at("2026-10-26T00:00Z"))?;
        assert_eq!(graph.compaction_point(u64::MAX), Some(Version::default()));
        Ok(())
    }

    /// A device that is too far behind stops holding compaction back, however
    /// recently it was heard of: the cost of waiting is changes, not time.
    #[test]
    fn a_device_too_far_behind_stops_holding_compaction_back() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let graph = Graph::new();
        let old = graph.version();
        graph.vouch_for("behind", &old, now)?;
        for text in ["one", "two", "three"] {
            graph.create_block(None, None, text)?;
            graph.commit();
        }
        let stored = graph.version();
        graph.record_stored_at("me", &stored, now)?;
        let behind = graph.changes_beyond_version(&old);
        assert!(behind >= 3);
        let waited = graph.waited_for(behind, "me");
        assert_eq!(waited.len(), 2);
        assert!(waited.contains(&old) && waited.contains(&stored));
        assert_eq!(
            graph.waited_for(behind - 1, "me"),
            std::slice::from_ref(&stored)
        );

        assert_eq!(graph.compaction_point(behind), Some(old));
        let point = graph.compaction_point(behind - 1);
        assert_eq!(point, Some(stored), "one change over: it is let go");
        Ok(())
    }

    /// A device whose stored version is far behind is still kept if the
    /// evicting device recorded a horizon for it that is close, and one with
    /// no horizon is measured by what it has stored.
    #[test]
    fn a_recent_horizon_keeps_a_device_that_stored_long_ago() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let graph = Graph::new();
        let old = graph.version();
        graph.vouch_for("behind", &old, now)?;
        for text in ["one", "two", "three"] {
            graph.create_block(None, None, text)?;
            graph.commit();
        }
        let stored = graph.version();
        graph.record_stored_at("me", &stored, now)?;
        let far = graph.changes_beyond_version(&old);
        let point = || graph.compaction_point_as(far - 1, "me", &stored);

        assert_eq!(point(), Some(stored.clone()), "no horizon: as stored");
        graph.record_horizon("me", "behind", &graph.heads_of(&stored))?;
        assert_eq!(point(), Some(old), "its horizon is close: it is kept");
        Ok(())
    }

    /// A waiter that is not saving waits for the devices a save by `id` waits
    /// for, horizons and all.
    #[test]
    fn compaction_measured_by_a_device_without_its_saving() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let graph = Graph::new();
        let old = graph.version();
        graph.vouch_for("behind", &old, now)?;
        for text in ["one", "two", "three"] {
            graph.create_block(None, None, text)?;
            graph.commit();
        }
        let stored = graph.version();
        graph.record_stored_at("me", &stored, now)?;
        let far = graph.changes_beyond_version(&old);

        assert_eq!(
            graph.compaction_point_by(far - 1, "me"),
            Some(stored.clone())
        );
        graph.record_horizon("me", "behind", &graph.heads_of(&stored))?;
        assert_eq!(graph.compaction_point_by(far - 1, "me"), Some(old));
        assert_eq!(graph.compaction_point_by(far - 1, "you"), Some(stored));
        Ok(())
    }

    /// A record says the version it is given, not the one the replica has
    /// reached since.
    #[test]
    fn a_record_says_what_it_is_given() -> Result<()> {
        let graph = Graph::new();
        let stored = graph.version();
        graph.create_block(None, None, "later")?;
        graph.commit();
        graph.record_stored_at("me", &stored, at("2026-10-26T00:00Z"))?;
        assert_eq!(graph.devices()[0].stored, stored);
        Ok(())
    }

    /// Compacting as if a device had stored a version takes that in place of
    /// what it recorded, and leaves the others as they are.
    #[test]
    fn compaction_as_if_a_device_had_stored() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let graph = Graph::new();
        let old = graph.version();
        graph.vouch_for("other", &old, now)?;
        graph.record_stored_at("me", &old, now)?;
        graph.create_block(None, None, "new")?;
        graph.commit();
        let new = graph.version();

        assert_eq!(graph.compaction_point(u64::MAX), Some(old.clone()));
        assert_eq!(
            graph.compaction_point_as(u64::MAX, "me", &new),
            Some(old.clone()),
            "the other device still holds it back"
        );
        graph.record_stored_at("other", &new, now)?;
        assert_eq!(
            graph.compaction_point_as(u64::MAX, "me", &new),
            Some(new.clone())
        );
        assert_eq!(graph.compaction_point(u64::MAX), Some(old));

        // A device that has never recorded counts too, and counts as seen now.
        let fresh = Graph::new();
        let v = fresh.version();
        assert_eq!(fresh.compaction_point_as(u64::MAX, "me", &v), Some(v));
        Ok(())
    }

    /// A name is kept beside the record, survives the device recording itself
    /// again, and goes when it is blanked. Only a listed device can be named.
    #[test]
    fn a_name_outlives_records_and_clears_when_blank() -> Result<()> {
        let graph = Graph::new();
        assert!(!graph.name_device("ghost", "Nobody")?);
        assert!(graph.devices().is_empty(), "naming lists nothing");

        graph.record_stored("me", at("2026-10-02T00:00Z"))?;
        assert!(graph.name_device("me", "  Laptop ")?);
        graph.record_stored("me", at("2026-10-03T00:00Z"))?;
        assert_eq!(graph.devices()[0].name.as_deref(), Some("Laptop"));

        assert!(graph.name_device("me", " ")?);
        assert_eq!(graph.devices()[0].name, None);
        Ok(())
    }

    /// A more available tier compares greater, which is what makes a device
    /// dial the highest first and only down to its own.
    #[test]
    fn tiers_run_from_phone_up_to_always() {
        let tiers = [
            AvailabilityTier::Phone,
            AvailabilityTier::McpServer,
            AvailabilityTier::Battery,
            AvailabilityTier::Mains,
            AvailabilityTier::Always,
        ];
        assert!(tiers.windows(2).all(|pair| pair[0] < pair[1]));
    }

    /// A tier is kept beside the record and survives it being made again.
    /// Writing the one already there adds nothing to the history, so a device
    /// can say it on every save, and one that hasn't recorded itself has
    /// nothing to say it in.
    #[test]
    fn a_tier_is_written_only_when_it_changes() -> Result<()> {
        let graph = Graph::new();
        assert!(!graph.record_tier("me", AvailabilityTier::Mains)?);
        assert!(graph.devices().is_empty(), "a tier doesn't list a device");

        graph.record_stored("me", at("2026-10-02T00:00Z"))?;
        assert_eq!(graph.devices()[0].tier, None);
        for tier in [
            AvailabilityTier::Mains,
            AvailabilityTier::Always,
            AvailabilityTier::Phone,
            AvailabilityTier::McpServer,
            AvailabilityTier::Battery,
        ] {
            assert!(graph.record_tier("me", tier)?);
            let version = graph.version();
            assert!(!graph.record_tier("me", tier)?);
            assert_eq!(graph.version(), version, "nothing new for the same tier");
            graph.record_stored("me", at("2026-10-03T00:00Z"))?;
            assert_eq!(graph.devices()[0].tier, Some(tier));
        }
        Ok(())
    }

    /// What a device holds is kept beside its record, can be taken back, and
    /// adds nothing to the history when it is what the entry already says.
    #[test]
    fn what_a_device_holds_is_written_only_when_it_changes() -> Result<()> {
        let graph = Graph::new();
        let first = graph.version();
        assert!(!graph.record_held("me", Some(&first))?);
        assert!(graph.devices().is_empty(), "it doesn't list a device");

        graph.record_stored("me", at("2026-10-02T00:00Z"))?;
        assert_eq!(graph.devices()[0].held, None);
        let later = graph.version();
        for held in [Some(&first), Some(&later), None] {
            assert!(graph.record_held("me", held)?);
            let version = graph.version();
            assert!(!graph.record_held("me", held)?);
            assert_eq!(graph.version(), version, "nothing new for the same");
            graph.record_stored("me", at("2026-10-03T00:00Z"))?;
            assert_eq!(graph.devices()[0].held.as_ref(), held);
        }
        Ok(())
    }

    /// A tier this build doesn't know, such as one a later build adds, reads as
    /// none recorded rather than hiding the device.
    #[test]
    fn a_tier_that_cant_be_read_is_none() -> Result<()> {
        let graph = Graph::new();
        graph.record_stored("me", at("2026-10-02T00:00Z"))?;
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            graph.doc().get_map(DEVICES).get("me")
        else {
            panic!("the device is listed");
        };
        entry.insert(TIER, "hovercraft")?;
        assert_eq!(graph.devices()[0].tier, None);
        entry.insert(TIER, 3)?;
        assert_eq!(graph.devices()[0].tier, None);
        Ok(())
    }

    /// Removing a device takes its record and name, no longer holds back
    /// compaction, and reaches other replicas like any edit. It stays removed
    /// whatever it goes on to record, until it is let in again, without the name
    /// it had.
    #[test]
    fn removing_a_device_syncs_and_lasts_until_it_is_let_in_again() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let (a, b) = (Graph::new(), Graph::blank());
        a.record_stored("a", now)?;
        a.vouch_for("b", &Version::default(), now)?;
        a.name_device("b", "Phone")?;
        b.import(&a.snapshot()?)?;
        assert_eq!(a.compaction_point(u64::MAX), Some(Version::default()));

        assert!(a.remove_device("b")?);
        assert!(!a.remove_device("b")?, "already gone");
        assert!(
            a.compaction_point(u64::MAX)
                .is_some_and(|v| v != Version::default())
        );
        b.import(&a.updates_since(&b.version())?)?;
        assert_eq!(b.devices().len(), 1);
        assert_eq!(b.devices()[0].id, "a");

        // It saved before it heard, as 0.1.0 does after it has.
        b.doc().get_map(REMOVED).delete("b")?;
        b.record_stored("b", now)?;
        assert_eq!(b.devices().len(), 2);
        b.doc().get_map(REMOVED).insert("b", true)?;
        b.commit();
        a.import(&b.updates_since(&a.version())?)?;
        assert!(a.doc().get_map(DEVICES).get("b").is_some());
        assert_eq!(a.devices().len(), 1, "it is still removed");
        assert!(!a.remove_device("b")?);

        let before = a.version();
        a.record_stored("b", now)?;
        a.vouch_for("b", &Version::default(), now)?;
        assert_eq!(a.version(), before, "nothing is written for it");

        a.admit_device("b", now)?;
        assert!(!a.is_removed("b"));
        let again = a.devices().into_iter().find(|d| d.id == "b").unwrap();
        assert_eq!(again.name, None);
        Ok(())
    }

    /// Undo goes past a device being removed or let in to the edit before it.
    #[test]
    fn undo_leaves_who_may_connect_alone() -> Result<()> {
        let now = at("2026-10-26T00:00Z");
        let graph = Graph::new();
        graph.admit_device("b", now)?;
        let page = graph.create_block(None, None, "P")?;
        graph.commit();
        graph.enable_undo();
        graph.splice_text(page, 1, 0, "!")?;
        graph.remove_device("b")?;
        assert!(graph.undo()?);
        assert_eq!(graph.text(page)?, "P");
        assert!(graph.is_removed("b"));

        graph.splice_text(page, 1, 0, "?")?;
        graph.admit_device("b", now)?;
        assert!(graph.undo()?);
        assert_eq!(graph.text(page)?, "P");
        assert!(!graph.is_removed("b"));
        assert_eq!(graph.devices().len(), 1);
        Ok(())
    }
}

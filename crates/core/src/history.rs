//! The records of a graph's history: its commits.
//!
//! A commit is one device's changes to one block (or one other edit, such as a
//! move), and is a point in history: the graph as that device had it. Commits
//! are sync metadata, kept in their own map in the document and never
//! exported. A record is written once and never changed, and tidying a commit
//! away is a second entry in a set that only grows, so records written and
//! tidied on different devices merge without conflict.
//!
//! Nothing here depends on a clock. A commit's identity is its device's node ID
//! and how many of that node's changes the graph held at the commit, and one
//! commit is before another if the other's [`Version`] has every change it has
//! (and isn't the same version). Wall time is kept to be shown.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use jiff::Timestamp;
use loro::{Container, LoroValue, ValueOrContainer};

use crate::{BlockId, Digest, Graph, NodeId, Result, Version};

pub(crate) const HISTORY: &str = "history";
pub(crate) const FOLDED: &str = "folded";
const START: &str = "start";
const VERSION: &str = "version";
const BLOCK: &str = "block";
const ENTITY: &str = "entity";
const SESSION: &str = "session";
const CONTENT: &str = "content";
const WALL: &str = "wall";

/// Which commit: the node that made it, and how many of that node's changes
/// the graph held at the commit. Unique without a clock, since a node's count
/// only grows. Commits by one node are in order of their counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommitKey {
    pub node: NodeId,
    pub count: u64,
}

impl fmt::Display for CommitKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.node.get(), self.count)
    }
}

impl FromStr for CommitKey {
    type Err = ();

    fn from_str(s: &str) -> std::result::Result<Self, ()> {
        let (node, count) = s.split_once('-').ok_or(())?;
        Ok(Self {
            node: NodeId::new(node.parse().map_err(drop)?),
            count: count.parse().map_err(drop)?,
        })
    }
}

/// Whether a commit starts a session of its device's work. The device decides,
/// by its own monotonic clock, so skew between devices doesn't matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Continues,
    Begins,
}

impl Session {
    fn name(self) -> &'static str {
        match self {
            Self::Continues => "continues",
            Self::Begins => "begins",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::Continues, Self::Begins]
            .into_iter()
            .find(|s| s.name() == name)
    }
}

/// A commit's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub key: CommitKey,
    /// How many of the node's changes the previous commit in its lane held:
    /// this commit's changes are the node's from after that to `key.count`.
    pub since: u64,
    /// What the device had at the commit, including what it had received from
    /// others.
    pub version: Version,
    /// The block the commit touched, if it touched one, and the entity that
    /// block is in. Neither is known for a commit that touched several.
    pub block: Option<BlockId>,
    pub entity: Option<BlockId>,
    pub session: Session,
    /// The hash of the commit's content, once it has one.
    pub content: Option<Digest>,
    /// When the device made it, to be shown and nothing more.
    pub wall: Timestamp,
}

impl Commit {
    /// Whether `other` is before this commit: this has every change `other`
    /// has, and isn't the same version. Two commits where neither is before
    /// the other are a fork.
    #[must_use]
    pub fn is_after(&self, other: &Commit) -> bool {
        self.version != other.version && self.version.includes(&other.version)
    }
}

/// The parents of `of` among `commits`: the newest of those it is after, so
/// that one reached through another isn't a parent. Worked out, not stored, so
/// that dropping a commit from history leaves every other commit's parents
/// what they would have been anyway, whatever order devices tidy in.
#[must_use]
pub fn parents(commits: &[Commit], of: &Commit) -> Vec<CommitKey> {
    let before: Vec<&Commit> = commits.iter().filter(|c| of.is_after(c)).collect();
    let mut parents: Vec<CommitKey> = before
        .iter()
        .filter(|c| !before.iter().any(|d| d.is_after(c)))
        .map(|c| c.key)
        .collect();
    parents.sort_unstable();
    parents
}

impl Graph {
    /// Records `commit`, unless a record with its key is already there, which
    /// is never overwritten: whoever recorded it first is the one devices
    /// agree on. Returns whether it wrote anything.
    pub fn record_commit(&self, commit: &Commit) -> Result<bool> {
        let history = self.doc().get_map(HISTORY);
        let key = commit.key.to_string();
        if history.get(&key).is_some() {
            return Ok(false);
        }
        // Edits not yet committed are the user's, and stay undoable.
        self.commit();
        let entry = history.ensure_mergeable_map(&key)?;
        entry.insert(START, i64::try_from(commit.since).unwrap_or(i64::MAX))?;
        entry.insert(VERSION, commit.version.encode())?;
        if let Some(block) = commit.block {
            entry.insert(BLOCK, block.to_string())?;
        }
        if let Some(entity) = commit.entity {
            entry.insert(ENTITY, entity.to_string())?;
        }
        entry.insert(SESSION, commit.session.name())?;
        if let Some(content) = commit.content {
            entry.insert(CONTENT, content.as_bytes().to_vec())?;
        }
        entry.insert(WALL, commit.wall.as_millisecond())?;
        self.commit_history();
        Ok(true)
    }

    /// Records the hash of a commit's content, which the commit was recorded
    /// without. Written once like the rest of the record: a commit that has
    /// one keeps it, and one that isn't recorded gets none. Every device that
    /// writes a commit's content writes the same hash, since it is a function of
    /// the commit's version, so there is nothing to disagree about. Returns
    /// whether it wrote anything.
    pub fn record_content(&self, key: CommitKey, content: Digest) -> Result<bool> {
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            self.doc().get_map(HISTORY).get(&key.to_string())
        else {
            return Ok(false);
        };
        if entry.get(CONTENT).is_some() {
            return Ok(false);
        }
        self.commit();
        entry.insert(CONTENT, content.as_bytes().to_vec())?;
        self.commit_history();
        Ok(true)
    }

    /// Records the hash of a commit's content in place of `wrong`, which was
    /// found not to be a content at all. It is the one way a record is changed,
    /// and is for whoever can still rebuild the commit: with no content that can
    /// be read, every device has to keep the changes that made it. Nothing is
    /// written if the record no longer says `wrong`. Returns whether it wrote
    /// anything.
    pub fn correct_content(&self, key: CommitKey, wrong: Digest, content: Digest) -> Result<bool> {
        let recorded = self.commits().into_iter().find(|c| c.key == key);
        if recorded.and_then(|c| c.content) != Some(wrong) {
            return Ok(false);
        }
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            self.doc().get_map(HISTORY).get(&key.to_string())
        else {
            return Ok(false);
        };
        self.commit();
        entry.insert(CONTENT, content.as_bytes().to_vec())?;
        self.commit_history();
        Ok(true)
    }

    /// Takes commits out of history. The records stay, with a mark that grows
    /// and never goes, so that a record that reaches a device after another
    /// has tidied it away stays tidied. Returns how many were newly marked.
    pub fn fold_commits(&self, keys: &[CommitKey]) -> Result<usize> {
        let folded = self.doc().get_map(FOLDED);
        let new: BTreeSet<String> = keys
            .iter()
            .map(ToString::to_string)
            .filter(|key| folded.get(key).is_none())
            .collect();
        // Nothing to write is no reason to end the edit in progress.
        if new.is_empty() {
            return Ok(0);
        }
        self.commit();
        for key in &new {
            folded.insert(key, true)?;
        }
        self.commit_history();
        Ok(new.len())
    }

    /// How far history may be compacted if it is not to lose the means of
    /// rebuilding a commit that has no content recorded: `at`, or the meet of
    /// `at` and those commits' versions if that is less. Compacting at the
    /// result keeps every such commit's state rebuildable, since only a version
    /// that includes the point can be once history before it has gone. A commit
    /// that has content has its blob to be read instead, and one folded away is
    /// not in history, so neither holds compaction back.
    #[must_use]
    pub fn compaction_point_keeping_contents(&self, at: &Version) -> Version {
        self.commits()
            .into_iter()
            .filter(|c| c.content.is_none())
            .fold(at.clone(), |point, c| point.meet(&c.version))
    }

    /// The commits still in history, in order of their keys. A record this
    /// build can't read is skipped.
    #[must_use]
    pub fn commits(&self) -> Vec<Commit> {
        let folded = self.doc().get_map(FOLDED);
        let mut commits = Vec::new();
        self.doc().get_map(HISTORY).for_each(|key, entry| {
            let ValueOrContainer::Container(Container::Map(entry)) = entry else {
                return;
            };
            if folded.get(key).is_some() {
                return;
            }
            if let Some(commit) = read_commit(key, &entry) {
                commits.push(commit);
            }
        });
        commits.sort_unstable_by_key(|c| c.key);
        commits
    }
}

fn read_commit(key: &str, entry: &loro::LoroMap) -> Option<Commit> {
    let string = |name: &str| match entry.get(name) {
        Some(ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
        _ => None,
    };
    let version = match entry.get(VERSION) {
        Some(ValueOrContainer::Value(LoroValue::Binary(b))) => Version::decode(&b).ok()?,
        _ => return None,
    };
    let int = |name: &str| match entry.get(name) {
        Some(ValueOrContainer::Value(LoroValue::I64(n))) => Some(n),
        _ => None,
    };
    let content = match entry.get(CONTENT) {
        Some(ValueOrContainer::Value(LoroValue::Binary(b))) => {
            Some(Digest::from_bytes(b.as_slice().try_into().ok()?))
        }
        _ => None,
    };
    Some(Commit {
        key: key.parse().ok()?,
        since: u64::try_from(int(START)?).ok()?,
        version,
        block: string(BLOCK).and_then(|b| b.parse().ok()),
        entity: string(ENTITY).and_then(|b| b.parse().ok()),
        session: Session::from_name(&string(SESSION)?)?,
        content,
        wall: Timestamp::from_millisecond(int(WALL)?).ok()?,
    })
}

impl Graph {
    /// When each entity was first and last touched by a commit that names it,
    /// from the records alone. Unlike the times Loro keeps with its changes,
    /// these survive compaction, and a record tidied away still counts, since
    /// the marks only hide it from history. A commit that touched several
    /// blocks names no entity and counts for none, and a graph recorded
    /// before commits were kept has none.
    #[must_use]
    pub fn commit_dates(&self) -> BTreeMap<BlockId, (Timestamp, Timestamp)> {
        let mut dates: BTreeMap<BlockId, (Timestamp, Timestamp)> = BTreeMap::new();
        self.doc().get_map(HISTORY).for_each(|_, entry| {
            let ValueOrContainer::Container(Container::Map(entry)) = entry else {
                return;
            };
            let entity = match entry.get(ENTITY) {
                Some(ValueOrContainer::Value(LoroValue::String(s))) => s.parse::<BlockId>().ok(),
                _ => None,
            };
            let wall = match entry.get(WALL) {
                Some(ValueOrContainer::Value(LoroValue::I64(n))) => {
                    Timestamp::from_millisecond(n).ok()
                }
                _ => None,
            };
            if let (Some(entity), Some(wall)) = (entity, wall) {
                let range = dates.entry(entity).or_insert((wall, wall));
                range.0 = range.0.min(wall);
                range.1 = range.1.max(wall);
            }
        });
        dates
    }

    /// How many of `node`'s changes the newest record of a commit by it
    /// covers, folded away or not, or 0 if it has none. Commits are cut from
    /// here on.
    #[must_use]
    pub fn recorded_count(&self, node: NodeId) -> u64 {
        let mut count = 0;
        self.doc().get_map(HISTORY).for_each(|key, _| {
            if let Ok(key) = key.parse::<CommitKey>()
                && key.node == node
            {
                count = count.max(key.count);
            }
        });
        count
    }
}

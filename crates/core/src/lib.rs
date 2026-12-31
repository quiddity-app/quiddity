//! Quiddity's graph model.
//!
//! A graph is a single Loro document holding a tree of blocks. Each block has
//! Markdown text, and that text is the source of truth for the block's
//! properties (see [`quiddity_syntax`]). Root blocks are entities, the
//! equivalent of Logseq or Roam pages: an entity's text is its name, and its
//! first child, if it consists only of `key:: value` lines, holds the
//! entity's properties.
//!
//! Everything derived from the text (names, properties, links, backlinks) is
//! computed by an [`Index`], which can always be rebuilt from the graph.

mod asset;
mod audit;
mod check;
mod consistency;
pub mod contact;
mod content;
mod contents;
mod cut;
mod day;
mod devices;
mod effective;
mod entity;
mod entries;
mod error;
pub mod files;
mod graph;
mod graph_id;
mod history;
mod horizon;
mod index;
mod join;
pub mod journal;
mod logseq;
pub mod logseq_files;
mod manifest;
mod merge;
mod node_id;
pub mod outline;
mod publish;
mod query;
mod rebase;
pub mod ref_id;
mod rejoin;
mod rename;
pub mod schema;
mod settings;
pub mod tags;
mod tidy;
mod trash;

pub use asset::{Asset, AssetError, KEY as BLOB_KEY};
pub use audit::{Audit, CommitAudit, EntityAudit, EntityHistory, Event, NodeAudit};
pub use check::{Flag, PropertyAt};
pub use consistency::{Finding, check_consistency};
pub use content::{Chunk, ChunkBlock, Content, Digest};

/// The fewest items a thread is given of a loop run in parallel, so that a
/// small graph isn't slowed by being shared out.
const SPLIT: usize = 64;
pub use contents::{BlockChange, BlockThen, ChangedBlock, Place};
pub use day::{Day, NotADay};
pub use devices::{AvailabilityTier, Device};
pub use effective::Item;
pub use entries::EntryError;
pub use error::{Error, Result};
pub use graph::{Arrived, BlockId, Graph, SCHEMA_VERSION, Scanned, Turns, Version};
pub use history::{Commit, CommitKey, Session, parents};
pub use horizon::Heads;
pub use index::{
    Backlink, EntityInfo, Identity, Index, KeyUse, Mention, ReadCache, Reading, Resolution,
    canonical_value,
};
pub use join::{join_properties_blocks, left_to_merge};
pub use journal::{create_journal, ensure_journal};
pub use merge::merge_duplicates;
pub use publish::{PublishError, page_names};
pub use quiddity_identity::{DeviceId, Error as IdError, GraphId, NodeId};
pub use quiddity_syntax as syntax;
pub use rebase::Rebased;
pub use rejoin::{Changes, Rejoined};
pub use rename::settle_names;
pub use settings::{Home, Settings};
pub use tidy::{Rules, tidy};
pub use trash::{Origin, Trashed};

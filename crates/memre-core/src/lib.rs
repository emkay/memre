//! Core of memre: parsing markdown notes, indexing them, and answering
//! queries. The notes directory is the source of truth; everything here can be
//! rebuilt from it.

pub mod config;
pub mod fsutil;
pub mod note;
pub mod recipe;
pub mod search;
pub mod similarity;
pub mod slug;
pub mod vault;

pub use config::Config;
pub use note::{Frontmatter, Note};
pub use vault::{NoteSummary, SearchHit, TagCount, Vault};

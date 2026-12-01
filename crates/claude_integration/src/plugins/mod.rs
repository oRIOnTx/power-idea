//! Recommended Claude Code plugins: the bundled catalog, what is installed, the project's stack,
//! filtering and the `claude plugin` commands the IDE runs in a terminal tab.

pub mod catalog;
pub mod commands;
pub mod filter;
pub mod stack;
pub mod status;

pub use catalog::{Catalog, Category, Entry, Kind, Source, Tier};
pub use filter::{Query, View};
pub use status::{Snapshot, Status};

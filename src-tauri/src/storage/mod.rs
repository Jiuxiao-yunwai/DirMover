//! Configuration, migration history, and cache persistence.

mod json_store;
mod process_lock;
mod scan_history;

pub use json_store::Storage;
#[cfg(test)]
pub use json_store::StoragePaths;
pub(crate) use json_store::replace_json;
pub use process_lock::ProcessFileLock;

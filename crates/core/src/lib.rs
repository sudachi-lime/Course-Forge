//! The logic shared by the command line and the web UI.
//!
//! Rules such as the attempt-first gate live here, not in the front ends, so
//! that no front end can skip them.

pub mod ai;
pub mod anki;
pub mod config;
pub mod db;
pub mod ingestion;
pub mod notebook;
pub mod pack;
pub mod policy;

// SPDX-License-Identifier: MPL-2.0

//! The `.hkdb` file format: immutable, hierarchical key-value files that
//! are read in place and replaced atomically.
//!
//! The format is described in `hkdb.md` in the spec repo. It is still a
//! proposal, so the layout may change.
//!
//! This crate implements the format and its C API (`hkdb.h`, [`capi`]),
//! which libhkdb exports as a facade over libhkfoundation. The foundation's
//! crates and tools use the Rust API below directly. Everyone else uses the
//! C API, which from Rust means the SDK's `hkdb` crate over `hkdb-sys`.
//!
//! - [`read`] has [`Db`], which reads a file's bytes and never panics on
//!   bad input.
//! - [`write`] has [`Builder`], which holds a file's contents as a tree
//!   that you change and then turn into bytes.
//! - [`file`] loads a file's bytes, read whole or mapped, and has [`File`],
//!   an open file that owns them.
//! - [`disk`] has atomic replacement, the writers' lock and locked updates.

pub mod capi;
pub mod disk;
pub mod file;
mod format;
mod hash;
pub mod read;
pub mod write;

pub use disk::{UpdateError, WriteError, update};
pub use file::{Bytes, File, FileError};
pub use read::{Array, Checksum, Db, Dir, Invalid, OpenError, Value};
pub use write::{BuildError, Builder, Item};

#[cfg(test)]
mod tests;

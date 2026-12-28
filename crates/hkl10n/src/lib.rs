// SPDX-License-Identifier: MPL-2.0

//! libhkl10n: locales, messages and Unicode text, built on ICU4X.
//!
//! The design is described in `localization.md` in the spec repo. It isn't
//! settled yet, and neither is this API.
//!
//! libhkl10n is always a shared library with a C ABI (`hkl10n.h`,
//! [`capi`]), and the Rust API below is private to it. This is the only
//! place in the foundation that uses ICU4X. libbright only carries
//! user-facing text around (`hk_localized`) and leaves rendering it to this
//! library.
//!
//! - [`locale`] has BCP 47 tags, canonicalization, negotiation, and the
//!   formatters that belong to a locale.
//! - [`mf2`] is MessageFormat 2. The parser and formatter are our own,
//!   because ICU4X only parses it so far. They use ICU4X's plural rules and
//!   number formats.
//! - [`text`] has normalization, case mapping and grapheme clusters.
//! - [`data`] finds the locale data: a core that is compiled in, and a
//!   system data file for the rest.
//! - [`strings`] has bundles' string tables and renders `hk_localized`.
//!
//! This is the first part of what version 0 is meant to cover. Still to
//! come are dates and times, lists, relative times, durations, currencies
//! and units, collation, word, sentence and line segmentation, and bidi.

#![allow(clippy::missing_safety_doc)]

pub mod capi;
pub mod data;
pub mod locale;
pub mod mf2;
pub mod provider;
pub mod strings;
pub mod text;

#[cfg(test)]
mod tests;

/// The ABI version. It is also part of the data file's name.
pub const ABI_VERSION: u32 = 0;

/// Whether the process runs with raised privileges (setuid and the like),
/// in which case environment variables aren't trusted.
#[cfg(target_os = "linux")]
fn secure_execution() -> bool {
    // SAFETY: getauxval has no preconditions.
    unsafe { libc::getauxval(libc::AT_SECURE) != 0 }
}

/// Whether the process runs with raised privileges (setuid and the like),
/// in which case environment variables aren't trusted.
#[cfg(target_vendor = "apple")]
fn secure_execution() -> bool {
    unsafe extern "C" {
        fn issetugid() -> core::ffi::c_int;
    }
    // SAFETY: issetugid has no preconditions.
    unsafe { issetugid() != 0 }
}

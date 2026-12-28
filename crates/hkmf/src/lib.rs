// SPDX-License-Identifier: MPL-2.0

//! A reader for the compiled manifest format (`.hkmf`), a binary form of
//! XML. The format isn't settled yet and may change.
//!
//! Manifests are authored as XML, restricted to the core of the language:
//! elements, attributes, namespaces and simple text content. They are then
//! compiled into this binary form, which is what ships, either embedded in
//! an image or at the root of a bundle. Reading it needs no XML parser.
//!
//! The encoding is generic. It records the document and not a particular
//! vocabulary, so a reader sees every element and attribute, including
//! those of vocabularies it doesn't know. A compiled manifest can be turned
//! back into XML, losing only comments and formatting.
//!
//! This crate has the reader and its C API (`hkmf.h`, [`capi`]), which
//! libhkmf exports as a facade over libhkfoundation. The foundation's
//! crates use the Rust API below directly. Everyone else uses the C API,
//! which from Rust means the SDK's `hkmf` crate over `hkmf-sys`. Writing
//! lives in the SDK's `hkmf-write`: the document model, the encoder and the
//! decompiler back to XML. It checks what it writes against the fixture
//! that this crate's tests read.
//!
//! # Layout
//!
//! All integers are little-endian `u32` unless stated otherwise, and every
//! table is 4-byte aligned.
//!
//! ```text
//! offset size
//!      0    8  magic "HKMF\r\n\x1a\n"
//!      8    2  format version, u16 (1)
//!     10    2  flags, u16 (0)
//!     12    4  total length, a multiple of 4
//!     16    8  checksum: FNV-1a 64 of every byte after the header's first 24
//!     24    4  string count       S
//!     28    4  namespace count    N
//!     32    4  element count      E (at least 1: element 0 is the root)
//!     36    4  attribute count    A
//!     40    4  string data length D
//!     44       string offsets (S + 1) × u32, into the string data: string i
//!                is bytes [offset i, offset i + 1), UTF-8
//!              namespaces N × 8:  URI, prefix (strings)
//!              elements   E × 24: namespace (index, or NONE), local name,
//!                                 text (string, or NONE), first attribute,
//!                                 attribute count, descendant count
//!              attributes A × 12: namespace (index, or NONE), local name,
//!                                 value (string)
//!              string data D bytes, then zero padding to a multiple of 4
//! ```
//!
//! `NONE` is `u32::MAX`. Elements are stored in document order (preorder).
//! An element's first child, if it has one, comes right after it, and its
//! next sibling comes after its last descendant, so a reader can skip any
//! subtree in one step. In the attribute table, each element's attributes
//! follow the previous element's.
//!
//! # Rules
//!
//! Every manifest obeys these rules. [`Manifest::parse`] checks them, and
//! so does the SDK's writer before it writes.
//!
//! - An element has children or text, never both.
//! - Names are XML names without a colon. They are made of letters, digits,
//!   `_`, `-` and `.`, and don't start with a digit, `-` or `.`. Prefixes
//!   are names too, or empty for the default namespace, and none starts
//!   with `xml`.
//! - Namespaces have unique, non-empty URIs and unique prefixes, and are
//!   not the reserved `xml` or `xmlns` namespaces. An attribute without a
//!   namespace isn't called `xmlns`.
//! - An element has no two attributes with the same namespace and name.
//! - Text holds only characters XML allows, so no control characters other
//!   than tab, line feed and carriage return.
//! - A manifest is at most [`MAX_LENGTH`] bytes, nests elements at most
//!   [`MAX_DEPTH`] deep, and has at most [`MAX_ATTRIBUTES`] attributes on
//!   an element.
//!
//! Which namespaces a reader must understand, and what it does with the
//! rest, is up to each vocabulary. The format doesn't say.

pub mod capi;
mod read;

pub use read::{AttributeView, Children, ElementView, Manifest};

/// Reads the manifest in the file at `path`. It reads at most
/// [`MAX_LENGTH`] bytes, since no manifest is longer and anything after a
/// manifest is ignored.
pub fn read_file(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_LENGTH as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;

/// The first eight bytes of every manifest.
pub const MAGIC: [u8; 8] = *b"HKMF\r\n\x1a\n";
/// The format version this library reads.
pub const FORMAT_VERSION: u16 = 1;
/// The largest manifest accepted, in bytes.
pub const MAX_LENGTH: usize = 16 << 20;
/// The deepest nesting of elements accepted (the root is depth 1).
pub const MAX_DEPTH: usize = 64;
/// The most attributes accepted on one element.
pub const MAX_ATTRIBUTES: usize = 256;

pub(crate) const HEADER_LEN: usize = 44;
pub(crate) const NAMESPACE_LEN: usize = 8;
pub(crate) const ELEMENT_LEN: usize = 24;
pub(crate) const ATTRIBUTE_LEN: usize = 12;
pub(crate) const NONE: u32 = u32::MAX;

/// The namespace the `xml` prefix is bound to.
pub(crate) const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
/// The namespace of namespace declarations.
pub(crate) const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

/// Why bytes aren't a valid manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The bytes don't start with [`MAGIC`].
    BadMagic,
    /// A format version this crate doesn't read.
    UnsupportedVersion(u16),
    /// Flags this crate doesn't know.
    UnsupportedFlags(u16),
    /// The bytes end before the manifest does.
    Truncated,
    /// The total length or the table sizes are inconsistent, or the padding
    /// isn't zero.
    BadLength,
    /// Larger than [`MAX_LENGTH`], or a count doesn't fit the format.
    TooLarge,
    /// The checksum doesn't match.
    BadChecksum,
    /// The string table is malformed, or a string isn't valid UTF-8 or holds
    /// a character XML doesn't allow.
    BadString,
    /// An index points outside its table.
    BadIndex,
    /// The elements don't form one tree, or the attributes aren't stored in
    /// element order.
    BadStructure,
    /// No root element.
    NoRoot,
    /// Elements nested deeper than [`MAX_DEPTH`].
    TooDeep,
    /// An element with more than [`MAX_ATTRIBUTES`] attributes.
    TooManyAttributes,
    /// An element with both children and text.
    MixedContent,
    /// An invalid element, attribute or prefix name.
    BadName(String),
    /// An empty, reserved or repeated namespace URI, or a repeated prefix.
    BadNamespace(String),
    /// Two attributes with the same namespace and name on one element.
    DuplicateAttribute(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::BadMagic => write!(f, "not a manifest (bad magic)"),
            Error::UnsupportedVersion(v) => write!(f, "unsupported manifest format version {v}"),
            Error::UnsupportedFlags(v) => write!(f, "unsupported manifest flags {v:#x}"),
            Error::Truncated => write!(f, "manifest is truncated"),
            Error::BadLength => write!(f, "manifest lengths are inconsistent"),
            Error::TooLarge => write!(f, "manifest is too large"),
            Error::BadChecksum => write!(f, "manifest checksum mismatch"),
            Error::BadString => write!(f, "manifest string table is malformed"),
            Error::BadIndex => write!(f, "manifest index out of range"),
            Error::BadStructure => write!(f, "manifest elements don't form one tree"),
            Error::NoRoot => write!(f, "manifest has no root element"),
            Error::TooDeep => write!(f, "manifest elements nest deeper than {MAX_DEPTH}"),
            Error::TooManyAttributes => {
                write!(f, "an element has more than {MAX_ATTRIBUTES} attributes")
            }
            Error::MixedContent => write!(f, "an element has both children and text"),
            Error::BadName(n) => write!(f, "invalid name {n:?}"),
            Error::BadNamespace(n) => write!(f, "invalid namespace {n:?}"),
            Error::DuplicateAttribute(n) => write!(f, "duplicate attribute {n:?}"),
        }
    }
}

impl std::error::Error for Error {}

/// FNV-1a, 64 bits.
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Whether `name` is a name the format allows: an XML name without a colon,
/// restricted to letters, digits, `_`, `-` and `.`.
pub(crate) fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Whether `prefix` can be a namespace's prefix. It has to be empty, for
/// the default namespace, or a name that doesn't start with `xml` in any
/// letter case, which XML Namespaces reserves.
pub(crate) fn is_prefix(prefix: &str) -> bool {
    prefix.is_empty()
        || (is_name(prefix)
            && !prefix
                .get(..3)
                .is_some_and(|p| p.eq_ignore_ascii_case("xml")))
}

/// Whether every character of `text` is one XML allows.
pub(crate) fn is_xml_text(text: &str) -> bool {
    text.chars().all(|c| {
        matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{FFFE}' && c != '\u{FFFF}')
    })
}

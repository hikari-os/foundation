// SPDX-License-Identifier: MPL-2.0

//! The fixed parts of the file layout: the header's constants, the value
//! kinds, the limits, and what makes a path valid.

/// The header's magic bytes.
pub const MAGIC: [u8; 4] = *b"HKDB";
/// The major version this crate reads and writes.
pub const MAJOR: u16 = 0;
/// The minor version this crate writes.
pub const MINOR: u16 = 0;
/// Layout 0: the immutable layout.
pub const LAYOUT_IMMUTABLE: u32 = 0;
/// The header's size in bytes.
pub const HEADER_SIZE: usize = 64;
/// The checksum field's offset in the header.
pub const CHECKSUM_OFFSET: usize = 12;
/// The root entry's `parent`.
pub const NO_PARENT: u32 = 0xFFFF_FFFF;

/// The kinds of value a file can hold. Where `hk_value` has the same kind,
/// the number is the same.
pub mod kind {
    pub const DIRECTORY: u32 = 0;
    pub const BOOL: u32 = 1;
    pub const I64: u32 = 2;
    pub const U64: u32 = 3;
    pub const F64: u32 = 4;
    pub const STRING: u32 = 5;
    pub const BYTES: u32 = 6;
    pub const DURATION: u32 = 7;
    pub const INSTANT: u32 = 8;
    pub const ARRAY: u32 = 9;
    #[allow(dead_code, reason = "reserved: nothing writes or reads tables yet")]
    pub const TABLE: u32 = 10;
}

/// The most components a path may have. Writers reject deeper paths;
/// readers that walk a whole file may treat deeper ones as invalid.
pub const MAX_DEPTH: usize = 256;
/// How deep arrays may nest in arrays, with the same rules.
pub const MAX_NESTING: usize = 32;

/// Whether `path` is a valid key. A key is `/` alone, or a `/` followed by
/// components separated by `/`. A component can't be empty, `.` or `..`,
/// and can't contain a NUL. There can be at most [`MAX_DEPTH`] of them.
pub fn is_valid_path(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let mut count = 0;
    for component in rest.split('/') {
        count += 1;
        if !is_valid_component(component) || count > MAX_DEPTH {
            return false;
        }
    }
    true
}

/// Whether `name` is a valid path component.
pub fn is_valid_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

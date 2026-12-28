// SPDX-License-Identifier: MPL-2.0

//! `hk_value`: a data value, as stored in error fields and localized string
//! arguments.
//!
//! Values are plain data, so every kind can cross a process boundary. Like
//! `hk_error`, this isn't settled yet and may change.

/// The kinds of a value (`Value::kind`).
pub mod kind {
    /// No value: what a lookup of a missing key writes.
    pub const NONE: u32 = 0;
    /// `data.boolean`, 0 or 1.
    pub const BOOL: u32 = 1;
    /// `data.i64`.
    pub const I64: u32 = 2;
    /// `data.u64`.
    pub const U64: u32 = 3;
    /// `data.f64`.
    pub const F64: u32 = 4;
    /// `data.handle`, an `hk_string`.
    pub const STRING: u32 = 5;
    /// `data.handle`, an `hk_bytes`.
    pub const BYTES: u32 = 6;
    /// `data.handle`, the bytes of an `hk_path` (whose layout is one handle).
    pub const PATH: u32 = 7;
    /// `data.span`, an `hk_duration`.
    pub const DURATION: u32 = 8;
    /// `data.span`, an `hk_instant`.
    pub const INSTANT: u32 = 9;
    /// `data.localized`, an `hk_localized*`.
    pub const LOCALIZED: u32 = 10;
}

/// Seconds and nanoseconds, the layout of `hk_duration` and `hk_instant`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub secs: i64,
    pub nanos: u32,
}

/// A value's data. Which member is valid depends on the kind (`kind::*`).
#[repr(C)]
#[derive(Clone, Copy)]
pub union ValueData {
    /// A C `bool`, read as a byte so no bit pattern is undefined.
    pub boolean: u8,
    pub i64: i64,
    pub u64: u64,
    pub f64: f64,
    pub handle: crate::abi::HkString,
    pub span: Span,
    pub localized: *mut crate::abi::HkLocalized,
}

/// A value (`hk_value` in `hkrt/value.h`). The layout is part of the ABI,
/// and is 24 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Value {
    pub kind: u32,
    pub data: ValueData,
}

impl Value {
    pub const NONE: Value = Value {
        kind: kind::NONE,
        data: ValueData { u64: 0 },
    };
}

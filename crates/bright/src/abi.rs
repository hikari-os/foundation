// SPDX-License-Identifier: MPL-2.0

//! The C ABI's types as Rust layouts, matching what `include/hkrt/*.h`
//! declares. Layouts and constants only, no logic.
//!
//! This used to be the `hkrt-abi` crate. It was folded into libbright, its
//! only user. Language support libraries bind the C headers instead.

pub mod buffer;
pub mod error;
pub mod localized;
pub mod object;
pub mod recoverable;
pub mod string;
pub mod type_id;
pub mod value;

// The allow can go once both modules have content.
pub use buffer::{BufferHeader, BufferHeaderPrefix, HkBuffer};
pub use error::HkError;
pub use localized::HkLocalized;
#[allow(unused_imports)]
pub use object::*;
pub use recoverable::HkRecoverableError;
#[allow(unused_imports)]
pub use string::*;
pub use type_id::{type_id_of, uuid_v5};
pub use value::Value;

/// A 128-bit type ID, the UUID that identifies an interface or other type in
/// the ABI. The default is all zeros (the nil UUID), which is no type's ID.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct TypeId {
    pub bytes: [u8; 16],
}

/// The status every ABI method returns.
///
/// `0` is success, a positive value is a 1-based index into the method's
/// effective error set, and a negative value is a runtime-defined error.
pub type Status = i32;

/// The status codes the runtime defines itself.
pub mod status {
    use super::Status;

    pub const OK: Status = 0;
    pub const CANCELLED: Status = -1;
    pub const UNEXPECTED: Status = -2;
    pub const DISCONNECTED: Status = -3;
    pub const INVALID_DATA: Status = -4;
    pub const INVALID_STATE: Status = -5;
}

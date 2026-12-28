// SPDX-License-Identifier: MPL-2.0

//! `hk_error`: the runtime's error primitive.
//!
//! An error is a domain (a string naming a code space) and a code within
//! that domain. It can also carry hint flags, developer and user-facing
//! text, a bag of data fields and a cause. All of that is plain data, so a
//! whole error can cross a process boundary.
//!
//! Errors are opaque and reference counted. Only libbright creates, reads
//! and frees them, so reading an error never runs anyone else's code. An
//! error may be changed only while there is a single reference to it. The
//! `hk_error_with_*` functions make a copy when there are more.
//!
//! Only the runtime implements the error interface. A custom error class
//! composes an `Error` (`hk_error_compose`) instead, and so does
//! [`RecoverableError`](crate::abi::recoverable), which adds recovery actions.
//!
//! This design is newer than the ABI specification, which still describes
//! the `IError` interface it replaces. It isn't settled yet and may change.

use crate::abi::{HkLocalized, HkString, IObjectVtbl, Status, TypeId, Value};

/// An error. It is opaque, so use the runtime's `hk_error_*` functions to
/// work with one.
///
/// An error is also an object (toll-free bridged). An `*mut HkError` is an
/// `*mut IObject` whose vtable is [`ErrorVtbl`], and it answers `query` for
/// [`ERROR_INTERFACE_ID`].
#[repr(C)]
pub struct HkError {
    _private: [u8; 0],
}

/// Hint: the user cancelled, so there is nothing to present.
pub const ERROR_CANCELLED: u32 = 1 << 0;
/// Hint: retrying later may work.
pub const ERROR_TRANSIENT: u32 = 1 << 1;
/// Hint: a programmer error. Report it rather than present it to the user.
pub const ERROR_BUG: u32 = 1 << 2;

/// The kinds of text an error can carry, as passed to `hk_error_text`.
///
/// A text is either literal (read with `hk_error_text`) or localized (read
/// with `hk_error_localized_text`). Only the user-facing kinds can be
/// localized. When an error has no user-facing text of some kind, whoever
/// presents it looks one up in the domain's string table by domain and
/// code. That lookup is the Foundation library's job, not libbright's.
pub mod text {
    /// For developers and logs; never localized.
    pub const MESSAGE: u32 = 0;
    /// User-facing: what failed.
    pub const DESCRIPTION: u32 = 1;
    /// User-facing: why.
    pub const REASON: u32 = 2;
    /// User-facing: what the user can do.
    pub const SUGGESTION: u32 = 3;
    /// Where to read more: a `hikari-help:` URI.
    pub const HELP: u32 = 4;
}

/// The error domains the runtime itself reports.
///
/// Their codes are in the modules below. Where a code's documentation names
/// fields, those are keys in the error's field bag. For now all of this is
/// declared by hand. It will move to the `Hikari.Foundation` library's IDL,
/// which will declare them as `errors` domains.
pub mod domain {
    /// Problems with the call itself rather than with what it was asked to
    /// do.
    pub const RUNTIME: &str = "Hikari.Runtime";
    /// Finding and loading classes (`hk_get_factory`).
    pub const ACTIVATION: &str = "Hikari.Activation";
    /// General conditions any library may report, so presenters and callers
    /// can recognise them without knowing the library.
    pub const FOUNDATION: &str = "Hikari.Foundation";
}

/// Codes of [`domain::RUNTIME`].
pub mod runtime {
    /// The operation was cancelled (also carries `ERROR_CANCELLED`).
    pub const CANCELLED: i32 = 1;
    /// Something that shouldn't happen did; a bug somewhere.
    pub const UNEXPECTED: i32 = 2;
    /// The object's process or connection is gone.
    pub const DISCONNECTED: i32 = 3;
    /// An argument or a received value violated the ABI's rules.
    pub const INVALID_DATA: i32 = 4;
    /// The object can't do this now (closed, not started, ...).
    pub const INVALID_STATE: i32 = 5;
    /// The callee returned a result that violates the ABI's rules.
    pub const INVALID_RESULT: i32 = 6;
    /// The callee panicked, or threw where it mustn't. The call is lost.
    pub const PANICKED: i32 = 7;
    /// An error from outside the component model, such as an OS error code
    /// or another library's error. Fields `code` (i64) and `facility`
    /// (string).
    pub const FOREIGN: i32 = 8;
}

/// Codes of [`domain::ACTIVATION`]. Every one has the field `class`
/// (string), and `abi_version` (u64) where it applies.
pub mod activation {
    /// No scope has the class at any ABI version, or the library a scope
    /// names doesn't provide it.
    pub const NOT_FOUND: i32 = 1;
    /// The class is registered, but not at the requested ABI version.
    pub const ABI_VERSION_NOT_FOUND: i32 = 2;
    /// The registered library couldn't be loaded. Field `library` (path).
    pub const LOAD_FAILED: i32 = 3;
    /// The registered image has no `hk_component_get_factory`. Field
    /// `library` (path).
    pub const NOT_A_LIBRARY: i32 = 4;
    /// The library's entry point failed or returned no factory. Its error,
    /// if it gave one, is the cause. Field `library` (path).
    pub const FACTORY_FAILED: i32 = 5;
}

/// Codes of [`domain::FOUNDATION`].
pub mod foundation {
    /// Field `argument` (string) says which argument.
    pub const INVALID_ARGUMENT: i32 = 1;
    pub const NOT_FOUND: i32 = 2;
    pub const ALREADY_EXISTS: i32 = 3;
    pub const PERMISSION_DENIED: i32 = 4;
    pub const TIMEOUT: i32 = 5;
    pub const UNSUPPORTED: i32 = 6;
    pub const OUT_OF_RANGE: i32 = 7;
    /// The object was closed (`IClosable`), and using it afterwards fails
    /// with this.
    pub const CLOSED: i32 = 8;
}

/// The class of every `hk_error`, as `class_name` reports it.
pub const ERROR_CLASS_NAME: &str = "Hikari.Foundation.Error";

/// The error interface's type ID. It is pinned by hand because libbright
/// implements the interface without metadata. The IDL declares it with
/// `[uuid("02cad098-02e2-4069-a704-99065a6876ee")]`. The interface's IDL
/// name isn't settled yet.
pub const ERROR_INTERFACE_ID: TypeId = TypeId {
    bytes: [
        0x02, 0xca, 0xd0, 0x98, 0x02, 0xe2, 0x40, 0x69, 0xa7, 0x04, 0x99, 0x06, 0x5a, 0x68, 0x76,
        0xee,
    ],
};

/// A `[noerror]` interface method. It has the shape of an ordinary method
/// without the trailing error parameter: it returns a status and writes its
/// results through out-parameters.
///
/// The methods declared with this in the vtables here fail only with
/// `INVALID_DATA`, for an index past the end. Their results are owned by
/// the caller: strings are duplicated, and objects and values are retained.
pub type Method<F> = F;

/// The error interface's vtable. `IObject`'s slots come first, then
/// wrappers around the `hk_error_*` readers.
#[repr(C)]
pub struct ErrorVtbl {
    pub base: IObjectVtbl,
    pub domain: Method<unsafe extern "C" fn(*mut HkError, *mut HkString) -> Status>,
    pub code: Method<unsafe extern "C" fn(*mut HkError, *mut i32) -> Status>,
    pub flags: Method<unsafe extern "C" fn(*mut HkError, *mut u32) -> Status>,
    /// The text of the given kind if it is literal, otherwise null.
    pub text: Method<unsafe extern "C" fn(*mut HkError, u32, *mut HkString) -> Status>,
    /// The text of the given kind if it is localized, otherwise null.
    pub localized_text:
        Method<unsafe extern "C" fn(*mut HkError, u32, *mut *mut HkLocalized) -> Status>,
    /// The field with the given key, or a `NONE` value if there isn't one.
    pub field: Method<unsafe extern "C" fn(*mut HkError, HkString, *mut Value) -> Status>,
    pub field_count: Method<unsafe extern "C" fn(*mut HkError, *mut u32) -> Status>,
    pub field_at:
        Method<unsafe extern "C" fn(*mut HkError, u32, *mut HkString, *mut Value) -> Status>,
    pub cause: Method<unsafe extern "C" fn(*mut HkError, *mut *mut HkError) -> Status>,
    pub portable: Method<unsafe extern "C" fn(*mut HkError, *mut *mut HkError) -> Status>,
}

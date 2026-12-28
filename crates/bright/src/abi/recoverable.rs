// SPDX-License-Identifier: MPL-2.0

//! `RecoverableError`: an error offering recovery actions.
//!
//! This is a runtime class that composes `Error` (`hk_error`). It has the
//! error's data plus a list of recovery actions, each of which is a name
//! (a button title, as an `hk_localized`) and an action object.
//!
//! A recoverable error stays in its process. When one crosses a process
//! boundary, only the inner error's data goes. The class is runtime-managed,
//! so its `IObject` slots are the runtime's, and custom classes may compose
//! it in turn.
//!
//! This isn't settled yet and may change.

use crate::abi::error::{HkError, Method};
use crate::abi::{HkLocalized, IObject, IObjectVtbl, Status, TypeId};

/// A recoverable error. It is an `*mut IObject` that answers `query` for
/// [`RECOVERABLE_ERROR_INTERFACE_ID`] and for the error interface. It is
/// opaque, so use the runtime's `hk_recoverable_error_*` functions.
#[repr(C)]
pub struct HkRecoverableError {
    _private: [u8; 0],
}

/// Its class, as `class_name` reports it.
pub const RECOVERABLE_ERROR_CLASS_NAME: &str = "Hikari.Foundation.RecoverableError";

/// Its interface's type ID, pinned by hand
/// (`[uuid("6b0e8a52-3f5d-4c87-9a1e-d4c2b7f05e93")]`).
pub const RECOVERABLE_ERROR_INTERFACE_ID: TypeId = TypeId {
    bytes: [
        0x6b, 0x0e, 0x8a, 0x52, 0x3f, 0x5d, 0x4c, 0x87, 0x9a, 0x1e, 0xd4, 0xc2, 0xb7, 0xf0, 0x5e,
        0x93,
    ],
};

/// Its interface's vtable. `IObject`'s slots (the runtime's) come first,
/// then `[noerror]` wrappers. Those return owned results, and
/// `INVALID_DATA` for an index past the end.
#[repr(C)]
pub struct RecoverableErrorVtbl {
    pub base: IObjectVtbl,
    /// The error it composes.
    pub error: Method<unsafe extern "C" fn(*mut HkRecoverableError, *mut *mut HkError) -> Status>,
    pub action_count: Method<unsafe extern "C" fn(*mut HkRecoverableError, *mut u32) -> Status>,
    pub action_name:
        Method<unsafe extern "C" fn(*mut HkRecoverableError, u32, *mut *mut HkLocalized) -> Status>,
    pub action:
        Method<unsafe extern "C" fn(*mut HkRecoverableError, u32, *mut *mut IObject) -> Status>,
}

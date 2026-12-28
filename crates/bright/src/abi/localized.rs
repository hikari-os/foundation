// SPDX-License-Identifier: MPL-2.0

//! `hk_localized`: user-facing text.
//!
//! A localized string is one of two things. It can be a key in a bundle's
//! string table, together with arguments and a default in the development
//! language. Whoever presents the string renders it at that point, through
//! the framework registry rather than libbright. Or it can be verbatim
//! text, which is shown as it is.
//!
//! Like an error, a localized string is opaque, reference counted and plain
//! data, and it may be changed only while there is a single reference to
//! it. Also like `hk_error`, this isn't settled yet and may change.

use crate::abi::error::Method;
use crate::abi::{HkString, IObjectVtbl, Status, TypeId, Value};

/// A localized string. It is opaque, so use the runtime's `hk_localized_*`
/// functions to work with one.
///
/// It is also an object (toll-free bridged). An `*mut HkLocalized` is an
/// `*mut IObject` whose vtable is [`LocalizedVtbl`], and it answers `query`
/// for [`LOCALIZED_INTERFACE_ID`].
#[repr(C)]
pub struct HkLocalized {
    _private: [u8; 0],
}

/// How deeply localized strings may nest as each other's arguments.
pub const LOCALIZED_MAX_DEPTH: u32 = 16;

// A keyed string names its bundle with a URI, which the framework registry
// resolves. libbright checks only that it is a URI. The registry knows
// these forms:
//
// - `hikari-bundle:main` is the process's main (application) bundle, and
//   never needs a registry lookup. Framework code that uses it still gets
//   the app's bundle, which is why generated code uses `namespace` instead.
//   An extension's main bundle is its own. A process without a main bundle
//   has none, and the string's default is shown.
// - `hikari-bundle:namespace/<namespace>` is the bundle of the library that
//   owns a namespace (or a type in it), as for an error domain. Generated
//   code uses this form, because a library can't know whether it ships as a
//   framework or inside an app.
// - `hikari-bundle:id/<bundle id>` is a framework, or another app.
// - `file:///.../Foo.app` is one exact copy of a bundle. It is mostly
//   written by the runtime for IPC rather than by code. Bundles move, so
//   resolving it can fail, and the string's default covers that case.
//
// `main` and `namespace` are relative to the process that made the string.
// When a string leaves that process, the sending runtime rewrites them into
// the `file:` URI of the bundle they meant. The receiver then resolves it
// against the very copy it came from, even when several are installed,
// without needing any context.

/// The class of every `hk_localized`, as `class_name` reports it.
pub const LOCALIZED_CLASS_NAME: &str = "Hikari.Foundation.LocalizedString";

/// The localized string interface's type ID, pinned by hand. Its IDL
/// declares it with `[uuid("b3b8d9f4-96f7-48b3-bbe2-84b7ff6a7ad6")]`.
pub const LOCALIZED_INTERFACE_ID: TypeId = TypeId {
    bytes: [
        0xb3, 0xb8, 0xd9, 0xf4, 0x96, 0xf7, 0x48, 0xb3, 0xbb, 0xe2, 0x84, 0xb7, 0xff, 0x6a, 0x7a,
        0xd6,
    ],
};

/// The localized string interface's vtable. `IObject`'s slots come first,
/// then wrappers around the `hk_localized_*` readers. Those are `[noerror]`
/// methods, like the ones in [`ErrorVtbl`](crate::abi::error::ErrorVtbl).
#[repr(C)]
pub struct LocalizedVtbl {
    pub base: IObjectVtbl,
    pub is_verbatim: Method<unsafe extern "C" fn(*mut HkLocalized, *mut bool) -> Status>,
    pub bundle: Method<unsafe extern "C" fn(*mut HkLocalized, *mut HkString) -> Status>,
    pub key: Method<unsafe extern "C" fn(*mut HkLocalized, *mut HkString) -> Status>,
    pub default: Method<unsafe extern "C" fn(*mut HkLocalized, *mut HkString) -> Status>,
    /// The argument with the given key, or a `NONE` value if there isn't
    /// one.
    pub argument: Method<unsafe extern "C" fn(*mut HkLocalized, HkString, *mut Value) -> Status>,
    pub argument_count: Method<unsafe extern "C" fn(*mut HkLocalized, *mut u32) -> Status>,
    pub argument_at:
        Method<unsafe extern "C" fn(*mut HkLocalized, u32, *mut HkString, *mut Value) -> Status>,
}

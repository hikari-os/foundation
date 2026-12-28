// SPDX-License-Identifier: MPL-2.0

//! The C API declared in `hkmf.h`.
//!
//! The names and status codes aren't settled yet and there is no symbol
//! versioning for now. The rule is that an exported function never changes
//! its meaning or signature. A function that has to change gets a new name.
//!
//! An `hkmf` is an open manifest. It is immutable, so any number of threads
//! can use it at once. Strings borrow from it and stay valid until
//! `hkmf_close`.

use core::ffi::{c_char, c_void};

use crate::{ElementView, Error, MAX_LENGTH, Manifest};

pub const HKMF_OK: i32 = 0;
pub const HKMF_NOT_FOUND: i32 = 1;
pub const HKMF_BAD_ARGUMENT: i32 = 2;
pub const HKMF_IO_ERROR: i32 = 3;
pub const HKMF_NOT_HKMF: i32 = 10;
pub const HKMF_UNSUPPORTED_VERSION: i32 = 11;
pub const HKMF_UNSUPPORTED_FLAGS: i32 = 12;
pub const HKMF_TRUNCATED: i32 = 13;
pub const HKMF_BAD_LENGTH: i32 = 14;
pub const HKMF_TOO_LARGE: i32 = 15;
pub const HKMF_BAD_CHECKSUM: i32 = 16;
pub const HKMF_BAD_STRING: i32 = 17;
pub const HKMF_BAD_INDEX: i32 = 18;
pub const HKMF_BAD_STRUCTURE: i32 = 19;
pub const HKMF_NO_ROOT: i32 = 20;
pub const HKMF_TOO_DEEP: i32 = 21;
pub const HKMF_TOO_MANY_ATTRIBUTES: i32 = 22;
pub const HKMF_MIXED_CONTENT: i32 = 23;
pub const HKMF_BAD_NAME: i32 = 24;
pub const HKMF_BAD_NAMESPACE: i32 = 25;
pub const HKMF_DUPLICATE_ATTRIBUTE: i32 = 26;

/// Stands for "no element" where a first child or next sibling is missing.
pub const HKMF_NONE: u32 = u32::MAX;

/// The library's ABI version, for feature checks.
pub const HKMF_ABI_VERSION: u32 = 1;

/// The status for each way bytes aren't a valid manifest.
pub fn status_of(e: &Error) -> i32 {
    match e {
        Error::BadMagic => HKMF_NOT_HKMF,
        Error::UnsupportedVersion(_) => HKMF_UNSUPPORTED_VERSION,
        Error::UnsupportedFlags(_) => HKMF_UNSUPPORTED_FLAGS,
        Error::Truncated => HKMF_TRUNCATED,
        Error::BadLength => HKMF_BAD_LENGTH,
        Error::TooLarge => HKMF_TOO_LARGE,
        Error::BadChecksum => HKMF_BAD_CHECKSUM,
        Error::BadString => HKMF_BAD_STRING,
        Error::BadIndex => HKMF_BAD_INDEX,
        Error::BadStructure => HKMF_BAD_STRUCTURE,
        Error::NoRoot => HKMF_NO_ROOT,
        Error::TooDeep => HKMF_TOO_DEEP,
        Error::TooManyAttributes => HKMF_TOO_MANY_ATTRIBUTES,
        Error::MixedContent => HKMF_MIXED_CONTENT,
        Error::BadName(_) => HKMF_BAD_NAME,
        Error::BadNamespace(_) => HKMF_BAD_NAMESPACE,
        Error::DuplicateAttribute(_) => HKMF_DUPLICATE_ATTRIBUTE,
    }
}

/// An open manifest. It owns the bytes and the parsed tables that borrow
/// from them.
pub struct Hkmf {
    // Declared first, so dropped before the bytes it borrows.
    manifest: Manifest<'static>,
    _bytes: Box<[u8]>,
}

impl Hkmf {
    /// Parses `bytes` and keeps them alongside the parsed manifest.
    fn parse(bytes: Box<[u8]>) -> Result<Hkmf, Error> {
        // SAFETY: the boxed bytes don't move, and the field order makes
        // them outlive `manifest`. Nothing hands out the 'static lifetime,
        // because every borrow of a string is tied to `&Hkmf`.
        let view: &'static [u8] =
            unsafe { core::slice::from_raw_parts(bytes.as_ptr(), bytes.len()) };
        let manifest = Manifest::parse(view)?;
        Ok(Hkmf {
            manifest,
            _bytes: bytes,
        })
    }

    fn manifest(&self) -> &Manifest<'_> {
        &self.manifest
    }
}

/// `hkmf_str` in the header, a borrowed UTF-8 string that is not
/// NUL-terminated. Its layout is part of the ABI.
///
/// A null `data` means the string is absent (no namespace, no text), which
/// is not the same as empty.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkmfStr {
    pub data: *const c_char,
    pub len: usize,
}

impl HkmfStr {
    const ABSENT: HkmfStr = HkmfStr {
        data: core::ptr::null(),
        len: 0,
    };

    fn of(s: Option<&str>) -> HkmfStr {
        s.map_or(HkmfStr::ABSENT, |s| HkmfStr {
            data: s.as_ptr().cast(),
            len: s.len(),
        })
    }
}

/// `hkmf_element` in the header. Its layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkmfElement {
    /// The namespace URI; absent for no namespace.
    pub namespace: HkmfStr,
    pub name: HkmfStr,
    /// Absent when the element has no text. Empty text is stored as none.
    pub text: HkmfStr,
    pub attribute_count: u32,
    /// The number of elements below it in its subtree. The next element
    /// outside the subtree is `index + 1 + descendant_count`.
    pub descendant_count: u32,
    /// `HKMF_NONE` if none.
    pub first_child: u32,
    /// `HKMF_NONE` if none.
    pub next_sibling: u32,
}

const _: () = assert!(size_of::<HkmfElement>() == 16 + 3 * size_of::<HkmfStr>());

/// `hkmf_attribute` in the header. Its layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkmfAttribute {
    /// The namespace URI; absent for no namespace.
    pub namespace: HkmfStr,
    pub name: HkmfStr,
    pub value: HkmfStr,
}

fn index_or_none(i: Option<usize>) -> u32 {
    i.map_or(HKMF_NONE, |i| i as u32)
}

/// Borrows a byte string. Null is empty.
///
/// # Safety
///
/// `ptr` is null or points at `len` readable bytes.
unsafe fn slice<'a>(ptr: *const c_char, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { core::slice::from_raw_parts(ptr.cast(), len) }
    }
}

/// Reads a namespace argument, where null means no namespace. Returns `Err`
/// if it isn't UTF-8, in which case it can't name anything in a manifest.
///
/// # Safety
///
/// As [`slice`].
unsafe fn namespace_arg<'a>(ptr: *const c_char, len: usize) -> Result<Option<&'a str>, ()> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: guaranteed by the caller.
    std::str::from_utf8(unsafe { slice(ptr, len) })
        .map(Some)
        .map_err(|_| ())
}

/// Parses the bytes and, if they are a valid manifest, writes a new `hkmf`
/// to `out`. Returns the status either way.
fn finish_open(bytes: Vec<u8>, out: *mut *mut Hkmf) -> i32 {
    match Hkmf::parse(bytes.into_boxed_slice()) {
        Ok(m) => {
            // SAFETY: `out` checked non-null by the callers.
            unsafe { out.write(Box::into_raw(Box::new(m))) };
            HKMF_OK
        }
        Err(e) => status_of(&e),
    }
}

/// Element `index` of an open manifest.
///
/// # Safety
///
/// `m` is null or an open manifest.
unsafe fn element<'m>(m: *const Hkmf, index: u32) -> Result<ElementView<'m, 'm>, i32> {
    if m.is_null() {
        return Err(HKMF_BAD_ARGUMENT);
    }
    // SAFETY: guaranteed by the caller.
    let m = unsafe { &*m };
    m.manifest().element(index as usize).ok_or(HKMF_NOT_FOUND)
}

#[unsafe(no_mangle)]
pub extern "C" fn hkmf_abi_version() -> u32 {
    HKMF_ABI_VERSION
}

/// Opens the manifest in the file at `path`, a NUL-terminated string (UTF-8
/// on Windows). Bytes after the manifest's total length are ignored.
///
/// # Safety
///
/// `path` is a NUL-terminated string; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_open(path: *const c_char, out: *mut *mut Hkmf) -> i32 {
    if path.is_null() || out.is_null() {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let raw = unsafe { core::ffi::CStr::from_ptr(path) };
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        std::path::Path::new(std::ffi::OsStr::from_bytes(raw.to_bytes()))
    };
    #[cfg(not(unix))]
    let Ok(path) = raw.to_str().map(std::path::Path::new) else {
        return HKMF_BAD_ARGUMENT;
    };
    match crate::read_file(path) {
        Ok(bytes) => finish_open(bytes, out),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HKMF_NOT_FOUND,
        Err(_) => HKMF_IO_ERROR,
    }
}

/// Opens a copy of the manifest in the `len` bytes at `bytes`, such as the
/// manifest embedded in an image. Bytes after its total length are ignored.
///
/// # Safety
///
/// `bytes` points at `len` readable bytes (or is null with `len` 0); `out`
/// is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_open_bytes(
    bytes: *const c_void,
    len: usize,
    out: *mut *mut Hkmf,
) -> i32 {
    if out.is_null() || (bytes.is_null() && len != 0) {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { slice(bytes.cast(), len) };
    finish_open(bytes[..bytes.len().min(MAX_LENGTH)].to_vec(), out)
}

/// Closes a manifest. Null is ignored. Strings read from the manifest are
/// invalid afterwards.
///
/// # Safety
///
/// `m` is null or an open manifest, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_close(m: *mut Hkmf) {
    if !m.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(m) });
    }
}

/// The number of namespaces the document uses.
///
/// # Safety
///
/// `m` is null (0) or an open manifest.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_namespace_count(m: *const Hkmf) -> u32 {
    if m.is_null() {
        return 0;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { &*m }.manifest().namespaces().count() as u32
}

/// Gets namespace `index`. Writes its URI and the prefix it was written
/// with, which is empty for the default namespace.
///
/// # Safety
///
/// `m` is an open manifest; `uri` and `prefix` are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_get_namespace(
    m: *const Hkmf,
    index: u32,
    uri: *mut HkmfStr,
    prefix: *mut HkmfStr,
) -> i32 {
    if m.is_null() || uri.is_null() || prefix.is_null() {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let m = unsafe { &*m };
    let Some((u, p)) = m.manifest().namespaces().nth(index as usize) else {
        return HKMF_NOT_FOUND;
    };
    // SAFETY: guaranteed by the caller.
    unsafe {
        uri.write(HkmfStr::of(Some(u)));
        prefix.write(HkmfStr::of(Some(p)));
    }
    HKMF_OK
}

/// The number of elements, at least 1 (element 0 is the root).
///
/// # Safety
///
/// `m` is null (0) or an open manifest.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_element_count(m: *const Hkmf) -> u32 {
    if m.is_null() {
        return 0;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { &*m }.manifest().element_count() as u32
}

/// Gets element `index`, counting in document order. Element 0 is the root.
///
/// # Safety
///
/// `m` is an open manifest; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_get_element(
    m: *const Hkmf,
    index: u32,
    out: *mut HkmfElement,
) -> i32 {
    if out.is_null() {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let e = match unsafe { element(m, index) } {
        Ok(e) => e,
        Err(s) => return s,
    };
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(HkmfElement {
            namespace: HkmfStr::of(e.namespace()),
            name: HkmfStr::of(Some(e.local_name())),
            text: HkmfStr::of(e.text()),
            attribute_count: e.attribute_count() as u32,
            descendant_count: e.descendant_count() as u32,
            first_child: index_or_none(e.first_child()),
            next_sibling: index_or_none(e.next_sibling()),
        })
    };
    HKMF_OK
}

/// Gets attribute `i` of element `element`, counting in document order.
///
/// # Safety
///
/// `m` is an open manifest; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_get_attribute(
    m: *const Hkmf,
    element: u32,
    i: u32,
    out: *mut HkmfAttribute,
) -> i32 {
    if out.is_null() {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let e = match unsafe { self::element(m, element) } {
        Ok(e) => e,
        Err(s) => return s,
    };
    let Some(a) = e.attribute_at(i as usize) else {
        return HKMF_NOT_FOUND;
    };
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(HkmfAttribute {
            namespace: HkmfStr::of(a.namespace),
            name: HkmfStr::of(Some(a.local_name)),
            value: HkmfStr::of(Some(a.value)),
        })
    };
    HKMF_OK
}

/// Finds the attribute of element `element` called `name` in `namespace`,
/// and writes its value. A null `namespace` means no namespace, which is
/// what an unprefixed attribute has.
///
/// # Safety
///
/// `m` is an open manifest; `namespace` is null or points at
/// `namespace_len` readable bytes, `name` at `name_len`; `value` is
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_find_attribute(
    m: *const Hkmf,
    element: u32,
    namespace: *const c_char,
    namespace_len: usize,
    name: *const c_char,
    name_len: usize,
    value: *mut HkmfStr,
) -> i32 {
    if value.is_null() || (name.is_null() && name_len != 0) {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let e = match unsafe { self::element(m, element) } {
        Ok(e) => e,
        Err(s) => return s,
    };
    // SAFETY: guaranteed by the caller.
    let (Ok(namespace), Ok(name)) = (unsafe { namespace_arg(namespace, namespace_len) }, {
        std::str::from_utf8(unsafe { slice(name, name_len) })
    }) else {
        return HKMF_NOT_FOUND;
    };
    match e.attribute(namespace, name) {
        Some(v) => {
            // SAFETY: guaranteed by the caller.
            unsafe { value.write(HkmfStr::of(Some(v))) };
            HKMF_OK
        }
        None => HKMF_NOT_FOUND,
    }
}

/// Finds the next child of element `parent` called `name` in `namespace`
/// (null for no namespace), and writes its index. The search starts after
/// child `after`, or from the first child if `after` is `HKMF_NONE`, so a
/// loop that passes each result back in visits every such child.
///
/// # Safety
///
/// `m` is an open manifest; `namespace` and `name` as for
/// [`hkmf_find_attribute`]; `index` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkmf_find_child(
    m: *const Hkmf,
    parent: u32,
    after: u32,
    namespace: *const c_char,
    namespace_len: usize,
    name: *const c_char,
    name_len: usize,
    index: *mut u32,
) -> i32 {
    if index.is_null() || (name.is_null() && name_len != 0) {
        return HKMF_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let e = match unsafe { element(m, parent) } {
        Ok(e) => e,
        Err(s) => return s,
    };
    // SAFETY: guaranteed by the caller.
    let (Ok(namespace), Ok(name)) = (unsafe { namespace_arg(namespace, namespace_len) }, {
        std::str::from_utf8(unsafe { slice(name, name_len) })
    }) else {
        return HKMF_NOT_FOUND;
    };
    let found = e
        .children()
        .filter(|c| after == HKMF_NONE || c.index() > after as usize)
        .find(|c| c.is(namespace, name));
    match found {
        Some(c) => {
            // SAFETY: guaranteed by the caller.
            unsafe { index.write(c.index() as u32) };
            HKMF_OK
        }
        None => HKMF_NOT_FOUND,
    }
}

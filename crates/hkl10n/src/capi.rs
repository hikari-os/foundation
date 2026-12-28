// SPDX-License-Identifier: MPL-2.0

//! The C API declared in `hkl10n.h`, which documents each function.

use crate::data::debug;
use crate::locale::{self, Locale};
use crate::mf2::{self, Arg, Message};
use crate::text::{self, Case, Form};
use fixed_decimal::Decimal;

pub const HKL10N_OK: i32 = 0;
pub const HKL10N_NOT_FOUND: i32 = 1;
pub const HKL10N_BAD_ARGUMENT: i32 = 2;
pub const HKL10N_BAD_LOCALE: i32 = 3;
pub const HKL10N_BAD_OFFSET: i32 = 4;

pub const HKL10N_ARG_STRING: u32 = 0;
pub const HKL10N_ARG_INT: u32 = 1;
pub const HKL10N_ARG_DOUBLE: u32 = 2;
pub const HKL10N_ARG_DECIMAL: u32 = 3;

pub const HKL10N_FORMAT_NO_ISOLATION: u32 = 1;

pub use hkstring::HkString;

#[repr(C)]
#[derive(Clone, Copy)]
pub union ArgValue {
    string: HkString,
    integer: i64,
    number: f64,
}

#[repr(C)]
pub struct HkArg {
    name: HkString,
    kind: u32,
    value: ArgValue,
}

/// A string's text.
///
/// # Safety
///
/// `s` is null or a live string, which means valid UTF-8, and outlives the
/// result.
unsafe fn str_of<'a>(s: HkString) -> &'a str {
    // SAFETY: guaranteed by the caller.
    unsafe { hkstring::as_str(s) }
}

/// Gives the caller a new string holding `s`.
///
/// # Safety
///
/// `out` is writable.
unsafe fn give(s: &str, out: *mut HkString) -> i32 {
    let Some(string) = hkstring::from_str(s) else {
        return HKL10N_BAD_ARGUMENT;
    };
    // SAFETY: guaranteed by the caller.
    unsafe { out.write(string) };
    HKL10N_OK
}

/// Gives the caller `result`. When the text is unchanged, the caller gets
/// another reference to `input` instead of a copy.
///
/// # Safety
///
/// `input` is null or live; `out` is writable.
unsafe fn give_cow(result: std::borrow::Cow<'_, str>, input: HkString, out: *mut HkString) -> i32 {
    match result {
        // SAFETY: guaranteed by the caller.
        std::borrow::Cow::Borrowed(_) => unsafe {
            out.write(hkstring::duplicate(input));
            HKL10N_OK
        },
        // SAFETY: guaranteed by the caller.
        std::borrow::Cow::Owned(s) => unsafe { give(&s, out) },
    }
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(code) => return code,
        }
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn hkl10n_abi_version() -> u32 {
    crate::ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn hkl10n_has_data() -> bool {
    crate::data::data().is_some()
}

/// # Safety
///
/// As `hkl10n.h` says: `tag` points at `len` bytes, `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_canonicalize(tag: HkString, out: *mut HkString) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(core::ptr::null()) };
    // SAFETY: guaranteed by the caller.
    let tag = unsafe { str_of(tag) };
    match locale::canonicalize(tag) {
        // SAFETY: checked non-null.
        Some(c) => unsafe { give(&c, out) },
        None => HKL10N_BAD_LOCALE,
    }
}

/// Borrows an array of strings. Null is an error unless `count` is 0.
///
/// # Safety
///
/// `strs` points at `count` strings, or is null with `count` 0.
unsafe fn strs<'a>(strs: *const HkString, count: usize) -> Result<Vec<&'a str>, i32> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if strs.is_null() {
        return Err(HKL10N_BAD_ARGUMENT);
    }
    // SAFETY: guaranteed by the caller.
    let items = unsafe { core::slice::from_raw_parts(strs, count) };
    // SAFETY: each is a string the caller vouches for.
    Ok(items.iter().map(|&s| unsafe { str_of(s) }).collect())
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_negotiate(
    preferred: *const HkString,
    preferred_count: usize,
    available: *const HkString,
    available_count: usize,
    index: *mut usize,
) -> i32 {
    if index.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let preferred = tri!(unsafe { strs(preferred, preferred_count) });
    // SAFETY: guaranteed by the caller.
    let available = tri!(unsafe { strs(available, available_count) });
    match locale::negotiate(&preferred, &available) {
        Some(i) => {
            // SAFETY: checked non-null.
            unsafe { index.write(i) };
            HKL10N_OK
        }
        None => HKL10N_NOT_FOUND,
    }
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_locale_create(tag: HkString, out: *mut *mut Locale) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let tag = unsafe { str_of(tag) };
    match Locale::shared(tag) {
        Some(l) => {
            // SAFETY: checked non-null.
            unsafe { out.write(std::sync::Arc::into_raw(l).cast_mut()) };
            HKL10N_OK
        }
        None => HKL10N_BAD_LOCALE,
    }
}

/// # Safety
///
/// `locale` is null or a live locale, not used after.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_locale_free(locale: *mut Locale) {
    if !locale.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { std::sync::Arc::from_raw(locale) });
    }
}

/// # Safety
///
/// `locale` is a live locale.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_locale_tag(locale: *const Locale) -> HkString {
    if locale.is_null() {
        return core::ptr::null();
    }
    // SAFETY: guaranteed by the caller.
    let tag = unsafe { &(*locale).canonical };
    hkstring::from_str(tag).unwrap_or(core::ptr::null())
}

/// # Safety
///
/// `locale` is a live locale.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_locale_is_rtl(locale: *const Locale) -> bool {
    // SAFETY: guaranteed by the caller.
    !locale.is_null() && mf2::Context::rtl(unsafe { &*locale })
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_message_parse(source: HkString, out: *mut *mut Message) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let source = unsafe { str_of(source) };
    let message = Message::parse(source);
    if let Some(e) = message.error() {
        debug!("not a valid message ({e:?}): {source:?}");
    }
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(Box::new(message))) };
    HKL10N_OK
}

/// # Safety
///
/// `message` is null or a live message, not used after.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_message_free(message: *mut Message) {
    if !message.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(message) });
    }
}

/// # Safety
///
/// `message` is a live message.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_message_is_valid(message: *const Message) -> bool {
    // SAFETY: guaranteed by the caller.
    !message.is_null() && unsafe { &*message }.error().is_none()
}

/// The root locale, for a null locale.
fn root() -> &'static Locale {
    static ROOT: std::sync::OnceLock<std::sync::Arc<Locale>> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| Locale::shared("und").expect("und is a locale"))
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_message_format(
    message: *const Message,
    locale: *const Locale,
    args: *const HkArg,
    arg_count: usize,
    flags: u32,
    out: *mut HkString,
    errors: *mut u32,
) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(core::ptr::null()) };
    if message.is_null() || (args.is_null() && arg_count > 0) {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let message = unsafe { &*message };
    // SAFETY: guaranteed by the caller.
    let locale = if locale.is_null() {
        root()
    } else {
        unsafe { &*locale }
    };
    let raw = if arg_count == 0 {
        &[][..]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { core::slice::from_raw_parts(args, arg_count) }
    };
    let mut named = Vec::with_capacity(raw.len());
    for a in raw {
        // SAFETY: the caller vouches for the name.
        let name = text::normalize(Form::Nfc, unsafe { str_of(a.name) }).into_owned();
        // SAFETY: the kind says which field is set.
        let value = match a.kind {
            HKL10N_ARG_STRING => {
                // SAFETY: as above.
                let s = unsafe { a.value.string };
                // SAFETY: the caller vouches for the string.
                Arg::String(unsafe { str_of(s) }.to_owned())
            }
            // SAFETY: as above.
            HKL10N_ARG_INT => Arg::Number(Decimal::from(unsafe { a.value.integer })),
            HKL10N_ARG_DOUBLE => {
                // SAFETY: as above.
                let n = unsafe { a.value.number };
                if !n.is_finite() {
                    return HKL10N_BAD_ARGUMENT;
                }
                // Rust writes the shortest digits that read back as n,
                // without an exponent.
                Arg::Number(tri!(
                    Decimal::try_from_str(&format!("{n}")).map_err(|_| HKL10N_BAD_ARGUMENT)
                ))
            }
            HKL10N_ARG_DECIMAL => {
                // SAFETY: as above.
                let s = unsafe { a.value.string };
                // SAFETY: the caller vouches for the string.
                let s = unsafe { str_of(s) };
                if !mf2::syntax::is_number_literal(s) {
                    return HKL10N_BAD_ARGUMENT;
                }
                let expanded = mf2::format::expand_exponent(s);
                Arg::Number(tri!(
                    Decimal::try_from_str(&expanded).map_err(|_| HKL10N_BAD_ARGUMENT)
                ))
            }
            _ => return HKL10N_BAD_ARGUMENT,
        };
        named.push((name, value));
    }
    let lookup = |name: &str| {
        named
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    let options = mf2::Options {
        isolate: flags & HKL10N_FORMAT_NO_ISOLATION == 0,
    };
    let mut errs = Vec::new();
    let text = message.format(&lookup, locale, &options, &mut errs);
    for e in &errs {
        debug!("formatting a message in {}: {e:?}", locale.canonical);
    }
    if !errors.is_null() {
        // SAFETY: optional, writable when given.
        unsafe { errors.write(errs.len().min(u32::MAX as usize) as u32) };
    }
    // SAFETY: checked non-null.
    unsafe { give(&text, out) }
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_localized_render(
    localized: *const crate::strings::bright::Localized,
    preferred: *const HkString,
    preferred_count: usize,
    flags: u32,
    out: *mut HkString,
    errors: *mut u32,
) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(core::ptr::null()) };
    if !errors.is_null() {
        // SAFETY: optional, writable when given.
        unsafe { errors.write(0) };
    }
    if localized.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let preferred = tri!(unsafe { strs(preferred, preferred_count) });
    let options = mf2::Options {
        isolate: flags & HKL10N_FORMAT_NO_ISOLATION == 0,
    };
    // SAFETY: guaranteed by the caller.
    let Some(rendered) = (unsafe { crate::strings::render(localized, &preferred, &options) })
    else {
        return HKL10N_NOT_FOUND;
    };
    for e in &rendered.errors {
        debug!("rendering a localized string for {preferred:?}: {e:?}");
    }
    if !errors.is_null() {
        // SAFETY: optional, writable when given.
        unsafe { errors.write(rendered.errors.len().min(u32::MAX as usize) as u32) };
    }
    // SAFETY: checked non-null.
    unsafe { give(&rendered.text, out) }
}

fn form(form: u32) -> Result<Form, i32> {
    match form {
        0 => Ok(Form::Nfc),
        1 => Ok(Form::Nfd),
        2 => Ok(Form::Nfkc),
        3 => Ok(Form::Nfkd),
        _ => Err(HKL10N_BAD_ARGUMENT),
    }
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_normalize(f: u32, s: HkString, out: *mut HkString) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(core::ptr::null()) };
    let f = tri!(form(f));
    // SAFETY: guaranteed by the caller.
    let text = unsafe { str_of(s) };
    // SAFETY: s is live; out checked non-null.
    unsafe { give_cow(text::normalize(f, text), s, out) }
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_is_normalized(f: u32, s: HkString, out: *mut bool) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    let f = tri!(form(f));
    // SAFETY: guaranteed by the caller.
    let s = unsafe { str_of(s) };
    // SAFETY: checked non-null.
    unsafe { out.write(text::is_normalized(f, s)) };
    HKL10N_OK
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_case_map(
    mapping: u32,
    locale: *const Locale,
    s: HkString,
    out: *mut HkString,
) -> i32 {
    if out.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(core::ptr::null()) };
    let case = match mapping {
        0 => Case::Lower,
        1 => Case::Upper,
        2 => Case::Fold,
        _ => return HKL10N_BAD_ARGUMENT,
    };
    // SAFETY: guaranteed by the caller.
    let text = unsafe { str_of(s) };
    // SAFETY: guaranteed by the caller.
    let language = (!locale.is_null()).then(|| unsafe { &(*locale).tag.id });
    // SAFETY: s is live; out checked non-null.
    unsafe { give_cow(text::map_case(case, text, language), s, out) }
}

/// # Safety
///
/// As `hkl10n.h` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkl10n_next_grapheme(s: HkString, offset: u32, next: *mut u32) -> i32 {
    if next.is_null() {
        return HKL10N_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let s = unsafe { str_of(s) };
    let offset = offset as usize;
    if offset > s.len() || !s.is_char_boundary(offset) {
        return HKL10N_BAD_OFFSET;
    }
    // Within the string, so within u32.
    // SAFETY: checked non-null.
    unsafe { next.write(text::next_grapheme(s, offset) as u32) };
    HKL10N_OK
}

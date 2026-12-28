// SPDX-License-Identifier: MPL-2.0

//! String tables, and rendering `hk_localized` values into text. None of
//! this is settled yet, and it may change.
//!
//! # Tables
//!
//! A bundle has one table per language, at
//! `<bundle>/Contents/resources/<language>/strings.hkdb`. The directory
//! name is a BCP 47 tag. Each table is an `.hkdb` file holding:
//!
//! - `/format`, which is 1 (u64).
//! - `/strings/<key>`, a message as MF2 source (string).
//! - `/errors/<domain>/<code>/<field>`, an error domain's texts. This is
//!   reserved, and nothing reads it yet.
//!
//! Keys are explicit IDs such as `open.failed`, not source text. A key has
//! to be a single `.hkdb` path component, so it is non-empty, has no `/`,
//! and isn't `.` or `..`.
//!
//! # Bundles
//!
//! A string says which bundle it belongs to with a URI. `hikari-bundle:main`
//! is the main bundle (libbright's `hk_main_bundle_path`), and a `file:` URI
//! names a bundle directory. The `namespace/` and `id/` forms need the
//! bundle registry, which doesn't exist yet, so strings that use them show
//! their default.
//!
//! # Rendering
//!
//! A keyed string is rendered for a user who prefers some languages, in
//! order. Each preference is negotiated against the bundle's languages, and
//! the first one whose table has the key wins. If none does, the string's
//! default is used.
//!
//! A message from a table is formatted in the user's language that chose
//! it, so `de-CH` with a `de` table still formats numbers the Swiss way. A
//! default is formatted in the first preference that parses as a locale.
//! Arguments that are themselves localized strings are rendered the same
//! way, each against its own bundle.
//!
//! # Caching
//!
//! Bundles and tables are opened once per process and kept, as locales are.
//! A bundle's languages are read on first use, a table is mapped on first
//! use, and a message is parsed on first use. If a bundle changes on disk
//! while the process runs, the process keeps showing what it had.

use crate::data::debug;
use crate::locale::{self, Locale};
use crate::mf2::{self, Arg, Message};
use fixed_decimal::Decimal;
use hkstring::HkString;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// libbright's localized strings and values (`hkrt/localized.h`,
/// `hkrt/value.h`). They are read through libbright's functions, the same
/// way C callers read them.
pub mod bright {
    pub use ::bright::abi::value::kind;
    pub use ::bright::abi::{HkLocalized as Localized, Value};
    pub use ::bright::activation::capi::hk_main_bundle_path;
    pub use ::bright::localized::capi::{
        hk_localized_argument_at, hk_localized_argument_count, hk_localized_bundle,
        hk_localized_default, hk_localized_is_verbatim, hk_localized_key,
    };
}

/// A bundle's tables. It knows the bundle's languages and opens each
/// language's table on first use.
struct Bundle {
    dir: PathBuf,
    languages: Vec<String>,
    tables: Vec<OnceLock<Option<Table>>>,
}

/// One language's table.
struct Table {
    db: hkdb::File,
    messages: Mutex<HashMap<String, Arc<Message>>>,
}

impl Bundle {
    /// Lists the languages the bundle at `dir` has tables for. A directory
    /// that can't be read gives a bundle with no languages.
    fn open(dir: PathBuf) -> Bundle {
        let resources = dir.join("Contents").join("resources");
        let mut languages: Vec<String> = std::fs::read_dir(&resources)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.path().join("strings.hkdb").is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|tag| locale::parse(tag).is_some())
            .collect();
        // Negotiation picks the first of equals. Sorting keeps that from
        // depending on the order the directory happens to list them in.
        languages.sort();
        debug!("{}: languages {languages:?}", dir.display());
        let tables = languages.iter().map(|_| OnceLock::new()).collect();
        Bundle {
            dir,
            languages,
            tables,
        }
    }

    /// The process's one `Bundle` for a directory.
    fn shared(dir: &Path) -> Arc<Bundle> {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Bundle>>>> = OnceLock::new();
        let mut all = ALL
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(b) = all.get(dir) {
            return b.clone();
        }
        let b = Arc::new(Bundle::open(dir.to_path_buf()));
        all.insert(dir.to_path_buf(), b.clone());
        b
    }

    /// The table for language `index`, mapped on first use. `None` if the file
    /// can't be opened or isn't a string table. That outcome is kept too.
    fn table(&self, index: usize) -> Option<&Table> {
        self.tables[index]
            .get_or_init(|| {
                let path = self
                    .dir
                    .join("Contents")
                    .join("resources")
                    .join(&self.languages[index])
                    .join("strings.hkdb");
                match hkdb::File::open(&path, true, hkdb::Checksum::Skip) {
                    Ok(db) if matches!(db.db().get("/format"), Ok(Some(hkdb::Value::U64(1)))) => {
                        Some(Table {
                            db,
                            messages: Mutex::default(),
                        })
                    }
                    Ok(_) => {
                        debug!("{}: not a string table (no /format 1)", path.display());
                        None
                    }
                    Err(e) => {
                        debug!("{}: {e}", path.display());
                        None
                    }
                }
            })
            .as_ref()
    }
}

impl Table {
    /// The message for `key`, parsed on first use.
    fn message(&self, key: &str) -> Option<Arc<Message>> {
        let mut messages = self.messages.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = messages.get(key) {
            return Some(m.clone());
        }
        let source = match self.db.db().get(&format!("/strings/{key}")) {
            Ok(Some(hkdb::Value::String(s))) => s,
            _ => return None,
        };
        let message = Arc::new(Message::parse(source));
        if let Some(e) = message.error() {
            debug!("the table's message {key:?} isn't valid ({e:?})");
        }
        messages.insert(key.to_owned(), message.clone());
        Some(message)
    }
}

/// Whether `key` can name a table entry, which takes a single `.hkdb` path
/// component.
fn is_key(key: &str) -> bool {
    !key.is_empty() && key != "." && key != ".." && !key.contains(['/', '\0'])
}

/// The bundle directory a URI names, if this process can find it.
fn resolve(uri: &str) -> Option<PathBuf> {
    if uri == "hikari-bundle:main" {
        let main = bright::hk_main_bundle_path();
        if main.is_null() {
            debug!("{uri}: the process has no main bundle");
            return None;
        }
        // SAFETY: a live string.
        return Some(PathBuf::from(unsafe { hkstring::as_str(main) }));
    }
    if let Some(path) = file_uri_path(uri) {
        return Some(path);
    }
    debug!("{uri}: not a bundle this process can find (yet)");
    None
}

/// The path of a `file:` URI that names a local file. The URI is
/// `file:///path` or `file://localhost/path`, percent-encoded.
fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if out.contains(&0) {
        return None;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// What rendering gives back: the text, and whatever went wrong on the way.
pub struct Rendered {
    pub text: String,
    pub errors: Vec<mf2::Error>,
}

/// Renders `l` for a user who prefers the languages in `preferred`, which
/// are BCP 47 tags with the most wanted first. Returns `None` for a keyed
/// string that has no translation and no default.
///
/// # Safety
///
/// `l` is a live `hk_localized`.
pub unsafe fn render(
    l: *const bright::Localized,
    preferred: &[&str],
    options: &mf2::Options,
) -> Option<Rendered> {
    let mut errors = Vec::new();
    // SAFETY: guaranteed by the caller.
    let text = unsafe { render_into(l, preferred, options, &mut errors) }?;
    Some(Rendered { text, errors })
}

/// Does the work of [`render`], adding to `errors`. It calls itself for
/// arguments that are localized strings.
///
/// # Safety
///
/// As [`render`].
unsafe fn render_into(
    l: *const bright::Localized,
    preferred: &[&str],
    options: &mf2::Options,
    errors: &mut Vec<mf2::Error>,
) -> Option<String> {
    // SAFETY: guaranteed by the caller, for every read below.
    unsafe {
        if bright::hk_localized_is_verbatim(l) {
            return Some(hkstring::as_str(bright::hk_localized_default(l)).to_owned());
        }
        let uri = hkstring::as_str(bright::hk_localized_bundle(l));
        let key = hkstring::as_str(bright::hk_localized_key(l));
        let found = translation(uri, key, preferred);
        let (message, locale) = match found {
            Some(found) => found,
            None => {
                let default = bright::hk_localized_default(l);
                if default.is_null() {
                    debug!("{uri} {key:?}: no translation for {preferred:?}, and no default");
                    return None;
                }
                let locale = preferred
                    .iter()
                    .find_map(|p| Locale::shared(p))
                    .or_else(|| Locale::shared("und"))?;
                (Arc::new(Message::parse(hkstring::as_str(default))), locale)
            }
        };
        let args = arguments(l, preferred, options, errors);
        let lookup = |name: &str| {
            args.iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, v)| v.clone())
        };
        Some(message.format(&lookup, &*locale, options, errors))
    }
}

/// Finds the message for `key` in the bundle's tables, for the first of
/// `preferred` that has one. Returns it with the locale to format it in.
fn translation(uri: &str, key: &str, preferred: &[&str]) -> Option<(Arc<Message>, Arc<Locale>)> {
    if !is_key(key) {
        debug!("{uri} {key:?}: not a key a table can have");
        return None;
    }
    let bundle = Bundle::shared(&resolve(uri)?);
    let available: Vec<&str> = bundle.languages.iter().map(String::as_str).collect();
    for p in preferred {
        let Some(index) = locale::negotiate(&[p], &available) else {
            continue;
        };
        let Some(message) = bundle.table(index).and_then(|t| t.message(key)) else {
            continue;
        };
        let locale = Locale::shared(p).or_else(|| Locale::shared(&bundle.languages[index]))?;
        return Some((message, locale));
    }
    None
}

/// A localized string's arguments, as MF2 arguments. An argument is `None`
/// if it is of a kind MF2 can't take yet, and it then formats as an
/// unresolved variable.
///
/// # Safety
///
/// `l` is a live keyed string.
unsafe fn arguments(
    l: *const bright::Localized,
    preferred: &[&str],
    options: &mf2::Options,
    errors: &mut Vec<mf2::Error>,
) -> Vec<(String, Option<Arg>)> {
    // SAFETY: guaranteed by the caller.
    let count = unsafe { bright::hk_localized_argument_count(l) };
    let mut args = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut key: HkString = core::ptr::null();
        let mut value = bright::Value::NONE;
        // SAFETY: an index below the count; both outputs writable.
        unsafe { bright::hk_localized_argument_at(l, i, &mut key, &mut value) };
        // SAFETY: borrowed from `l`, which outlives this.
        let name = crate::text::normalize(crate::text::Form::Nfc, unsafe { hkstring::as_str(key) })
            .into_owned();
        // SAFETY: as above; the kind says which member is set.
        let arg = unsafe { argument(&value, preferred, options, errors) };
        if arg.is_none() {
            debug!(
                "argument {name:?}: a kind ({}) messages can't use yet",
                value.kind
            );
        }
        args.push((name, arg));
    }
    args
}

/// Turns one argument value into an MF2 argument. Returns `None` for a kind
/// messages can't use, or a number that isn't finite.
///
/// # Safety
///
/// `value` is a value borrowed from a live localized string.
unsafe fn argument(
    value: &bright::Value,
    preferred: &[&str],
    options: &mf2::Options,
    errors: &mut Vec<mf2::Error>,
) -> Option<Arg> {
    // SAFETY: the kind says which member is set; strings are live.
    unsafe {
        match value.kind {
            bright::kind::BOOL => Some(Arg::String((value.data.boolean != 0).to_string())),
            bright::kind::I64 => Some(Arg::Number(Decimal::from(value.data.i64))),
            bright::kind::U64 => Some(Arg::Number(Decimal::from(value.data.u64))),
            bright::kind::F64 => {
                let n = value.data.f64;
                if !n.is_finite() {
                    return None;
                }
                // This prints the shortest digits that read back as n,
                // without an exponent.
                Decimal::try_from_str(&format!("{n}")).ok().map(Arg::Number)
            }
            bright::kind::STRING => {
                Some(Arg::String(hkstring::as_str(value.data.handle).to_owned()))
            }
            bright::kind::PATH => {
                let bytes = hkstring::as_bytes(value.data.handle);
                Some(Arg::String(String::from_utf8_lossy(bytes).into_owned()))
            }
            bright::kind::LOCALIZED => {
                render_into(value.data.localized, preferred, options, errors).map(Arg::String)
            }
            // Bytes have no text. Durations and instants have to wait for
            // date and time formatting.
            bright::kind::BYTES | bright::kind::DURATION | bright::kind::INSTANT => None,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris() {
        assert_eq!(
            file_uri_path("file:///Applications/Example.app"),
            Some(PathBuf::from("/Applications/Example.app"))
        );
        assert_eq!(
            file_uri_path("file://localhost/opt/My%20App.app"),
            Some(PathBuf::from("/opt/My App.app"))
        );
        assert_eq!(file_uri_path("file://host/x"), None);
        assert_eq!(file_uri_path("file:///x%2"), None);
        assert_eq!(file_uri_path("file:///x%00"), None);
        assert_eq!(file_uri_path("hikari-bundle:main"), None);
    }

    #[test]
    fn keys() {
        assert!(is_key("open.failed"));
        assert!(!is_key(""));
        assert!(!is_key(".."));
        assert!(!is_key("a/b"));
    }
}

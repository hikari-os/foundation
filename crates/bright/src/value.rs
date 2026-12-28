// SPDX-License-Identifier: MPL-2.0

//! Values (`hk_value`) and bags of them. A bag holds an error's fields or a
//! localized string's arguments.
//!
//! A bag maps string keys to owned values and keeps them in the order the
//! keys were first set. Keys are never empty and are compared by their
//! bytes. Errors and localized strings hold only a handful of entries, so a
//! small array beats a map.
//!
//! Like `hk_error`, this isn't settled yet and may change.

pub mod capi;

use crate::abi::localized::LOCALIZED_MAX_DEPTH;
use crate::abi::value::{Span, ValueData, kind};
use crate::abi::{HkString, Value};

use crate::localized::{depth_of, release_localized, retain_localized};
use crate::string::{data, duplicate, release as release_string};

/// The bytes of a live string handle.
///
/// # Safety
///
/// `string` must be null or live.
pub(crate) unsafe fn bytes<'a>(string: HkString) -> &'a [u8] {
    // SAFETY: guaranteed by the caller.
    let (data, length) = unsafe { data(string) };
    // SAFETY: a live handle points at `length` readable bytes.
    unsafe { core::slice::from_raw_parts(data, length as usize) }
}

fn holds_string(k: u32) -> bool {
    matches!(k, kind::STRING | kind::BYTES | kind::PATH)
}

/// Releases what a stored value owns.
///
/// # Safety
///
/// `value` must be owned (as [`own`] returns them) and not used again.
pub(crate) unsafe fn release(value: Value) {
    // SAFETY: the kind names the member, which the value owns.
    unsafe {
        match value.kind {
            k if holds_string(k) => release_string(value.data.handle),
            kind::LOCALIZED => release_localized(value.data.localized),
            _ => {}
        }
    }
}

/// Another owned copy of a stored value.
///
/// # Safety
///
/// `value` must be a live stored value.
pub(crate) unsafe fn copy(value: Value) -> Value {
    // SAFETY: the kind names the member, which is live.
    unsafe {
        match value.kind {
            k if holds_string(k) => Value {
                kind: k,
                data: ValueData {
                    handle: duplicate(value.data.handle),
                },
            },
            kind::LOCALIZED => {
                retain_localized(value.data.localized);
                value
            }
            _ => value,
        }
    }
}

/// Makes the owned value to store from one a caller passed in.
///
/// The value is checked first. An unknown or `NONE` kind, an unnormalized
/// duration or instant, a null localized string, or a localized string
/// nested too deeply aborts. A bool is stored as 0 or 1, a string is
/// duplicated, and a localized string is retained.
///
/// # Safety
///
/// Any handle or localized string in `value` must be null or live.
pub(crate) unsafe fn own(value: &Value) -> Value {
    let check_span = |span: Span, instant: bool| {
        let range = crate::time::MIN_SECS..=crate::time::MAX_SECS;
        if span.nanos >= 1_000_000_000 || (instant && !range.contains(&span.secs)) {
            std::process::abort();
        }
    };
    // SAFETY: each arm reads the member its kind names; `boolean` is a byte,
    // so any bit pattern is defined.
    unsafe {
        let data = match value.kind {
            kind::BOOL => ValueData {
                u64: u64::from(value.data.boolean != 0),
            },
            kind::I64 | kind::U64 | kind::F64 => ValueData {
                u64: value.data.u64,
            },
            k if holds_string(k) => ValueData {
                handle: duplicate(value.data.handle),
            },
            kind::DURATION | kind::INSTANT => {
                check_span(value.data.span, value.kind == kind::INSTANT);
                ValueData {
                    span: value.data.span,
                }
            }
            kind::LOCALIZED => {
                let l = value.data.localized;
                if l.is_null() || depth_of(l) >= LOCALIZED_MAX_DEPTH {
                    std::process::abort();
                }
                retain_localized(l);
                ValueData { localized: l }
            }
            _ => std::process::abort(),
        };
        Value {
            kind: value.kind,
            data,
        }
    }
}

/// Aborts unless `key` is a non-empty string.
///
/// # Safety
///
/// `key` must be null or live.
pub(crate) unsafe fn check_key(key: HkString) {
    // SAFETY: guaranteed by the caller.
    if unsafe { bytes(key) }.is_empty() {
        std::process::abort();
    }
}

/// Keys and owned values. Dropping the bag releases them.
#[derive(Default)]
pub(crate) struct Bag {
    entries: Vec<(HkString, Value)>,
}

impl Bag {
    fn position(&self, key: HkString) -> Option<usize> {
        // SAFETY: `key` is live (the callers' contracts) and so are ours.
        let name = unsafe { bytes(key) };
        self.entries
            .iter()
            .position(|&(k, _)| unsafe { bytes(k) } == name)
    }

    /// Sets `key` to `value`, replacing any value it had. `None` removes
    /// the key. The key is borrowed, and duplicated if it is new. The
    /// value is owned and comes from [`own`].
    ///
    /// # Safety
    ///
    /// `key` must be live and checked ([`check_key`]).
    pub(crate) unsafe fn set(&mut self, key: HkString, value: Option<Value>) {
        match (self.position(key), value) {
            (Some(i), Some(v)) => {
                let old = core::mem::replace(&mut self.entries[i].1, v);
                // SAFETY: the bag owned it.
                unsafe { release(old) };
            }
            (Some(i), None) => {
                let (k, old) = self.entries.remove(i);
                // SAFETY: the bag owned them.
                unsafe {
                    release_string(k);
                    release(old);
                }
            }
            // SAFETY: live (guaranteed by the caller).
            (None, Some(v)) => self.entries.push((unsafe { duplicate(key) }, v)),
            (None, None) => {}
        }
    }

    /// The value for `key`, borrowed.
    ///
    /// # Safety
    ///
    /// `key` must be null or live.
    pub(crate) unsafe fn get(&self, key: HkString) -> Option<Value> {
        self.position(key).map(|i| self.entries[i].1)
    }

    pub(crate) fn len(&self) -> u32 {
        self.entries.len() as u32
    }

    /// Entry `index`, borrowed. An index past the end aborts.
    pub(crate) fn at(&self, index: u32) -> (HkString, Value) {
        match self.entries.get(index as usize) {
            Some(&entry) => entry,
            None => std::process::abort(),
        }
    }

    /// The deepest nesting of localized strings among the values.
    pub(crate) fn depth(&self) -> u32 {
        self.entries
            .iter()
            .filter(|(_, v)| v.kind == kind::LOCALIZED)
            // SAFETY: stored localized values are live.
            .map(|(_, v)| depth_of(unsafe { v.data.localized }))
            .max()
            .unwrap_or(0)
    }

    /// An owned copy of every entry.
    pub(crate) fn duplicate(&self) -> Bag {
        Bag {
            entries: self
                .entries
                .iter()
                // SAFETY: the bag's entries are live.
                .map(|&(k, v)| unsafe { (duplicate(k), copy(v)) })
                .collect(),
        }
    }
}

impl Drop for Bag {
    fn drop(&mut self) {
        for &(k, v) in &self.entries {
            // SAFETY: the bag owned them.
            unsafe {
                release_string(k);
                release(v);
            }
        }
    }
}

// SAFETY: the handles and localized strings a bag holds are immutable while
// shared and reference counted atomically.
unsafe impl Send for Bag {}
unsafe impl Sync for Bag {}

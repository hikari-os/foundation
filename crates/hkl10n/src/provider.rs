// SPDX-License-Identifier: MPL-2.0

//! ICU4X data providers. [`HkdbData`] reads the system data file, and
//! [`Fallback`] adds ICU4X's locale fallback to any buffer provider. The
//! `icu_provider_adapters` crate has the same thing, but it isn't vendored.
//!
//! The data file is an `.hkdb` file that `tools/hkl10n-data` writes from
//! icu4x-datagen's postcard output:
//!
//! ```text
//! /hkl10n/format          u64 1
//! /hkl10n/icu4x           the ICU4X version the payloads are for ("2.4.0")
//! /hkl10n/cldr            the CLDR version they were made from
//! /hkl10n/markers/<hash>  the marker's name, for people
//! /m/<hash>               a singleton marker's payload (bytes, postcard)
//! /m/<hash>/<attributes>/<locale>
//!                         a payload; attributes "-" for none
//! ```
//!
//! `<hash>` is the 4-byte hash of the marker's ID (`DataMarkerId::hashed`)
//! in hex. The key can't be the marker's name, because release builds of
//! ICU4X don't keep the names.

use icu_locale_fallback::LocaleFallbacker;
use icu_provider::buf::{BufferFormat, BufferMarker};
use icu_provider::prelude::*;

/// The ICU4X version (major.minor) whose payloads this build reads.
pub const ICU4X_VERSION: &str = "2.4";

/// Adds locale fallback to `P`, so a request for en-AU tries en-AU, en-001,
/// en and then und.
pub struct Fallback<P>(pub P);

impl<P: DynamicDataProvider<BufferMarker>> DynamicDataProvider<BufferMarker> for Fallback<P> {
    fn load_data(
        &self,
        marker: DataMarkerInfo,
        req: DataRequest,
    ) -> Result<DataResponse<BufferMarker>, DataError> {
        if marker.is_singleton {
            return self.0.load_data(marker, req);
        }
        let fallbacker = LocaleFallbacker::new().for_config(marker.fallback_config);
        let mut iter = fallbacker.fallback_for(*req.id.locale);
        loop {
            let id = DataIdentifierBorrowed::for_marker_attributes_and_locale(
                req.id.marker_attributes,
                iter.get(),
            );
            let mut metadata = req.metadata;
            metadata.silent = true;
            match self.0.load_data(marker, DataRequest { id, metadata }) {
                Ok(mut response) => {
                    response.metadata.locale = Some(*iter.get());
                    return Ok(response);
                }
                Err(e) if e.kind == DataErrorKind::IdentifierNotFound => {}
                Err(e) => return Err(e.with_req(marker, req)),
            }
            if iter.get().is_unknown() {
                return Err(DataErrorKind::IdentifierNotFound.with_req(marker, req));
            }
            iter.step();
        }
    }
}

/// The data file. Once opened it stays open for the life of the process.
pub struct HkdbData {
    db: hkdb::Db<'static>,
}

impl HkdbData {
    /// Maps the file, never to be unmapped, and checks that it holds data
    /// for this build.
    pub fn open(path: &std::path::Path) -> Result<HkdbData, String> {
        let file = hkdb::File::open(path, true, hkdb::Checksum::Skip).map_err(|e| e.to_string())?;
        let db = Box::leak(Box::new(file)).db();
        let string = |key: &str| match db.get(key) {
            Ok(Some(hkdb::Value::String(s))) => Some(s.to_owned()),
            _ => None,
        };
        if !matches!(db.get("/hkl10n/format"), Ok(Some(hkdb::Value::U64(1)))) {
            return Err("not libhkl10n data, or a format this build doesn't read".into());
        }
        let icu4x = string("/hkl10n/icu4x").unwrap_or_default();
        if icu4x != ICU4X_VERSION && !icu4x.starts_with(&format!("{ICU4X_VERSION}.")) {
            return Err(format!(
                "data for ICU4X {icu4x}; this build reads {ICU4X_VERSION}"
            ));
        }
        Ok(HkdbData { db })
    }

    pub fn cldr(&self) -> Option<&'static str> {
        match self.db.get("/hkl10n/cldr") {
            Ok(Some(hkdb::Value::String(s))) => Some(s),
            _ => None,
        }
    }
}

/// The hex digits of a marker's hash.
fn hash_hex(marker: DataMarkerInfo) -> [u8; 8] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0; 8];
    for (i, b) in marker.id.hashed().to_bytes().iter().enumerate() {
        out[2 * i] = HEX[(b >> 4) as usize];
        out[2 * i + 1] = HEX[(b & 15) as usize];
    }
    out
}

impl DynamicDataProvider<BufferMarker> for HkdbData {
    fn load_data(
        &self,
        marker: DataMarkerInfo,
        req: DataRequest,
    ) -> Result<DataResponse<BufferMarker>, DataError> {
        let hash = hash_hex(marker);
        // SAFETY: hex digits.
        let hash = unsafe { core::str::from_utf8_unchecked(&hash) };
        // The key is built on the stack, because this runs for every step
        // of every fallback.
        let mut key = Key {
            buf: [0; 128],
            len: 0,
        };
        use core::fmt::Write;
        let _ = key.write_str("/m/");
        let _ = key.write_str(hash);
        if !marker.is_singleton {
            let attributes: &str = req.id.marker_attributes;
            let _ = key.write_str("/");
            let _ = key.write_str(if attributes.is_empty() {
                "-"
            } else {
                attributes
            });
            let _ = key.write_str("/");
            let _ = write!(key, "{}", req.id.locale);
        }
        let Some(key) = key.as_str() else {
            return Err(DataErrorKind::IdentifierNotFound.with_req(marker, req));
        };
        match self.db.get(key) {
            Ok(Some(hkdb::Value::Bytes(bytes))) => {
                let mut metadata = DataResponseMetadata::default();
                metadata.buffer_format = Some(BufferFormat::Postcard1);
                Ok(DataResponse {
                    metadata,
                    payload: DataPayload::from_static_buffer(bytes),
                })
            }
            // This doesn't tell a missing locale from a missing marker.
            // Checking would cost fallback another lookup on every step.
            Ok(None) => Err(DataErrorKind::IdentifierNotFound.with_req(marker, req)),
            _ => Err(DataErrorKind::Custom
                .with_str_context("bad data file entry")
                .with_req(marker, req)),
        }
    }
}

/// A short string built on the stack. `as_str` gives `None` if what was
/// pushed didn't fit.
struct Key {
    buf: [u8; 128],
    len: usize,
}

impl Key {
    fn as_str(&self) -> Option<&str> {
        if self.len > self.buf.len() {
            return None;
        }
        core::str::from_utf8(&self.buf[..self.len]).ok()
    }
}

impl core::fmt::Write for Key {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        if end <= self.buf.len() {
            self.buf[self.len..end].copy_from_slice(s.as_bytes());
        }
        // The length is recorded even when it runs past the end, so that
        // as_str can tell and refuse.
        self.len = end;
        Ok(())
    }
}

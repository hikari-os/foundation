// SPDX-License-Identifier: MPL-2.0

//! Locale data, and where it comes from.
//!
//! The data that doesn't depend on a locale is compiled in. That is ICU4X's
//! compiled data for normalization, properties, case mapping and
//! segmentation. Everything else comes from the system data file, whose
//! layout [`crate::provider`] describes. The file is mapped read-only on
//! first use and never unmapped. Without it, calls that depend on a locale
//! behave as the root locale does.
//!
//! The file is the one `HKL10N_DATA` names, unless the process is running
//! under secure execution, where the variable is ignored. Otherwise it is
//! `hkl10n/data-<ABI>.hkdb` in the `share` directory beside the `lib`
//! directory libhkl10n is in, so `<prefix>/share/hkl10n/`. This location
//! isn't settled yet. Packagers make the file with `tools/hkl10n-data`; the
//! build doesn't.

use crate::provider::{Fallback, HkdbData};
use icu_provider::buf::BufferMarker;
use icu_provider::prelude::*;
use std::sync::OnceLock;

static DATA: OnceLock<Option<Fallback<HkdbData>>> = OnceLock::new();

/// Whether to print diagnostics to stderr, which a non-empty `HKRT_DEBUG`
/// turns on. Read once.
pub fn debug_enabled() -> bool {
    static DEBUG: OnceLock<bool> = OnceLock::new();
    *DEBUG.get_or_init(|| std::env::var_os("HKRT_DEBUG").is_some_and(|v| !v.is_empty()))
}

macro_rules! debug {
    ($($arg:tt)*) => {
        if $crate::data::debug_enabled() {
            eprintln!("hkl10n: {}", format_args!($($arg)*));
        }
    };
}
pub(crate) use debug;

/// The system data, if there is any.
pub fn data() -> Option<&'static Fallback<HkdbData>> {
    DATA.get_or_init(|| {
        let Some(path) = data_path() else {
            debug!("no locale data: can't tell where libhkl10n is");
            return None;
        };
        match HkdbData::open(&path) {
            Ok(data) => {
                debug!(
                    "locale data: {} (CLDR {})",
                    path.display(),
                    data.cldr().unwrap_or("?")
                );
                Some(Fallback(data))
            }
            Err(e) => {
                debug!(
                    "no locale data ({}: {e}): locale-dependent calls behave as root",
                    path.display()
                );
                None
            }
        }
    })
    .as_ref()
}

/// Where the data file should be. `None` if libhkl10n can't tell where it
/// was loaded from.
fn data_path() -> Option<std::path::PathBuf> {
    if !crate::secure_execution()
        && let Some(p) = std::env::var_os("HKL10N_DATA").filter(|p| !p.is_empty())
    {
        return Some(p.into());
    }
    let lib = own_path()?;
    let prefix = lib.parent()?.parent()?;
    Some(
        prefix
            .join("share")
            .join("hkl10n")
            .join(format!("data-{}.hkdb", crate::ABI_VERSION)),
    )
}

/// The file libhkl10n was loaded from.
fn own_path() -> Option<std::path::PathBuf> {
    let mut info: libc::Dl_info = unsafe { core::mem::zeroed() };
    // SAFETY: any address in this image; info is writable.
    if unsafe { libc::dladdr(own_path as *const libc::c_void, &mut info) } == 0
        || info.dli_fname.is_null()
    {
        return None;
    }
    // SAFETY: dladdr returned a NUL-terminated path.
    let name = unsafe { core::ffi::CStr::from_ptr(info.dli_fname) };
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(name.to_bytes()));
    std::fs::canonicalize(path).ok()
}

/// The system data, with locale fallback. Every load fails if there is no
/// data file.
pub struct Provider;

impl DynamicDataProvider<BufferMarker> for Provider {
    fn load_data(
        &self,
        marker: DataMarkerInfo,
        req: DataRequest,
    ) -> Result<DataResponse<BufferMarker>, DataError> {
        match data() {
            Some(d) => d.load_data(marker, req),
            None => Err(DataErrorKind::MarkerNotFound.with_req(marker, req)),
        }
    }
}

// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/value.h`).

use super::*;

/// Releases what an owned value holds (its string, bytes, path or localized
/// string) and makes it `NONE`. Null is ignored.
///
/// Owned values are the ones an interface method wrote. The values the
/// `hk_*_field` and `hk_*_argument` C readers return are borrowed and must
/// not be released.
///
/// # Safety
///
/// `value` must be null, or point at an owned value not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_value_release(value: *mut Value) {
    if value.is_null() {
        return;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        release(value.read());
        value.write(Value::NONE);
    }
}

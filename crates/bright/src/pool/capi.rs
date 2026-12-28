// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/reactor.h`).

use super::*;

/// Runs `work(context)` once, soon, on the CPU pool.
///
/// This is for work that doesn't block. Use [`hk_pool_submit_blocking`]
/// for work that does.
///
/// # Safety
///
/// `work` must be safe to call with `context` on any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_pool_submit(work: HkWork, context: *mut c_void) {
    spawn(call(work, context));
}

/// Runs `work(context)` once, soon, on the blocking pool.
///
/// This is for work that waits, for example in a blocking system call or
/// for a lock that is held elsewhere.
///
/// # Safety
///
/// The same as [`hk_pool_submit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_pool_submit_blocking(work: HkWork, context: *mut c_void) {
    spawn_blocking(call(work, context));
}

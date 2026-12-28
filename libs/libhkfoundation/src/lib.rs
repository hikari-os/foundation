// SPDX-License-Identifier: MPL-2.0

//! libhkfoundation: the foundation libraries' one implementation. Their C
//! APIs are the `#[no_mangle]` functions of these crates; the public
//! libraries (libbright, libhkdb, libhkmf, libhkl10n) are facades, each
//! re-exporting the functions its `exports` file lists.

use bright as _;
use hkdb as _;
use hkl10n as _;
use hkmf as _;

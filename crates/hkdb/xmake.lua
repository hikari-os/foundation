-- SPDX-License-Identifier: MPL-2.0

-- hkdb implements the .hkdb format and its C API, which libhkdb exports
-- (libs/libhkdb). The foundation's crates and tools use its Rust API
-- directly. The SDK's hkdb crate is the safe API over the C API.
target("hkdb-rs")
    set_kind("static")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/lib.rs")
    set_values("rust.cratename", "hkdb")
target_end()

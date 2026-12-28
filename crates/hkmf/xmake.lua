-- SPDX-License-Identifier: MPL-2.0

-- hkmf reads the compiled manifest format (.hkmf) and has the C API that
-- libhkmf exports (libs/libhkmf). The foundation's crates use its Rust API
-- directly. The SDK's hkmf crate is the safe API over the C API.
target("hkmf-rs")
    set_kind("static")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/lib.rs")
    set_values("rust.cratename", "hkmf")
target_end()

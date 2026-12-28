-- SPDX-License-Identifier: MPL-2.0

-- hkdb, the command-line tool for .hkdb files. It's a development tool and
-- isn't installed. The target is named hkdb-tool because `hkdb` is libhkdb.
target("hkdb-tool")
    set_kind("binary")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/main.rs")
    -- The binary is named after the crate, which may share its library's name.
    set_values("rust.cratename", "hkdb")
    add_deps("hkdb-rs")
target_end()

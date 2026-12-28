-- SPDX-License-Identifier: MPL-2.0

-- How hkrt strings are represented. Every foundation library that takes or
-- returns hk_string links this statically. libbright exports the
-- hk_string_* functions, and this crate exports nothing.
target("hkstring")
    set_kind("static")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/lib.rs")
target_end()

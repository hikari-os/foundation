-- SPDX-License-Identifier: MPL-2.0

-- libhkfoundation: the one implementation behind the public libraries
-- (libbright, libhkdb, libhkmf, libhkl10n, each a facade exporting its own
-- API: foundation.facade in xmake.lua), so there is one copy of the code
-- and of Rust's standard library. Private: no headers, no pkg-config file;
-- nothing links it but the facades.
target("hkfoundation")
    set_kind("shared")
    add_rules("foundation.rust")
    add_files("src/lib.rs")
    set_values("rust.cratetype", "cdylib")
    add_deps("bright-rs", "hkdb-rs", "hkmf-rs", "hkl10n-rs")
    add_rules("foundation.install")
    set_values("pkgconfig.skip", true)
    -- Every export is in exactly one facade's exports file, and every
    -- name there is exported.
    after_build(function (target)
        import("foundation.facade").check(target)
    end)
target_end()

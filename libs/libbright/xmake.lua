-- SPDX-License-Identifier: MPL-2.0

-- libbright, the runtime: always a shared library. A facade: the
-- functions in `exports`, implemented by libhkfoundation (the crate
-- crates/bright).
target("bright")
    add_rules("foundation.facade")
    add_deps("hkfoundation", {inherit = false})
    add_rules("foundation.install")
    set_values("pkgconfig.description", "The hkrt runtime: objects, activation, errors, async I/O")
    add_includedirs("$(projectdir)/include", {public = true})
    add_headerfiles("$(projectdir)/include/(hkrt.h)", "$(projectdir)/include/(hkrt/*.h)")
target_end()


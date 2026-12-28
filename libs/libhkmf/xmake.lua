-- SPDX-License-Identifier: MPL-2.0

-- libhkmf, the compiled manifest format (.hkmf): always a shared
-- library. A facade: the functions in `exports`, implemented by
-- libhkfoundation (the crate crates/hkmf).

target("hkmf")
    add_rules("foundation.facade")
    add_deps("hkfoundation", {inherit = false})
    add_rules("foundation.install")
    set_values("pkgconfig.description", "Reading compiled manifests (.hkmf)")
    add_includedirs("$(projectdir)/include", {public = true})
    add_headerfiles("$(projectdir)/include/(hkmf.h)")
target_end()

-- The C test: reading the fixture, from the file and from memory.
target("hkmf-c-read")
    add_rules("foundation.ctest")
    add_files("tests/c/read.c")
    add_deps("hkmf")
    add_tests("hkmf-c-read", {runargs = path.join(os.projectdir(), "crates/hkmf/fixtures/sample.hkmf")})
target_end()

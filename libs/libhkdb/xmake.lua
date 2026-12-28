-- SPDX-License-Identifier: MPL-2.0

-- libhkdb, the .hkdb format: always a shared library. A facade: the
-- functions in `exports`, implemented by libhkfoundation (the crate
-- crates/hkdb).

target("hkdb")
    add_rules("foundation.facade")
    add_deps("hkfoundation", {inherit = false})
    add_rules("foundation.install")
    set_values("pkgconfig.description", "The .hkdb format: immutable hierarchical key-value files")
    add_includedirs("$(projectdir)/include", {public = true})
    add_headerfiles("$(projectdir)/include/(hkdb.h)")
target_end()

-- The C tests: reading the fixture, and writing.
target("hkdb-c-read")
    add_rules("foundation.ctest")
    add_files("tests/c/read.c")
    add_deps("hkdb")
    add_cflags("-Wno-missing-field-initializers")
    add_tests("hkdb-c-read", {runargs = path.join(os.projectdir(), "crates/hkdb/fixtures/sample.hkdb")})
target_end()

target("hkdb-c-write")
    add_rules("foundation.ctest")
    add_files("tests/c/write.c")
    add_deps("hkdb")
    add_cflags("-Wno-missing-field-initializers")
    add_tests("hkdb-c-write")
    -- A fresh file each run, in the build tree.
    before_test(function (target, opt)
        local file = path.absolute(path.join(target:targetdir(), "written.hkdb"))
        os.tryrm(file)
        os.tryrm(file .. ".lock")
        opt.runargs = {file}
    end)
target_end()

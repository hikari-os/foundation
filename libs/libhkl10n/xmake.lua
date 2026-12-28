-- SPDX-License-Identifier: MPL-2.0

-- libhkl10n: locales, messages and Unicode text, on ICU4X: always a
-- shared library. A facade: the functions in `exports`, implemented by
-- libhkfoundation (the crate crates/hkl10n).

-- The locale data file (an .hkdb from tools/hkl10n-data): not made by the
-- build. Packagers make it from CLDR (or take a published one) and pass
-- it here; it is installed as share/hkl10n/data-<ABI>.hkdb, and the data
-- test runs on it. Without it libhkl10n installs alone and behaves as the
-- root locale.
option("l10n_data")
    set_showmenu(true)
    set_description("The locale data file to install (an .hkdb from tools/hkl10n-data)")
option_end()

target("hkl10n")
    add_rules("foundation.facade")
    add_deps("hkfoundation", {inherit = false})
    add_rules("foundation.install")
    set_values("pkgconfig.description", "Locales, messages (MessageFormat 2) and Unicode text")
    add_includedirs("$(projectdir)/include", {public = true})
    add_headerfiles("$(projectdir)/include/(hkl10n.h)")
    if has_config("l10n_data") then
        add_installfiles(path.absolute(get_config("l10n_data"), os.projectdir()),
            {prefixdir = "share/hkl10n", filename = "data-0.hkdb"})
    end
target_end()

-- The C test: the header, and the calls that need no locale data.
target("hkl10n-c-basic")
    add_rules("foundation.ctest")
    add_files("tests/c/basic.c")
    -- Not inherited: xmake passes libhkl10n's crates on to whatever links
    -- it, and a C link takes them for frameworks. Link them by hand;
    -- libbright too, for hk_string_* (users of libhkl10n link both).
    add_deps("hkl10n", "bright", {inherit = false})
    add_links("hkl10n", "bright")
    add_includedirs("$(projectdir)/include")
    add_rpathdirs("@loader_path")
    on_config(function (target)
        target:add("linkdirs", target:dep("hkl10n"):targetdir())
    end)
    -- In the target's environment: a test's own runenvs would replace the
    -- library path foundation.ctest adds.
    add_runenvs("HKL10N_DATA", "/nonexistent")
    add_tests("hkl10n-c-basic")
target_end()

-- C++: hk_string_literal (hkrt/hstring.h) with libhkl10n.
target("hkl10n-cxx-literal")
    add_rules("foundation.ctest")
    add_files("tests/cxx/literal.cc")
    add_deps("hkl10n", "bright", {inherit = false})
    add_links("hkl10n", "bright")
    add_includedirs("$(projectdir)/include")
    add_rpathdirs("@loader_path")
    on_config(function (target)
        target:add("linkdirs", target:dep("hkl10n"):targetdir())
    end)
    -- In the target's environment: a test's own runenvs would replace the
    -- library path foundation.ctest adds.
    add_runenvs("HKL10N_DATA", "/nonexistent")
    add_tests("hkl10n-cxx-literal")
target_end()

-- The C test with locale data: on the --l10n_data file, which must hold
-- at least the locales it uses (en de fr es ru ar ar-EG pa pa-PK; CLDR's
-- "modern" set does).
target("hkl10n-c-data")
    add_rules("foundation.ctest")
    add_files("tests/c/data.c")
    -- libbright too, for hk_string_* (users of libhkl10n link both).
    add_deps("hkl10n", "bright", {inherit = false})
    add_links("hkl10n", "bright")
    add_includedirs("$(projectdir)/include")
    add_rpathdirs("@loader_path")
    on_config(function (target)
        target:add("linkdirs", target:dep("hkl10n"):targetdir())
    end)
    if has_config("l10n_data") then
        add_runenvs("HKL10N_DATA", path.absolute(get_config("l10n_data"), os.projectdir()))
        add_tests("hkl10n-c-data")
    else
        set_default(false)
    end
target_end()

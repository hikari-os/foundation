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

-- The C tests run with the user and system registries pointed at empty
-- directories. Added to the run environment, not set in before_test (which
-- would replace the library path foundation.ctest may add).
local function empty_registries(target)
    local empty = path.absolute(path.join(target:targetdir(), "empty-registry"))
    target:add("runenvs", "HKRT_USER_REGISTRY", empty)
    target:add("runenvs", "HKRT_SYSTEM_REGISTRY", empty)
    target:add("runenvs", "HKRT_USER_CACHE", empty .. "-cache")
    target:add("runenvs", "HKRT_SYSTEM_CACHE", empty .. "-cache")
end

-- The C test of activation hooks.
target("bright-c-hooks")
    add_rules("foundation.ctest")
    add_files("tests/c/hooks.c")
    -- Not inherited: xmake passes libbright's crates on to whatever links
    -- it, and a C link takes them for frameworks. Link libbright by hand.
    add_deps("bright", {inherit = false})
    add_links("bright")
    add_includedirs("$(projectdir)/include")
    add_rpathdirs("@loader_path")
    add_tests("bright-c-hooks")
    on_config(function (target)
        target:add("linkdirs", target:dep("bright"):targetdir())
        empty_registries(target)
    end)
target_end()

-- The component manifest.c activates: probe/Example.Probe.<so|dylib>
-- beside the tests (found by probing), and a copy, Example.Listed.image
-- (named by its manifest's Library entry).
target("bright-test-component")
    set_kind("shared")
    set_default(false)
    set_languages("c11")
    add_cflags("-Wall", "-Wextra", "-Werror")
    add_rules("foundation.noinstall")
    add_files("tests/c/component.c")
    set_prefixname("")
    set_basename("Example.Probe")
    add_deps("bright", {inherit = false})
    add_links("bright")
    add_includedirs("$(projectdir)/include")
    on_config(function (target)
        local dir = target:dep("bright"):targetdir()
        target:add("linkdirs", dir)
        target:set("targetdir", path.join(dir, "probe"))
    end)
    after_build(function (target)
        os.cp(target:targetfile(), path.join(target:dep("bright"):targetdir(), "Example.Listed.image"))
    end)
target_end()

-- The C test of the executable's embedded manifest.
target("bright-c-manifest")
    add_rules("foundation.ctest")
    add_files("tests/c/manifest.c")
    add_deps("bright", {inherit = false})
    add_deps("bright-test-component", {inherit = false})
    add_links("bright")
    add_includedirs("$(projectdir)/include")
    add_rpathdirs("@loader_path")
    add_defines('HKRT_TEST_MANIFEST="' .. path.join(os.projectdir(), "crates/bright/fixtures/embedded.hkmf") .. '"')
    add_tests("bright-c-manifest")
    on_config(function (target)
        target:add("linkdirs", target:dep("bright"):targetdir())
        empty_registries(target)
    end)
target_end()

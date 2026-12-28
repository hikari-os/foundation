-- SPDX-License-Identifier: MPL-2.0

-- The crates.io crates, as xmake packages: `xmake vendor-rust` resolves
-- Cargo.toml here (Cargo.lock pins the versions) and writes crates.lua, one
-- crate_package{...} per crate, from Cargo's resolution. To add or update a
-- crate: edit Cargo.toml, run `xmake vendor-rust`, and check any new build
-- script against the table below.
--
-- A package's source is its .crate file, checked against Cargo.lock's
-- sha256: from crates.io, or, for hermetic builds, only from
-- `--crate_dir=DIR` (`xmake vendor-rust --fetch=DIR` fills one). Its
-- on_install runs rustc (xmake/modules/foundation/crate.lua): no Cargo.
-- Packages build once per machine (xmake's package directory), for
-- release, and again when the rustc, the crate's build (edition,
-- features, cfgs, dependencies) or a crate it uses changes. A target uses
-- them through add_requires and add_packages ("rust-<name>").

-- Build scripts never run. What each would have done, on our toolchains
-- (rustc 1.88 or newer) and platforms, read from its build.rs, by
-- <name>-<version>:
--   cfgs:    the --cfg it sets (a list, or a function of the package,
--            built for its platform and mode, returning one);
--   private: it writes OUT_DIR/private.rs from its PRIVATE constant, with
--            $$ the patch version (dtolnay's crates).
-- A crate with a build script that isn't here is an error: read its
-- build.rs, then add it.
local BUILD_SCRIPTS = {
    -- Atomics on every target we build for: nothing.
    ["crossbeam-utils-0.8.23"] = {},
    ["crossbeam-epoch-0.9.21"] = {},
    ["crossbeam-deque-0.8.8"] = {},
    -- icu4x_custom_data only with ICU4X_DATA_DIR set, which we never do.
    ["icu_casemap_data-2.4.0"] = {},
    ["icu_locale_fallback_data-2.4.0"] = {},
    ["icu_normalizer_data-2.4.0"] = {},
    ["icu_properties_data-2.4.0"] = {},
    ["icu_segmenter_data-2.4.0"] = {},
    -- 64-bit time_t on 64-bit Linux.
    ["libc-0.2.191"] = {cfgs = function (package)
        return (package:is_plat("linux") and package:is_arch("x86_64", "arm64", "arm64-v8a", "aarch64")) and {"linux_time_bits64"} or {}
    end},
    -- The `arch` feature is on; optimizations_enabled above opt-level 1.
    ["libm-0.2.16"] = {cfgs = function (package)
        return package:is_debug() and {"arch_enabled"} or {"arch_enabled", "optimizations_enabled"}
    end},
    -- autocfg's probe: f64::total_cmp (1.62).
    ["num-traits-0.2.19"] = {cfgs = {"has_total_cmp"}},
    -- Stable rustc, the proc-macro feature on: the span location and file
    -- probes pass (1.88).
    ["proc-macro2-1.0.113"] = {cfgs = {"wrap_proc_macro", "proc_macro_span_location", "proc_macro_span_file"}},
    -- Only cfgs for compilers older than 1.78.
    ["quote-1.0.47"] = {},
    ["serde-1.0.230"] = {cfgs = {"if_docsrs_then_no_serde_core"}, private = true},
    ["serde_core-1.0.230"] = {private = true},
    -- Stable rustc: no error_generic_member_access.
    ["thiserror-2.0.27"] = {private = true},
}

-- The compiler: an rlib only works with the rustc that built it, so its
-- commit is part of every crate package's build hash (a config). Detected
-- at configure; the packages read it then.
option("rustc_version")
    set_showmenu(false)
    on_check(function (option)
        import("lib.detect.find_tool")
        local rustc = assert(find_tool("rustc"), "rustc not found").program
        local commit = os.iorunv(rustc, {"-vV"}):match("commit%-hash: (%x+)")
        option:set_value(commit or os.iorunv(rustc, {"-V"}):trim())
    end)
option_end()

-- Hermetic builds: the .crate files from this directory, never crates.io
-- (xmake's --network=private doesn't stop package downloads).
option("crate_dir")
    set_showmenu(true)
    set_description("Take the crates' .crate files from this directory, never from crates.io (xmake vendor-rust --fetch=DIR)")
option_end()

function crate_package(c)
    local dir = c.name .. "-" .. c.version
    local script = BUILD_SCRIPTS[dir]
    if c.build_script and not script then
        raise("third_party/rust: %s has a build script this file doesn't know: read its build.rs and add it to BUILD_SCRIPTS", dir)
    end
    if c.out_dir and not (script and script.private) then
        raise("third_party/rust: %s reads OUT_DIR, and nothing here writes it", dir)
    end
    c.cfgs = script and script.cfgs or {}
    c.private = script and script.private or false

    package(c.target)
        set_kind("library")
        set_homepage("https://crates.io/crates/" .. c.name)
        local crate_dir = get_config("crate_dir")
        if crate_dir then
            add_urls(path.join(path.absolute(crate_dir, os.projectdir()), c.name .. "-$(version).crate"))
        else
            add_urls("https://static.crates.io/crates/" .. c.name .. "/" .. c.name .. "-$(version).crate")
        end
        add_versions(c.version, c.checksum)
        add_configs("rustc", {description = "The rustc that builds it (its commit)",
            default = get_config("rustc_version") or "", type = "string"})
        -- The rest of what decides the build (cfgs from a function: by
        -- platform and mode, already in the hash).
        local build = {c.edition, c.proc_macro and "proc-macro" or "rlib"}
        table.join2(build, c.features, type(c.cfgs) == "table" and c.cfgs or {}, c.private and {"private.rs"} or {})
        for _, d in ipairs(c.deps) do
            table.insert(build, d[1] .. "=" .. d[2])
        end
        add_configs("crate", {description = "The crate's build: edition, kind, features, cfgs, dependencies",
            default = table.concat(build, ","), type = "string"})
        set_policy("package.strict_compatibility", true)
        -- A proc macro (host = true) is built for this machine, and so is
        -- what it uses: xmake passes host on to a package's dependencies.
        for _, d in ipairs(c.deps) do
            add_deps(d[2], d.host and {host = true} or nil)
        end
        on_install(function (package)
            import("foundation.crate").install(package, c)
        end)
    package_end()
end

includes("crates.lua")

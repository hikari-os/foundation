-- SPDX-License-Identifier: MPL-2.0

-- The foundation libraries, libbright, libhkdb and libhkmf.
--
--   xmake f -m debug|release   configure (target/xmake)
--   xmake                      build
--   xmake test                 run the C tests
--   xmake rust-ide             write the Cargo manifests and rust-project.json
--   xmake vendor-rust          regenerate third_party/rust/crates.lua (after editing its
--                              Cargo.toml); --fetch=DIR: the .crate files, for
--                              hermetic builds (xmake f --crate_dir=DIR)
--                              (for IDEs, cargo test and clippy; mise's tasks)
--   xmake install [-o DESTDIR] install the libraries, headers and pkg-config
--                              files under the configured prefix (DESTDIR from
--                              the environment too); uninstall:
--                              xmake uninstall [--installdir=DESTDIR]
--
-- Packaging, e.g. Debian's multiarch layout:
--
--   xmake f -m release --prefix=/usr --libdir=lib/aarch64-linux-gnu \
--           --install_rpath=n
--   xmake && xmake install -o "$DESTDIR"
--
-- No Cargo in the build: crates are plain targets, rustc run directly. The
-- foundation.rust rule below fixes what xmake's own Rust support does
-- differently.

set_project("foundation")
set_version("0.1.0")
set_xmakever("3.0.0")

add_rules("mode.debug", "mode.release")
set_defaultmode("debug")
set_config("builddir", "target/xmake")
-- Edition 2024 for every crate (crates.io ones set their own). A project
-- value, not the rule's: xmake's rust rule reads it before ours loads.
set_values("rust.edition", "2024")
-- Pass our flags as written: xmake otherwise drops flags it can't check
-- against the compiler (--cfg, -A...).
set_policy("check.auto_ignore_flags", false)

-- Cross-compiling for Linux: xmake f -p linux -a arm64 --toolchain=linux-clang
includes("xmake/toolchains/linux-clang.lua")
option("linux_sysroot")
    set_showmenu(true)
    set_description("The sysroot for --toolchain=linux-clang (default target/sysroots/<triple>)")
option_end()

-- The install layout, GNU-style. A configure setting, not only an install
-- one: libbright has its registry and cache paths compiled in.
option("prefix")
    set_default("/usr/local")
    set_showmenu(true)
    set_description("The install prefix (compiled into libbright's default paths)")
option_end()
option("libdir")
    set_default("lib")
    set_showmenu(true)
    set_description("The library directory, relative to the prefix (multiarch: lib/<tuple>)")
option_end()
option("includedir")
    set_default("include")
    set_showmenu(true)
    set_description("The header directory, relative to the prefix")
option_end()
option("localstatedir")
    set_default("")
    set_showmenu(true)
    set_description("The state directory (default /var for the prefix /usr, else <prefix>/var)")
option_end()
-- Off for distribution packages: no run path in libbright (Debian and Fedora
-- want none) and, on Apple platforms, absolute install names
-- (<prefix>/<libdir>/<library>) instead of @rpath. The build tree's tests
-- then find the libraries through the library path.
option("install_rpath")
    set_default(true)
    set_showmenu(true)
    set_description("Find the other libraries through a run path (off for distribution packages)")
option_end()

-- Where libbright looks for the system registry and caches (compiled in
-- through option_env!). Default: from the install layout,
-- <prefix>/<libdir>/hkrt/registry.d (one registry per architecture with a
-- multiarch libdir) and <localstatedir>/cache/hkrt.
option("hkrt_system_registry_dir")
    set_default("")
    set_showmenu(true)
    set_description("The system registry directory (default <prefix>/<libdir>/hkrt/registry.d)")
option_end()
option("hkrt_system_cache_dir")
    set_default("")
    set_showmenu(true)
    set_description("The system cache directory, one subdirectory per tuple (default <localstatedir>/cache/hkrt)")
option_end()
option("hkrt_tuple")
    set_default("")
    set_showmenu(true)
    set_description("libbright's architecture tuple (default: from the target, e.g. aarch64-linux-gnu)")
option_end()

-- Our Rust crates, on top of xmake's "rust" rule:
--   - the crate's name is passed to rustc (xmake only names the output
--     file after it, so rustc takes `lib` from lib.rs for every crate);
--   - every file rustc read is an input (its dep-info from the last build:
--     modules, #[path], include!, include_str!), so editing one rebuilds
--     the crate (xmake only tracks the files given to add_files);
--   - the standard library is linked statically into shared libraries:
--     xmake asks for -C prefer-dynamic, which would make every library
--     depend on one compiler's libstd-*.dylib;
--   - `rust.env` values (NAME=VALUE, $(option) expanded) are in rustc's
--     environment, for env! and option_env!: xmake has no per-target
--     compiler environment, so such a target runs rustc through a wrapper
--     script that sets them (setting them in xmake's own process would
--     race between targets built in parallel);
--   - proc macros (`rust.proc_macro`, a shared target) are built as
--     proc-macro crates, which xmake doesn't know;
--   - crate packages (third_party/rust, add_packages("rust-<name>")) are
--     passed as --extern, with -L for the crates they use in turn, and
--     -L for the packages our static crates below it use (to link them);
--   - a C shared library a program or library links (a facade) is named
--     again as a link argument, after the rlibs (GNU ld's --as-needed
--     drops rustc's own -l, which comes before them);
--   - `rust.externs` (EXTERN=TARGET) names a dependency as its dependent
--     uses it, which may differ from its crate name (Cargo's renamed
--     dependencies); xmake only passes --extern under the crate name it
--     reads from the file name;
--   - `rust.basename` overrides the file name (two versions of one crate);
--   - shared libraries on ELF platforms get their SONAME (xmake sets an
--     install name on Apple platforms only);
--   - a crate (rlib) that depends on a shared library records it (`-l
--     dylib=`), as Cargo's links do: rustc then links it after the crate's
--     rlib, which GNU ld's --as-needed needs (xmake passes it on the
--     command line, before the rlibs, where it is dropped);
--   - changing link flags relinks: xmake's rust rule only compares the
--     compile flags, so the link flags are written to a stamp file the
--     crate depends on;
--   - run paths (add_rpathdirs, "@loader_path" meaning the library's own
--     directory) are passed to the linker here: xmake passes them only if
--     a trial compile with the flag works, which it doesn't when
--     cross-compiling, and then drops them without a word;
--   - outside debug builds, source and build paths are remapped (`.`,
--     `build`), so the output doesn't depend on where it was built
--     (reproducible builds; Cargo's trim-paths): rustc records its
--     working directory in every rlib, which changes crate hashes and so
--     symbols, and panic locations hold source paths;
--   - with install_rpath off, Apple shared libraries get their install
--     name, and the install names of the shared libraries they link, as
--     installed (xmake gives @rpath; ld64 takes the last -install_name,
--     xmake's, so they are rewritten after linking and signed again);
--   - panics unwind: xmake makes any crate containing `#![no_std]` abort,
--     which crossbeam has while still using std through a feature, and
--     abort and unwind crates don't link together.
rule("foundation.rust")
    add_deps("rust")
    on_load(function (target)
        local crate = target:values("rust.cratename") or target:name():gsub("-", "_")
        target:add("rcflags", "--crate-name", crate, {force = true})
        -- rustc's dep-info from the last build: every file it read (modules,
        -- #[path], include!, include_str!), relative to the project directory
        -- rustc runs in. A rule `file:` with nothing after the colon names
        -- one; spaces are escaped.
        local depinfo = path.join(target:autogendir(), "rust.d")
        target:add("rcflags", "--emit=dep-info=" .. path.absolute(depinfo, os.projectdir()) .. ",link", {force = true})
        if os.isfile(depinfo) then
            for line in io.lines(depinfo) do
                local file = line:match("^(.-[^\\]):$")
                if file then
                    file = file:gsub("\\ ", " ")
                    target:data_add("linkdepfiles", path.absolute(file, os.projectdir()))
                end
            end
        end
    end)
    on_config(function (target)
        import("core.project.config")
        local proc_macro = target:values("rust.proc_macro")
        local dropped = {["-C prefer-dynamic"] = true, ["-C panic=abort"] = true}
        if proc_macro then
            dropped["--crate-type=dylib"] = true
        end
        for _, kind in ipairs({"shflags", "ldflags", "rcflags"}) do
            local kept = {}
            for _, flag in ipairs(table.wrap(target:get(kind))) do
                if not dropped[flag] then
                    table.insert(kept, flag)
                end
            end
            target:set(kind, kept, {force = true})
        end
        if proc_macro then
            target:add("shflags", "--crate-type=proc-macro", {force = true})
            target:add("rcflags", "--extern=proc_macro", {force = true})
        end
        local basename = target:values("rust.basename")
        if basename then
            target:set("basename", basename)
        end
        -- Crate packages (third_party/rust): --extern for each the target
        -- names (not what they use in turn: a crate names its own
        -- dependencies), -L for everything below.
        import("foundation.crate")
        local crates = {}
        for _, name in ipairs(table.wrap(target:get("packages"))) do
            local pkg = target:pkg(name)
            local info = pkg and pkg:installdir() and crate.info(pkg:installdir())
            if info then
                table.insert(crates, {info.crate, info})
            end
        end
        local seen = {}
        for _, flag in ipairs(crate.extern_flags(crates)) do
            seen[flag:match("^%-Ldependency=(.+)$") or ""] = true
            target:add("rcflags", flag, {force = true})
        end
        -- The packages our static crates use, all the way down: rustc needs
        -- to find them to link this target (-L only: they aren't this
        -- crate's to name).
        local below = {}
        for _, dep in ipairs(target:orderdeps()) do
            if dep:is_static() and dep:rule("foundation.rust") then
                for _, name in ipairs(table.wrap(dep:get("packages"))) do
                    local pkg = dep:pkg(name)
                    local info = pkg and pkg:installdir() and crate.info(pkg:installdir())
                    if info then
                        table.insert(below, info)
                    end
                end
            end
        end
        for _, flag in ipairs(crate.dependency_flags(below, seen)) do
            target:add("rcflags", flag, {force = true})
        end
        for _, item in ipairs(table.wrap(target:values("rust.externs"))) do
            local extern, name = item:match("^([^=]+)=(.+)$")
            local dep = target:dep(name)
            assert(dep, "%s: rust.externs names %s, which isn't a dependency", target:name(), name)
            target:add("rcflags", "--extern=" .. extern .. "=" .. dep:targetfile(), {force = true})
        end
        if target:is_static() then
            for _, dep in ipairs(target:orderdeps()) do
                if dep:is_shared() and not dep:values("rust.proc_macro")
                    and table.contains(table.wrap(target:get("deps")), dep:name()) then
                    target:add("rcflags", "-Lnative=" .. dep:targetdir(), "-ldylib=" .. dep:basename(), {force = true})
                end
            end
        end
        -- A program or library linking a C shared library (a facade):
        -- named again as a link argument, which rustc puts after the
        -- rlibs that use it (its own -l comes before them, where GNU ld's
        -- --as-needed drops it).
        if not target:is_static() and not proc_macro then
            for _, dep in ipairs(target:orderdeps()) do
                if dep:is_shared() and not dep:rule("foundation.rust")
                    and table.contains(table.wrap(target:get("deps")), dep:name()) then
                    target:add(target:is_shared() and "shflags" or "ldflags",
                        "-Clink-arg=-l" .. dep:basename(), {force = true})
                end
            end
        end
        local apple = target:is_plat("macosx", "iphoneos", "watchos")
        local elf = not apple and not target:is_plat("windows", "mingw")
        if target:is_shared() and elf and not proc_macro then
            target:add("shflags", "-Clink-arg=-Wl,-soname," .. path.filename(target:targetfile()), {force = true})
        end
        if not is_mode("debug") then
            target:add("rcflags", "--remap-path-prefix=" .. os.projectdir() .. "=.",
                "--remap-path-prefix=" .. path.absolute(config.builddir()) .. "=build", {force = true})
        end
        if not has_config("install_rpath") then
            target:set("rpathdirs", {})
        end
        local rpaths = table.wrap(target:get("rpathdirs"))
        if #rpaths > 0 and (apple or elf) and not proc_macro then
            local flags = target:is_shared() and "shflags" or "ldflags"
            for _, dir in ipairs(rpaths) do
                if elf then
                    dir = dir:gsub("@loader_path", "$ORIGIN"):gsub("@executable_path", "$ORIGIN")
                end
                target:add(flags, "-Clink-arg=-Wl,-rpath," .. dir, {force = true})
            end
            target:set("rpathdirs", {})
        end
        local linkflags = {}
        for _, kind in ipairs({"shflags", "ldflags", "arflags"}) do
            table.join2(linkflags, table.wrap(target:get(kind)))
        end
        for _, toolchain in ipairs(target:toolchains()) do
            for _, kind in ipairs({"rcshflags", "rcldflags"}) do
                table.join2(linkflags, table.wrap(toolchain:get(kind)))
            end
        end
        local stamp = path.join(target:autogendir(), "rust-link-flags")
        local content = table.concat(linkflags, "\n") .. "\n"
        if not os.isfile(stamp) or io.readfile(stamp) ~= content then
            io.writefile(stamp, content)
        end
        target:data_add("linkdepfiles", stamp)

        -- rust.env: rustc through a wrapper that sets it.
        local env = table.wrap(target:values("rust.env"))
        if #env > 0 then
            -- Not target:tool("rc"): once set, that is the wrapper itself.
            import("lib.detect.find_tool")
            local rustc = assert(find_tool("rustc"), "rustc not found").program
            local function quote(s)
                return "'" .. s:gsub("'", "'\\''") .. "'"
            end
            local lines = {"#!/bin/sh", "# Generated by xmake: rustc with " .. target:name() .. "'s rust.env."}
            for _, item in ipairs(env) do
                local name, value = vformat(item):match("^([%w_]+)=(.*)$")
                assert(name, "%s: rust.env item `%s` is not NAME=VALUE", target:name(), item)
                if name == "OUT_DIR" or name == "CARGO_MANIFEST_DIR" then
                    -- Paths include! reads: absolute, as Cargo's are.
                    value = path.absolute(value, os.projectdir())
                end
                table.insert(lines, "export " .. name .. "=" .. quote(value))
            end
            table.insert(lines, "exec " .. quote(rustc) .. ' "$@"')
            local wrapper = path.join(target:autogendir(), "rustc-env", "rustc")
            local content = table.concat(lines, "\n") .. "\n"
            if not os.isfile(wrapper) or io.readfile(wrapper) ~= content then
                os.mkdir(path.directory(wrapper))
                io.writefile(wrapper, content)
                os.vrunv("chmod", {"+x", wrapper})
            end
            for _, kind in ipairs({"rc", "rcld", "rcsh", "rcar"}) do
                target:set("toolset", kind, "rustc@" .. wrapper)
            end
            target:data_add("linkdepfiles", wrapper)
        end
    end)
    after_build(function (target)
        if has_config("install_rpath") or not target:is_shared() or target:values("rust.proc_macro")
            or not target:is_plat("macosx", "iphoneos", "watchos") then
            return
        end
        local file = target:targetfile()
        local libdir = path.join(get_config("prefix"), get_config("libdir"))
        local argv = {"-id", path.join(libdir, path.filename(file))}
        for _, dep in ipairs(target:orderdeps()) do
            if dep:is_shared() then
                local name = path.filename(dep:targetfile())
                table.join2(argv, {"-change", "@rpath/" .. name, path.join(libdir, name)})
            end
        end
        table.insert(argv, file)
        os.vrunv("install_name_tool", argv)
        os.vrunv("codesign", {"--force", "--sign", "-", file})
    end)
rule_end()

-- The Rust IDE files (`xmake rust-ide`, xmake/plugins/rust-ide): Cargo
-- manifests beside the crates and rust-project.json, for RustRover,
-- rust-analyzer, cargo test and clippy. Opt-in, since they are written into
-- the source tree; with ide_files on, every build keeps them current.
includes("xmake/plugins/rust-ide")
-- `xmake vendor-rust` (xmake/plugins/vendor-rust): the crates.io crates
-- third_party/rust/Cargo.toml names, as packages (crates.lua there).
includes("xmake/plugins/vendor-rust")
option("ide_files")
    set_default(false)
    set_showmenu(true)
    set_description("Keep the Rust IDE files in the source tree current (Cargo manifests, rust-project.json)")
option_end()
if has_config("ide_files") then
    add_rules("foundation.ide.autoupdate")
end

rule("foundation.ide.autoupdate")
    set_kind("project")
    after_build(function (opt)
        import("core.base.task")
        import("core.project.config")
        import("core.project.depend")
        import("core.project.project")
        -- Once per build, whatever the number of xmake processes; only when
        -- the project's files or the configuration changed.
        local stamp = path.join(config.builddir(), ".gens", "rules", "foundation.ide.autoupdate")
        local lock = io.openlock(stamp .. ".lock")
        if lock:trylock() then
            depend.on_changed(function ()
                -- A task, not os.exec("xmake ..."), to avoid the project lock.
                task.run("rust-ide")
            end, {dependfile = stamp .. ".d",
                  files = table.join(project.allfiles(), config.filepath())})
            lock:close()
        end
    end)
rule_end()

-- Installed: a library under <DESTDIR>/<prefix>/<libdir>, its headers
-- (add_headerfiles) under <includedir>, and its pkg-config file,
-- lib<name>.pc in <libdir>/pkgconfig (description: the target's
-- `pkgconfig.description`). `xmake install -o DIR` names the DESTDIR; else
-- the environment's DESTDIR, else none.
--
-- Our own .pc files, not xmake's utils.install.pkgconfig_importfiles: it
-- writes libdir as ${exec_prefix}/lib whatever the layout (wrong for
-- multiarch), and only the target's name as name and description.
rule("foundation.install")
    on_load(function (target)
        local destdir = os.getenv("DESTDIR")
        target:set("installdir", (destdir and destdir ~= "") and destdir or "/")
        target:set("prefixdir", get_config("prefix"),
            {libdir = get_config("libdir"), includedir = get_config("includedir")})
    end)
    after_install(function (target)
        if target:values("pkgconfig.skip") then
            return
        end
        import("core.project.project")
        local name = "lib" .. target:basename()
        local content = table.concat({
            "# Generated by xmake (foundation).",
            "prefix=" .. get_config("prefix"),
            "libdir=" .. path.join("${prefix}", get_config("libdir")),
            "includedir=" .. path.join("${prefix}", get_config("includedir")),
            "",
            "Name: " .. name,
            "Description: " .. (target:values("pkgconfig.description") or name),
            "Version: " .. project.version(),
            "Libs: -L${libdir} -l" .. target:basename(),
            "Cflags: -I${includedir}",
            ""}, "\n")
        local file = path.join(target:libdir(), "pkgconfig", name .. ".pc")
        os.mkdir(path.directory(file))
        io.writefile(file, content)
        vprint("installing %s", file)
    end)
    after_uninstall(function (target)
        os.tryrm(path.join(target:libdir(), "pkgconfig", "lib" .. target:basename() .. ".pc"))
    end)
rule_end()

-- Not installed: the crates (rlibs; Rust users build from source), tools
-- and tests.
--
-- The public libraries (libbright, libhkdb, libhkmf, libhkl10n) are
-- facades over one private implementation, libhkfoundation (one copy of
-- the code, and of Rust's standard library). Each is a C library listing
-- the functions it exports in its `exports` file; libhkfoundation's
-- after_build checks that each of its exports is in exactly one list
-- (xmake/modules/foundation/facade.lua).
--   - Apple: re-exports (-reexported_symbols_list). A client binds to the
--     facade, and dyld straight to libhkfoundation.
--   - ELF: a filter (DT_FILTER libhkfoundation.so) with a placeholder
--     definition of each function, so clients link against the facade;
--     the dynamic linker looks every one up in libhkfoundation instead.
--     libhkfoundation's other exports (the other facades' functions) are
--     visible in the process's global scope: nothing else is.
-- A facade adds_deps("hkfoundation", {inherit = false}) itself.
rule("foundation.facade")
    on_load(function (target)
        target:set("kind", "shared")
        target:set("languages", "c11")
        -- No code worth debug symbols.
        target:set("symbols", "none")
        -- From the checked-in exports file: see foundation/facade.lua.
        local stub = import("foundation.facade").write_sources(target)
        target:add("files", stub)
    end)
    on_config(function (target)
        local impl = assert(target:dep("hkfoundation"), "%s: a facade depends on hkfoundation", target:name())
        local apple = target:is_plat("macosx", "iphoneos", "watchos")
        if apple then
            target:add("linkdirs", impl:targetdir())
            target:add("links", impl:basename())
            target:add("shflags", "-Wl,-reexported_symbols_list,"
                .. path.absolute(path.join(target:autogendir(), "exports")), {force = true})
            -- xmake links C on Apple platforms with clang++ and -lz: drop
            -- what a facade doesn't use (libc++, libz).
            target:add("shflags", "-Wl,-dead_strip_dylibs", {force = true})
        else
            target:add("shflags", "-Wl,--filter=" .. path.filename(impl:targetfile()),
                "-Wl,-soname," .. path.filename(target:targetfile()), {force = true})
        end
        -- libhkfoundation is beside it (xmake's own rpath handling drops
        -- the flag when cross-compiling: see foundation.rust).
        if has_config("install_rpath") then
            target:add("shflags", "-Wl,-rpath," .. (apple and "@loader_path" or "$ORIGIN"), {force = true})
        end
    end)
    after_install(function (target)
        -- xmake installs whatever is at the target's symbol file path, made
        -- by it or not: for libhkdb, the hkdb tool's hkdb.dSYM beside it.
        local symbols = target:symbolfile()
        if symbols then
            os.tryrm(path.join(target:libdir(), path.filename(symbols)))
        end
    end)
    after_build(function (target)
        -- install_rpath off (distribution packages): install names as
        -- installed, as foundation.rust does for Rust shared libraries.
        if has_config("install_rpath") or not target:is_plat("macosx", "iphoneos", "watchos") then
            return
        end
        local libdir = path.join(get_config("prefix"), get_config("libdir"))
        local file = target:targetfile()
        local impl = path.filename(target:dep("hkfoundation"):targetfile())
        os.vrunv("install_name_tool", {"-id", path.join(libdir, path.filename(file)),
            "-change", "@rpath/" .. impl, path.join(libdir, impl), file})
        os.vrunv("codesign", {"--force", "--sign", "-", file})
    end)
rule_end()

rule("foundation.noinstall")
    on_install(function (target) end)
    on_uninstall(function (target) end)
rule_end()

-- C tests: C11, warnings are errors. Without run paths (install_rpath off),
-- they find the build's libraries through the library path.
rule("foundation.ctest")
    on_load(function (target)
        target:set("kind", "binary")
        target:set("languages", "c11", "cxx17")
        target:add("cflags", "-Wall", "-Wextra", "-Werror")
        target:add("cxxflags", "-Wall", "-Wextra", "-Werror")
        target:set("default", false)
    end)
    on_config(function (target)
        if not has_config("install_rpath") then
            local name = target:is_plat("macosx", "iphoneos", "watchos") and "DYLD_LIBRARY_PATH" or "LD_LIBRARY_PATH"
            target:add("runenvs", name, path.absolute(target:targetdir()))
        end
    end)
rule_end()

-- Our xmake modules (foundation.crate: building crate packages).
add_moduledirs("xmake/modules")
includes("third_party/rust")
includes("libs/libhkdb", "libs/libhkmf", "libs/libbright", "libs/libhkl10n", "libs/libhkfoundation")
includes("crates/hkstring", "crates/hkdb", "crates/hkmf", "crates/bright", "crates/hkl10n")
includes("tools/hkdb", "tools/hkl10n-data")

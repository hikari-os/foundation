-- SPDX-License-Identifier: MPL-2.0

-- crates.io crates as xmake packages (third_party/rust): building one with
-- rustc in its package's on_install, and what its dependents read.
--
-- A crate package installs, under <installdir>/rust:
--   lib<crate>.rlib (or the proc macro's shared library);
--   src/, the crate's sources (for the IDE files, `xmake rust-ide`);
--   out/, its OUT_DIR, when it has one;
--   crate.lua, what dependents need (info() reads it).

import("lib.detect.find_tool")
import("utils.archive")

function infofile(installdir)
    return path.join(installdir, "rust", "crate.lua")
end

-- An installed crate: {crate, file, dirs (of every crate it uses, directly
-- or not: -L dependency=), and, for the IDE files: name, version, src,
-- root, edition, proc_macro, cfgs, env, deps ({extern, installdir})}. Nil
-- if `installdir` isn't a crate package's.
function info(installdir)
    local file = infofile(installdir)
    return os.isfile(file) and io.load(file) or nil
end

-- --extern and -L flags for crates `deps` ({extern, info} pairs).
function extern_flags(deps)
    local flags, seen = {}, {}
    for _, d in ipairs(deps) do
        table.insert(flags, "--extern=" .. d[1] .. "=" .. d[2].file)
        for _, dir in ipairs(table.join(path.directory(d[2].file), d[2].dirs)) do
            if not seen[dir] then
                seen[dir] = true
                table.insert(flags, "-Ldependency=" .. dir)
            end
        end
    end
    return flags
end

-- -Ldependency for crates' directories and everything below them (no
-- --extern): for linking crates a dependency names. `infos` are info
-- tables; `seen` (optional) holds the directories already given.
function dependency_flags(infos, seen)
    local flags = {}
    seen = seen or {}
    for _, i in ipairs(infos) do
        for _, dir in ipairs(table.join(path.directory(i.file), i.dirs)) do
            if not seen[dir] then
                seen[dir] = true
                table.insert(flags, "-Ldependency=" .. dir)
            end
        end
    end
    return flags
end

-- The package's on_install. `c` is the crate's crate_package{} (with its
-- build script's cfgs and private flag, third_party/rust/xmake.lua).
function install(package, c)
    local rustc = assert(find_tool("rustc"), "rustc not found").program
    local outdir = package:installdir("rust")
    os.tryrm(outdir)

    -- The .crate file: a gzipped tarball holding <name>-<version>/.
    local tmp = path.absolute("crate")
    os.tryrm(tmp)
    archive.extract(package:originfile(), tmp, {extension = ".tar.gz"})
    local unpacked = path.join(tmp, c.name .. "-" .. c.version)
    assert(os.isdir(unpacked), "%s: no %s/ in the .crate file", package:name(), path.filename(unpacked))
    local srcdir = path.join(outdir, "src")
    os.mkdir(outdir)
    os.mv(unpacked, srcdir)
    os.tryrm(tmp)

    local deps, dep_dirs, dirs = {}, {}, {}
    for _, d in ipairs(c.deps) do
        local dep = assert(package:dep(d[2]), "%s: no package dependency %s", package:name(), d[2])
        local i = assert(info(dep:installdir()), "%s: %s isn't an installed crate", package:name(), d[2])
        table.insert(deps, {d[1], i})
        table.insert(dep_dirs, {d[1], dep:installdir()})
        table.insert(dirs, path.directory(i.file))
        table.join2(dirs, i.dirs)
    end
    dirs = table.unique(dirs)

    local cfgs = {}
    for _, f in ipairs(c.features) do
        table.insert(cfgs, 'feature="' .. f .. '"')
    end
    table.join2(cfgs, type(c.cfgs) == "function" and c.cfgs(package) or c.cfgs)

    local env = {}
    if c.cargo_env then
        local major, minor, patch, pre = c.version:match("^(%d+)%.(%d+)%.(%d+)%-?(.*)$")
        env = {CARGO_PKG_NAME = c.name, CARGO_PKG_VERSION = c.version,
            CARGO_PKG_VERSION_MAJOR = major, CARGO_PKG_VERSION_MINOR = minor,
            CARGO_PKG_VERSION_PATCH = patch, CARGO_PKG_VERSION_PRE = pre,
            CARGO_CRATE_NAME = c.crate, CARGO_MANIFEST_DIR = srcdir}
    end
    if c.private then
        -- OUT_DIR/private.rs, as the crate's build.rs writes it.
        local build_rs = io.readfile(path.join(srcdir, "build.rs"))
        local private = assert(build_rs:match('const PRIVATE: &str = "\\\n(.-)";'),
            "%s: no PRIVATE constant in build.rs", package:name())
        local out = path.join(outdir, "out")
        os.mkdir(out)
        io.writefile(path.join(out, "private.rs"), (private:gsub("%$%$", c.version:match("^%d+%.%d+%.(%d+)"))))
        env.OUT_DIR = out
    end

    local argv = {"--crate-name", c.crate, "--edition", c.edition,
        "--crate-type", c.proc_macro and "proc-macro" or "rlib",
        "--out-dir", outdir,
        -- Distinct symbols for two builds of one crate (two versions, or
        -- host and target).
        "-C", "metadata=" .. package:buildhash():sub(1, 16),
        "--cap-lints=allow", "-Aunexpected_cfgs",
        -- Reproducible: no install path in the rlib or panic messages.
        "--remap-path-prefix=" .. srcdir .. "=" .. c.name .. "-" .. c.version}
    if package:is_debug() then
        table.join2(argv, {"-C", "opt-level=0", "-g"})
    else
        table.join2(argv, {"-C", "opt-level=3"})
    end
    if c.proc_macro then
        table.insert(argv, "--extern=proc_macro")
    end
    -- Cross-compiling: the toolchain's --target (rlibs aren't linked here;
    -- proc macros are host packages, never cross).
    if package:is_cross() then
        for _, toolchain in ipairs(package:toolchains() or {}) do
            table.join2(argv, table.wrap(toolchain:get("rcflags")))
        end
    end
    for _, cfg in ipairs(cfgs) do
        table.insert(argv, "--cfg=" .. cfg)
    end
    table.join2(argv, extern_flags(deps))
    table.insert(argv, path.join(srcdir, c.root))
    os.vrunv(rustc, argv, {envs = env})

    local file = os.files(path.join(outdir, "lib" .. c.crate .. ".*"))[1]
    assert(file, "%s: rustc wrote no library", package:name())
    local env_items = {}
    for name, value in pairs(env) do
        table.insert(env_items, name .. "=" .. value)
    end
    table.sort(env_items)
    io.save(infofile(package:installdir()), {
        crate = c.crate, file = file, dirs = dirs,
        name = c.name, version = c.version, src = srcdir, root = path.join(srcdir, c.root),
        edition = c.edition, proc_macro = c.proc_macro or false, cfgs = cfgs, env = env_items,
        deps = dep_dirs})
end

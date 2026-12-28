-- SPDX-License-Identifier: MPL-2.0

-- `xmake vendor-rust`: the crates.io crates third_party/rust/Cargo.toml
-- names, as xmake packages, for building without Cargo.
--
-- 1. Cargo resolves the package (`cargo metadata`, once per platform we
--    build for; Cargo.lock pins the versions). Cargo is only a resolver.
-- 2. third_party/rust/crates.lua gets one crate_package{...} per crate a
--    build needs (the package's normal dependencies, all the way down):
--    its version and Cargo.lock's sha256 (the package's source is the
--    .crate file), crate root, edition, features, dependencies (by the
--    name the dependent uses; proc macros marked host, built for the build
--    machine with what they use), whether it is a proc macro, and what it
--    needs of Cargo's environment.
-- 3. With --fetch=DIR, the .crate files are copied to DIR too (`cargo
--    fetch`, then Cargo's cache): the source for a hermetic build,
--    `xmake f --crate_dir=DIR`.
--
-- Build scripts are never run: third_party/rust/xmake.lua says what each
-- one would have done (its cfgs, and the files it would have written to
-- OUT_DIR), and refuses a crate with a build script it doesn't know.

import("core.base.json")
import("core.base.option")

local DIR = path.join(os.projectdir(), "third_party", "rust")

-- The platforms we build for, by xmake platform: Cargo's target triples.
local PLATFORMS = {
    macosx = {"aarch64-apple-darwin", "x86_64-apple-darwin"},
    linux = {"aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"},
}

function _cargo(argv)
    return os.iorunv("cargo", argv)
end

function _is_null(v)
    return v == nil or v == json.null
end

-- The resolved graph for one triple: packages and nodes by id, the root.
function _metadata(triple)
    local out = _cargo({"metadata", "--format-version", "1", "--manifest-path",
        path.join(DIR, "Cargo.toml"), "--filter-platform", triple})
    local m = json.decode(out)
    local packages, nodes = {}, {}
    for _, p in ipairs(m.packages) do
        packages[p.id] = p
    end
    for _, n in ipairs(m.resolve.nodes) do
        nodes[n.id] = n
    end
    return {packages = packages, nodes = nodes, root = m.resolve.root}
end

-- A node's normal (not build or dev) dependencies: {extern, id}.
function _normal_deps(node)
    local deps = {}
    for _, d in ipairs(node.deps) do
        for _, k in ipairs(d.dep_kinds) do
            if _is_null(k.kind) then
                table.insert(deps, {extern = d.name, id = d.pkg})
                break
            end
        end
    end
    table.sort(deps, function (a, b) return a.extern < b.extern end)
    return deps
end

-- The library target of a package (lib, rlib or proc-macro).
function _lib_target(p)
    for _, t in ipairs(p.targets) do
        for _, k in ipairs(t.kind) do
            if k == "lib" or k == "rlib" or k == "proc-macro" then
                return t, k == "proc-macro"
            end
        end
    end
end

function _has_build_script(p)
    for _, t in ipairs(p.targets) do
        for _, k in ipairs(t.kind) do
            if k == "custom-build" then
                return true
            end
        end
    end
    return false
end

-- Every id reachable from `ids` through normal dependencies.
function _closure(g, ids)
    local seen, stack = {}, table.copy(ids)
    while #stack > 0 do
        local id = table.remove(stack)
        if not seen[id] then
            seen[id] = true
            for _, d in ipairs(_normal_deps(g.nodes[id])) do
                table.insert(stack, d.id)
            end
        end
    end
    return seen
end

-- For one triple: id -> {host, target} (needed as host, as target crate).
function _needed(g)
    local roots = {}
    for _, d in ipairs(_normal_deps(g.nodes[g.root])) do
        table.insert(roots, d.id)
    end
    local all = _closure(g, roots)
    -- Proc macros run in the compiler: they and what they use are built for
    -- the host. Proc macros themselves are only ever that.
    local macros = {}
    for id in pairs(all) do
        local _, proc_macro = _lib_target(g.packages[id])
        if proc_macro then
            table.insert(macros, id)
        end
    end
    local host = _closure(g, macros)
    -- Target crates: reachable from the roots without passing through a
    -- proc macro.
    local target, stack = {}, table.copy(roots)
    while #stack > 0 do
        local id = table.remove(stack)
        local _, proc_macro = _lib_target(g.packages[id])
        if not target[id] and not proc_macro then
            target[id] = true
            for _, d in ipairs(_normal_deps(g.nodes[id])) do
                table.insert(stack, d.id)
            end
        end
    end
    local needed = {}
    for id in pairs(all) do
        needed[id] = {host = host[id] or false, target = target[id] or false}
    end
    return needed
end

-- What a crate is on one triple, comparable across triples.
function _shape(g, id)
    local node = g.nodes[id]
    local features = table.copy(node.features or {})
    table.sort(features)
    local deps = {}
    for _, d in ipairs(_normal_deps(node)) do
        table.insert(deps, {extern = d.extern, id = d.id})
    end
    return {features = features, deps = deps}
end

function _same(a, b)
    return json.encode(a) == json.encode(b)
end

-- Whether the crate's sources read Cargo's environment, or OUT_DIR.
function _env_use(dir)
    local cargo_env, out_dir = false, false
    for _, file in ipairs(os.files(path.join(dir, "src", "**.rs"))) do
        local text = io.readfile(file)
        if text:find('env!("CARGO_', 1, true) or text:find('env!( "CARGO_', 1, true) then
            cargo_env = true
        end
        if text:find('env!("OUT_DIR")', 1, true) then
            out_dir = true
        end
    end
    return cargo_env, out_dir
end

function _lua_string(s)
    return string.format("%q", s)
end

function _lua_list(items)
    local quoted = {}
    for _, s in ipairs(items) do
        table.insert(quoted, _lua_string(s))
    end
    return "{" .. table.concat(quoted, ", ") .. "}"
end

function main()
    local platforms = {}
    for plat in pairs(PLATFORMS) do
        table.insert(platforms, plat)
    end
    table.sort(platforms)

    -- Resolve for every triple; group by platform.
    local graphs, needed = {}, {}
    for _, plat in ipairs(platforms) do
        for _, triple in ipairs(PLATFORMS[plat]) do
            local g = _metadata(triple)
            graphs[triple] = g
            needed[triple] = _needed(g)
        end
    end
    local any = graphs[PLATFORMS[platforms[1]][1]]

    -- Every crate any triple needs: id -> {per platform: shape, host, target}.
    local crates = {}
    for _, plat in ipairs(platforms) do
        for _, triple in ipairs(PLATFORMS[plat]) do
            for id, use in pairs(needed[triple]) do
                local c = crates[id] or {plats = {}}
                crates[id] = c
                local shape = _shape(graphs[triple], id)
                local prev = c.plats[plat]
                if prev and not _same(prev.shape, shape) then
                    raise("vendor-rust: %s differs between %s's architectures: handle it by hand", id, plat)
                end
                c.plats[plat] = {shape = shape}
            end
        end
    end

    for id, c in pairs(crates) do
        local first
        for _, plat in ipairs(platforms) do
            local shape = c.plats[plat] and c.plats[plat].shape
            if not shape or (first and not _same(first, shape)) then
                raise("vendor-rust: %s differs between platforms: handle it by hand", id)
            end
            first = first or shape
        end
        c.shape = first
    end

    -- Package names: rust-<name>, with the version if two versions are
    -- needed.
    local by_name = {}
    for id in pairs(crates) do
        local p = any.packages[id]
        by_name[p.name] = (by_name[p.name] or 0) + 1
    end
    local function name_for(id)
        local p = any.packages[id]
        return "rust-" .. (by_name[p.name] > 1 and (p.name .. "-" .. p.version) or p.name)
    end
    local ids = table.keys(crates)
    table.sort(ids, function (a, b) return name_for(a) < name_for(b) end)

    -- Sources: Cargo.lock's checksums.
    local checksums, cur = {}, nil
    for line in io.lines(path.join(DIR, "Cargo.lock")) do
        local k, v = line:match('^(%w+) = "(.*)"$')
        if line == "[[package]]" then
            cur = {}
        elseif cur and k then
            cur[k] = v
            if k == "checksum" then
                checksums[cur.name .. "-" .. cur.version] = v
            end
        end
    end

    -- Old vendored sources.
    for _, dir in ipairs(os.dirs(path.join(DIR, "*"))) do
        if path.filename(dir):match("%-%d+%.%d+%.%d+") then
            print("removing %s (crates are packages now)", path.filename(dir))
            os.tryrm(dir)
        end
    end

    -- crates.lua.
    local lines = {
        "-- SPDX-License-Identifier: MPL-2.0",
        "",
        "-- Generated by `xmake vendor-rust` from Cargo.toml and Cargo.lock: don't edit.",
        "-- What each build script would have done: xmake.lua.",
        "",
    }
    for _, id in ipairs(ids) do
        local c = crates[id]
        local p = any.packages[id]
        local lib, proc_macro = _lib_target(p)
        local pkgdir = path.directory(p.manifest_path)
        local root = path.relative(lib.src_path, pkgdir)
        local cargo_env, out_dir = _env_use(pkgdir)
        local checksum = checksums[p.name .. "-" .. p.version]
        assert(checksum, "vendor-rust: %s-%s has no checksum in Cargo.lock (not from crates.io?)", p.name, p.version)
        local fields = {
            "target = " .. _lua_string(name_for(id)),
            "name = " .. _lua_string(p.name),
            "version = " .. _lua_string(p.version),
            "checksum = " .. _lua_string(checksum),
            "crate = " .. _lua_string((lib.name:gsub("-", "_"))),
            "root = " .. _lua_string(root),
            "edition = " .. _lua_string(p.edition),
        }
        if proc_macro then
            table.insert(fields, "proc_macro = true")
        end
        if _has_build_script(p) then
            table.insert(fields, "build_script = true")
        end
        if cargo_env then
            table.insert(fields, "cargo_env = true")
        end
        if out_dir then
            table.insert(fields, "out_dir = true")
        end
        table.insert(fields, "features = " .. _lua_list(c.shape.features))
        local deps = {}
        for _, d in ipairs(c.shape.deps) do
            local _, dep_macro = _lib_target(any.packages[d.id])
            table.insert(deps, string.format("{%s, %s%s}", _lua_string(d.extern), _lua_string(name_for(d.id)),
                dep_macro and ", host = true" or ""))
        end
        table.insert(fields, "deps = {" .. table.concat(deps, ", ") .. "}")
        table.insert(lines, "crate_package {")
        for _, f in ipairs(fields) do
            table.insert(lines, "    " .. f .. ",")
        end
        table.insert(lines, "}")
    end
    io.writefile(path.join(DIR, "crates.lua"), table.concat(lines, "\n") .. "\n")
    cprint("${color.success}%d crates", #ids)

    local fetch = option.get("fetch")
    if fetch then
        _cargo({"fetch", "--quiet", "--manifest-path", path.join(DIR, "Cargo.toml")})
        local cargo_home = os.getenv("CARGO_HOME") or path.join(os.getenv("HOME"), ".cargo")
        os.mkdir(fetch)
        for _, id in ipairs(ids) do
            local p = any.packages[id]
            local name = p.name .. "-" .. p.version .. ".crate"
            local file = os.files(path.join(cargo_home, "registry", "cache", "*", name))[1]
            assert(file, "vendor-rust: %s isn't in Cargo's cache after cargo fetch", name)
            os.cp(file, path.join(fetch, name))
        end
        cprint("${color.success}%d .crate files in %s", #ids, fetch)
    end
end

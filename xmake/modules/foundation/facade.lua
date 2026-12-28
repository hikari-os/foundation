-- SPDX-License-Identifier: MPL-2.0

-- The facades over libhkfoundation (foundation.facade in xmake.lua). Each
-- lists the functions it exports in its `exports` file, beside its
-- xmake.lua: one name per line; `#` starts a comment.

import("core.project.project")
import("lib.detect.find_tool")

local function _apple(target)
    return target:is_plat("macosx", "iphoneos", "watchos")
end

-- The names `facade` exports, from its exports file, in order.
function names(facade)
    local file = path.join(facade:scriptdir(), "exports")
    assert(os.isfile(file), "%s: no exports file (%s)", facade:name(), file)
    local list, seen = {}, {}
    for line in io.readfile(file):gmatch("[^\n]*") do
        local name = line:gsub("#.*", ""):trim()
        if name ~= "" then
            assert(name:match("^[%a_][%w_]*$"), "%s: %s is not a C name", file, name)
            assert(not seen[name], "%s: %s is listed twice", file, name)
            seen[name] = true
            table.insert(list, name)
        end
    end
    assert(#list > 0, "%s lists no functions", file)
    return list
end

local function _save(file, content)
    if not os.isfile(file) or io.readfile(file) ~= content then
        os.mkdir(path.directory(file))
        io.writefile(file, content)
    end
end

-- Writes the list as the linker takes it, into the facade's autogendir,
-- and returns the C file to compile. Apple: the names with ld64's leading
-- underscores, for -reexported_symbols_list, and a C file naming them (so
-- a changed list relinks). ELF: a placeholder definition of each, which
-- nothing calls: the dynamic linker finds the name in the filtee
-- (libhkfoundation) first.
function write_sources(facade)
    local list = names(facade)
    local stub = {"/* Written by xmake (foundation.facade) from " .. facade:name() .. "'s exports file. */"}
    if _apple(facade) then
        local exports = {}
        for _, name in ipairs(list) do
            table.insert(stub, "/* " .. name .. " */")
            table.insert(exports, "_" .. name)
        end
        table.insert(stub, "extern int hk_facade_placeholder;")
        _save(path.join(facade:autogendir(), "exports"), table.concat(exports, "\n") .. "\n")
    else
        for _, name in ipairs(list) do
            table.insert(stub, "void " .. name .. "(void) {}")
        end
    end
    local file = path.join(facade:autogendir(), "facade.c")
    _save(file, table.concat(stub, "\n") .. "\n")
    return file
end

-- The names a shared library exports.
local function _exports(target, file)
    local nm = assert(find_tool("nm"), "nm not found").program
    local out = os.iorunv(nm, _apple(target) and {"-gU", file} or {"-D", "--defined-only", file})
    local list = {}
    for line in out:gmatch("[^\n]+") do
        local kind, name = line:match("^%x*%s+(%u)%s+(%S+)$")
        if kind and kind ~= "U" then
            table.insert(list, _apple(target) and (name:gsub("^_", "")) or name)
        end
    end
    return list
end

-- Checks the facades' lists against what `impl` (the hkfoundation target)
-- exports: each export in exactly one list, each name listed exported.
function check(impl)
    local owner = {}
    for _, t in pairs(project.targets()) do
        if t:rule("foundation.facade") then
            for _, name in ipairs(names(t)) do
                assert(not owner[name], "%s is in both %s's and %s's exports", name, owner[name] or "", t:name())
                owner[name] = t:name()
            end
        end
    end
    local exported, unlisted, missing = {}, {}, {}
    for _, name in ipairs(_exports(impl, impl:targetfile())) do
        exported[name] = true
        if not owner[name] then
            table.insert(unlisted, name)
        end
    end
    for name, facade in pairs(owner) do
        if not exported[name] then
            table.insert(missing, name .. " (" .. facade .. ")")
        end
    end
    table.sort(unlisted)
    table.sort(missing)
    assert(#unlisted == 0, "libhkfoundation exports what no facade's exports file lists: %s",
        table.concat(unlisted, ", "))
    assert(#missing == 0, "exports files list what libhkfoundation doesn't export: %s",
        table.concat(missing, ", "))
end

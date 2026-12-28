-- SPDX-License-Identifier: MPL-2.0

-- Cross-compiling for Linux (glibc) with clang and lld, from any host:
--
--   xmake f -p linux -a arm64 --toolchain=linux-clang
--
-- - clang, lld and llvm-ar: from LLVM_ROOT (environment; the directory with
--   bin/clang, bin/ld.lld, bin/llvm-ar) if set. Else the newest matched set
--   (the same suffix on all three) on PATH or in MacPorts' or Homebrew's
--   directories: clang-mp-21 (MacPorts), clang-21 (Debian, Ubuntu), or
--   unsuffixed (Homebrew's llvm, others). Apple's clang has no lld, so on
--   macOS an unsuffixed clang counts only with ld.lld beside it.
-- - The sysroot: the linux_sysroot option, default
--   target/sysroots/<clang triple> (tools/debian-sysroot.sh builds one).
-- - rustc's std for the target: rustup target add <rust triple>.
--
-- rustc links through clang, with the same target, sysroot and linker as
-- C, so Rust and C link alike (xmake's Rust support leaves rustc's default
-- linker, cc, which is the host's).
toolchain("linux-clang")
    set_kind("standalone")
    set_description("Linux (glibc): clang and lld, with a sysroot")

    -- Defaults for xmake's toolchain check, which runs before on_load;
    -- on_load points them into LLVM_ROOT when it is set.
    set_toolset("cc", "clang")
    set_toolset("ld", "clang")
    set_toolset("sh", "clang")
    set_toolset("ar", "llvm-ar")
    set_toolset("rc",   "rustc")
    set_toolset("rcld", "rustc")
    set_toolset("rcsh", "rustc")
    set_toolset("rcar", "rustc")

    on_check(function (toolchain)
        return true
    end)

    on_load(function (toolchain)
        -- clang, lld and llvm-ar of one LLVM: {clang =, lld =, ar =} (paths).
        local function llvm_tools()
            local root = os.getenv("LLVM_ROOT")
            if root and root ~= "" then
                local tools = {clang = path.join(root, "bin", "clang"), lld = path.join(root, "bin", "ld.lld"),
                    ar = path.join(root, "bin", "llvm-ar")}
                for _, file in pairs(tools) do
                    assert(os.isexec(file), "linux-clang: LLVM_ROOT has no %s", file)
                end
                return tools
            end
            local dirs = path.splitenv(os.getenv("PATH") or "")
            table.join2(dirs, {"/opt/local/bin", "/opt/homebrew/opt/llvm/bin", "/usr/local/opt/llvm/bin"})
            -- Candidates by suffix, newest version first; unsuffixed last.
            local best, best_version
            for _, dir in ipairs(dirs) do
                for _, clang in ipairs(os.files(path.join(dir, "clang*"))) do
                    local suffix = path.filename(clang):match("^clang(%-mp%-%d+)$") or path.filename(clang):match("^clang(%-%d+)$")
                        or (path.filename(clang) == "clang" and "")
                    if suffix then
                        local tools = {clang = clang, lld = path.join(dir, "ld.lld" .. suffix), ar = path.join(dir, "llvm-ar" .. suffix)}
                        if os.isexec(tools.lld) and os.isexec(tools.ar) then
                            local version = tonumber(suffix:match("(%d+)$")) or 0
                            if not best or version > best_version then
                                best, best_version = tools, version
                            end
                        end
                    end
                end
            end
            assert(best, "linux-clang: no clang with lld and llvm-ar beside it (clang-mp-N, clang-N or clang); install LLVM or set LLVM_ROOT")
            return best
        end

        -- (clang's triple, rustc's)
        local triples = {
            arm64   = {"aarch64-linux-gnu", "aarch64-unknown-linux-gnu"},
            aarch64 = {"aarch64-linux-gnu", "aarch64-unknown-linux-gnu"},
            x86_64  = {"x86_64-linux-gnu",  "x86_64-unknown-linux-gnu"}}
        local triple = triples[toolchain:arch()]
        assert(triple, "linux-clang: no target triple for the architecture %s", toolchain:arch())
        local tools = llvm_tools()
        local sysroot = get_config("linux_sysroot")
        if not sysroot or sysroot == "" then
            sysroot = path.join(os.projectdir(), "target", "sysroots", triple[1])
        end
        assert(os.isdir(path.join(sysroot, "usr", "include")),
            "linux-clang: no sysroot in %s: build one (tools/debian-sysroot.sh) or set linux_sysroot", sysroot)

        -- name@path: xmake knows a tool by its program name, which a
        -- suffixed one (clang-mp-21) isn't.
        toolchain:set("toolset", "cc", "clang@" .. tools.clang)
        toolchain:set("toolset", "ld", "clang@" .. tools.clang)
        toolchain:set("toolset", "sh", "clang@" .. tools.clang)
        toolchain:set("toolset", "ar", "llvm-ar@" .. tools.ar)

        -- --ld-path: the linker by path, since a suffixed one isn't what
        -- -fuse-ld=lld looks for.
        local target, root, ld = "--target=" .. triple[1], "--sysroot=" .. sysroot, "--ld-path=" .. tools.lld
        toolchain:add("cxflags", target, root)
        toolchain:add("ldflags", target, root, ld)
        toolchain:add("shflags", target, root, ld)

        toolchain:add("rcflags", "--target=" .. triple[2])
        for _, flags in ipairs({"rcldflags", "rcshflags"}) do
            toolchain:add(flags, "-Clinker=" .. tools.clang, "-Clink-arg=" .. target,
                "-Clink-arg=" .. root, "-Clink-arg=" .. ld)
        end
    end)
toolchain_end()

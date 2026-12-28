-- SPDX-License-Identifier: MPL-2.0

-- bright is the runtime crate. It implements libbright's C API, and
-- libs/libbright is what exports it as a shared library.
add_requires("rust-libc", "rust-crossbeam-deque")
target("bright-rs")
    set_kind("static")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/lib.rs")
    set_values("rust.cratename", "bright")
    add_deps("hkdb-rs", "hkmf-rs", "hkstring")
    add_packages("rust-libc", "rust-crossbeam-deque")
    -- The system registry and cache directories are compiled in through
    -- option_env!. They follow the install layout unless the options in the
    -- top-level xmake.lua set them.
    on_load(function (target)
        local prefix = get_config("prefix")
        local function setting(name, default)
            local value = get_config(name)
            return (value and value ~= "") and value or default
        end
        local localstatedir = setting("localstatedir", prefix == "/usr" and "/var" or path.join(prefix, "var"))
        target:add("values", "rust.env",
            "HKRT_SYSTEM_REGISTRY_DIR=" .. setting("hkrt_system_registry_dir",
                path.join(prefix, get_config("libdir"), "hkrt", "registry.d")),
            "HKRT_SYSTEM_CACHE_DIR=" .. setting("hkrt_system_cache_dir",
                path.join(localstatedir, "cache", "hkrt")))
        local tuple = get_config("hkrt_tuple")
        if tuple and tuple ~= "" then
            target:add("values", "rust.env", "HKRT_TUPLE=" .. tuple)
        end
    end)
target_end()

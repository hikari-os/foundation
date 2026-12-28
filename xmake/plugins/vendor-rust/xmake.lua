-- SPDX-License-Identifier: MPL-2.0

-- `xmake vendor-rust`: the crates third_party/rust/Cargo.toml names, as packages.
task("vendor-rust")
    set_category("plugin")
    on_run("main")
    set_menu {
        usage = "xmake vendor-rust [--fetch=DIR]",
        description = "Resolve third_party/rust/Cargo.toml's crates into crates.lua (their xmake packages).",
        options = {
            {nil, "fetch", "kv", nil, "Also copy the crates' .crate files to this directory (for --crate_dir)."}
        }
    }
task_end()

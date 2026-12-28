-- SPDX-License-Identifier: MPL-2.0

-- `xmake rust-ide`: the Rust IDE files, from the targets the build has.
task("rust-ide")
    set_category("plugin")
    on_run("main")
    set_menu {
        usage = "xmake rust-ide [options]",
        description = "Write the Rust IDE files: Cargo manifests beside the crates, and rust-project.json.",
        options = {
            {nil, "manifests",    "k", nil, "Write only the Cargo manifests."},
            {nil, "rust-project", "k", nil, "Write only rust-project.json."}
        }
    }
task_end()

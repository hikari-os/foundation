-- SPDX-License-Identifier: MPL-2.0

-- hkl10n-data turns ICU4X data (the postcard directory icu4x-datagen
-- writes) into the .hkdb file libhkl10n reads. Packagers run it; the build
-- doesn't.
add_requires("rust-icu_provider")
target("hkl10n-data")
    set_kind("binary")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/main.rs")
    add_deps("hkdb-rs")
    add_packages("rust-icu_provider")
target_end()

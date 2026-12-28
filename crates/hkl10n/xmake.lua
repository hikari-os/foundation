-- SPDX-License-Identifier: MPL-2.0

-- hkl10n handles locales, messages and Unicode text, built on ICU4X. It is
-- the crate behind the C API that libhkl10n exports (libs/libhkl10n), and
-- it uses the localized strings and main bundle from libbright (the crate
-- bright).

-- The crates libhkl10n and its benchmark use (third_party/rust).
add_requires("rust-libc", "rust-fixed_decimal", "rust-icu_locale_core", "rust-icu_locale",
    "rust-icu_locale_fallback", "rust-icu_provider", "rust-icu_provider_blob", "rust-icu_normalizer",
    "rust-icu_casemap", "rust-icu_segmenter", "rust-icu_plurals", "rust-icu_decimal")

target("hkl10n-rs")
    set_kind("static")
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("src/lib.rs")
    set_values("rust.cratename", "hkl10n")
    add_deps("bright-rs", "hkdb-rs", "hkstring")
    add_packages("rust-libc", "rust-fixed_decimal", "rust-icu_locale_core", "rust-icu_locale",
        "rust-icu_locale_fallback", "rust-icu_provider", "rust-icu_normalizer", "rust-icu_casemap",
        "rust-icu_segmenter", "rust-icu_plurals", "rust-icu_decimal")
target_end()

-- The data benchmark (bench/main.rs). Not built by default.
target("hkl10n-bench")
    set_kind("binary")
    set_default(false)
    add_rules("foundation.rust", "foundation.noinstall")
    add_files("bench/main.rs")
    add_deps("hkdb-rs")
    add_packages("rust-libc", "rust-icu_locale_core", "rust-icu_locale_fallback", "rust-icu_provider",
        "rust-icu_provider_blob", "rust-icu_plurals", "rust-icu_decimal")
    add_rpathdirs("@loader_path")
target_end()

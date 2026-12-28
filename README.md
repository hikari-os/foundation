# foundation

The base libraries of hkrt, Hikari OS's component runtime: C libraries,
written in Rust, that everything else builds on.

| Library | What it is | Header |
|---|---|---|
| libbright | The runtime: objects, strings, errors, values, async I/O, activation | `hkrt.h` |
| libhkdb | `.hkdb`, immutable files of keys and values (registries, caches, string tables) | `hkdb.h` |
| libhkmf | `.hkmf`, compiled manifests | `hkmf.h` |
| libhkl10n | Locales, MessageFormat 2 messages, normalization, case mapping, localized strings | `hkl10n.h` |

Each installs a pkg-config file (`libbright.pc`, ...). The C APIs are
stable: an exported function never changes, and a changed one gets a new
name.

## Building

[mise](https://mise.jdx.dev) installs the pinned Rust and xmake:

```sh
mise run build      # xmake build
mise run test       # the C tests, then the Rust tests
mise run clippy     # lints and formatting
```

Release builds: `mise exec -- xmake f -m release`, then `mise run build`.
`mise exec -- xmake f --help` lists the options (prefix, library
directory, registry and cache directories, cross-compiling to Linux).

libhkl10n's locale data isn't in this repository. Each
[release](https://github.com/hikari-os/foundation/releases) has it for
every CLDR locale, or `mise run l10n:data` makes it with icu4x-datagen;
pass the file with `xmake f --l10n_data=<file>` to install it. Without
it, libhkl10n has only root-locale behaviour. Releases also have the
crates.io crates foundation builds, for building offline:
`xmake g --network=private`, then `xmake f --crate_dir=<dir>`.

`mise exec -- xmake install` installs into the configured prefix. For
distribution packages, configure with `--install_rpath=n` and install with
`DESTDIR` set.

## Layout

- `crates/`: the code, one Rust crate per library (and `hkstring`, the
  string layout they share).
- `libs/libhkfoundation`: links the crates into one private shared
  library, so the process has one copy of Rust's standard library.
- `libs/lib*`: the public libraries, which re-export the functions listed
  in their `exports` files from libhkfoundation, and their C tests.
- `include/`: the public headers.
- `tools/`: `hkdb` (inspect and edit `.hkdb` files), `hkl10n-data`
  (writes locale data), `debian-sysroot.sh` (cross builds).
- `.mise/tasks`: what CI runs (`mise run ci`), locale data (`l10n:*`) and
  releases (`release:*`, [RELEASING.md](RELEASING.md)); `mise tasks`
  lists them. `.github/workflows` only calls these.
- `third_party/rust`: the crates.io dependencies, built by xmake without
  Cargo.

## License

foundation is licensed under the [Mozilla Public License 2.0](LICENSE).
The public headers in `include/` are licensed under either the
[MIT license](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at
your option, so that code using them can be under any license.

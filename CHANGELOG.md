# Changelog

foundation's releases, newest first: written by git-cliff from the
commits (the task release:prepare), then edited in the release pull
request. Versions follow [Semantic Versioning](https://semver.org);
before 1.0, a minor version may change file formats and add or change
APIs. A library's C ABI is separate: an exported function never changes,
and a changed one gets a new name. Patch releases are made on release/X.Y
branches and listed in their changelogs (RELEASING.md).

## [0.1.0] - 2026-12-28

### Features

- **hkdb:** Add libhkdb, the .hkdb file format
- **hkdb:** Add the hkdb tool, for looking at and changing .hkdb files
- **hkmf:** Add libhkmf, for reading compiled manifests
- **bright:** Add libbright, the runtime's ABI
- **bright:** Add thread pools, buffers and the reactor
- **bright:** Add activation, the registry and manifests
- **hkl10n:** Add libhkl10n: locales, messages and text, on ICU4X
- **hkl10n:** Render localized strings from bundles' string tables

### Documentation

- Add a README

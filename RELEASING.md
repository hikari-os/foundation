# Releasing foundation

The work is in mise tasks (`.mise/tasks/release`, `mise tasks` lists
them); the workflows in `.github/workflows` set up mise and call them, so
each step can be run and rehearsed locally.

## Branches

- `main` is the next minor version: features, file format changes, new
  exports. Pull requests are rebase-merged: each commit lands as it is
  and is a changelog entry, so each must be a Conventional Commit (CI
  checks, with `ci:commits`).
- `release/X.Y` maintains the X.Y releases: patch versions only, from
  fixes. It starts at the `vX.Y.0` tag when X.Y.0 is released. A
  distribution, or a Hikari OS release, stays on one of these for its
  cycle. Pull requests into it are rebase-merged, so backported commits
  keep their `(cherry picked from commit …)` line.

CI checks a release branch against its `vX.Y.0` (`mise run
release:check-branch release/X.Y`): no feature or breaking commits, the
same exported functions, unchanged test fixtures (so unchanged file
formats), the same ICU4X minor version (so released locale data keeps
working), and the same crates.io crates with patch updates only.

## Releasing

Each branch has a release pull request, `chore(release): X.Y.Z`, kept up
to date by `release:pr` (`release-pr.yml`) whenever the branch gets a
`feat`, `fix` or `perf` commit (or a breaking change, on `main`):

- `release:prepare` picks the version: on `main` the next minor version
  (after 1.0, the next major one for a breaking change), on `release/X.Y`
  the next patch version. It sets it in `xmake.lua` and adds the
  release's section to `CHANGELOG.md`, written by git-cliff
  (`cliff.toml`) from the commits. `mise run release:prepare --dry-run`
  previews it.
- Edit the pull request as you like: the changelog's wording, anything
  else the release needs. Once you have pushed to it, it is no longer
  regenerated; close it to start over.
- Merging it releases: `release:tag` (`release-tag.yml`) tags the merge
  `vX.Y.Z`, and for X.Y.0 starts `release/X.Y` and its backport label.
  The tag runs `release.yml`.

`release.yml` runs `release:check-tag` (the tag against `xmake.lua` and
`CHANGELOG.md`), then CI, then `release:dist` and `release:publish`, which
publish a GitHub release with:

- `foundation-X.Y.Z.tar.xz`, the source;
- `foundation-X.Y.Z-crates.tar.xz`, the crates.io crates it builds, for
  building offline (`xmake g --network=private`, then
  `xmake f --crate_dir=<the unpacked directory>`; `release:dist` checks
  that the source builds from these alone);
- `hkl10n-data-X.Y.Z.hkdb.xz`, libhkl10n's locale data for every CLDR
  locale, made with `l10n:data` and tested;
- `SHA256SUMS`, and build provenance for each file
  (`gh attestation verify <file> --repo hikari-os/foundation`).

`mise run release:dist X.Y.Z HEAD` makes and checks the same files
locally, in `dist/`. A tag pushed by hand (`git tag -s vX.Y.Z`) publishes
the same way, after the same checks.

If `release.yml` fails, fix the problem and run it again from the
Actions tab, or delete the tag and the GitHub release and push the tag
again. Once a release is published, don't move its tag: release a new
version.

## Backports

Fix on `main` first. Then label the pull request `backport release/X.Y`
(before or after merging): `backport.yml` cherry-picks its commit onto
that branch and opens a pull request with the same title. If the
cherry-pick conflicts, it says so on the original pull request; then
backport by hand:

```sh
git switch -c backport-<N>-to-release/X.Y origin/release/X.Y
git cherry-pick -x <commit>   # resolve, then git cherry-pick --continue
git push origin HEAD          # and open a pull request into release/X.Y
```

A fix that only applies to an old version goes to its branch directly.

When a branch is started, add a Dependabot entry for it
(`.github/dependabot.yml`, `target-branch: release/X.Y`). When its
maintenance ends, say so in its last release's notes, delete its backport
label, and remove the Dependabot entry.

## Versions

- SemVer. Before 1.0, a minor version may change file formats and add or
  change APIs; patch versions only fix things.
- 1.0 is when the ABI and formats are declared stable; the libraries'
  SONAMEs get versions then.
- The locale data must be made with the ICU4X version in
  `third_party/rust/Cargo.lock` (`mise run l10n:data --icu4x-version`);
  `l10n:data` checks that its icu4x-datagen matches. The CLDR version is
  `mise run l10n:data --cldr-version`.

## Setting up the repository

The workflows act as the organization's GitHub App, `hikari-os-release`
(https://github.com/apps/hikari-os-release), because pull requests, pushes
and tags made with a workflow's own token don't start other workflows. It
is shared by the organization's repositories:

- **Permissions:** Contents, Pull requests and Issues (for labels) read
  and write, Metadata read; no webhook. Not Workflows, so it can't change
  `.github/workflows`: a backport that touches them is made by hand.
- **Installation:** only on the repositories that release with it.
- **Credentials:** the organization variable `RELEASE_APP_CLIENT_ID` (the
  app's client ID) and secret `RELEASE_APP_PRIVATE_KEY`, each visible only to those repositories. The
  workflows mint a token per job, scoped to their own repository. To add a
  repository, install the app on it and add it to both (`gh variable set`
  and `gh secret set` with `--org hikari-os --visibility selected
  --repos ...`). To rotate the key, generate a new one in the app's
  settings, set the secret, and delete the old key.
- **Later, with more maintainers:** move the key into a `release`
  environment limited to `main` and `release/*`, so other branches' jobs
  can't read it.

Rulesets (Settings → Rules):

- `main`: pull requests required, rebase merges only, CI required.
- `release/*`: pull requests required, rebase merges only, CI required
  (including "only fixes on a release branch"); the app may create these
  branches.
- Tags `v*`: only the app (and admins) may create them; nobody may update
  or delete them.

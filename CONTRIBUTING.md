# Contributing to Swiftlet

Every change reaches `main` through a pull request that belongs to an
[issue](https://github.com/jmishra01/Swiftlet/issues). [Issue 134](https://github.com/jmishra01/Swiftlet/issues/134) lists
what is being worked on and what is planned.

## Bug fixes

1. Open an issue with the label `bug`. It says what goes wrong, in which version, and has a small grammar and text that show it.
2. Fix it on `main` first, with a test that fails without the fix.
3. Add an entry under **Fixed** in the changelog, in the same pull request.
4. If a version that is already released has the bug, copy the fix to its release branch as described below.

## Release branches

New features and everything else go to `main`, which becomes the next version. From 0.12 on, each release line has a branch of
its own for bug fixes, named after its first two numbers: 0.12.0, 0.12.1 and so on are tags on `release/0.12`.

| Branch | Takes | Becomes |
|---|---|---|
| `main` | features, speedups, fixes, documentation | the next version, such as 0.15.0 |
| `release/0.14` | only fixes | 0.14.1 and later |
| `release/0.13` | only fixes | 0.13.1 and later |
| `release/0.12` | only fixes | 0.12.1 and later |

- The branch starts at the line's first tag: `git push origin 'v0.12.0^{commit}:refs/heads/release/0.12'`.
- A fix goes to `main` first. Then copy its commits to each line that needs it, in a pull request whose base is that release
  branch: `git switch -c fix-short-name-0.12 origin/release/0.12`, then `git cherry-pick -x <commit on main>`. Copy the commits
  of the fix, not the merge commit.
- A bug that `main` doesn't have is fixed on the release branch directly; the pull request says why `main` doesn't need it.
- `main` is never merged into a release branch, nor a release branch into `main`. After a fix release, its changelog section is
  copied to `main`, and the entries it contains are removed from **Unreleased** there.
- A release branch stays when its line ends, and takes no more fixes.

## The changelog

A change that users notice adds an entry under `### Unreleased` at the top of [`CHANGELOG.md`](CHANGELOG.md), in the same pull
request. Create that section if it is missing.

- Put it under **Added**, **Changed**, **Performance** or **Fixed**. Breaking changes go under **Changed** and say what users have
  to do.
- Say in one or two sentences what users notice. Leave causes and tests to the pull request.
- End it with a link to the issue: `([#12](https://github.com/jmishra01/Swiftlet/issues/12))`.

A release renames the section to its version and date, and starts it with a short summary.

## Version numbers

The crates `swiftlet` and `swiftlet-macros`, the Python package and the npm package share one version, `first.second.third`,
and are raised together even if one of them has no changes. The entries under `### Unreleased` decide which number the next
release raises; the numbers after it start again at 0.

| Raise | When the release has | Example |
|---|---|---|
| first | from 1.0.0 on: a change that breaks a promise in [`STABILITY.md`](STABILITY.md) | 1.4.2 to 2.0.0 |
| second | new features or a newer minimum Rust version; before 1.0.0 also breaking changes | 0.11.0 to 0.12.0 |
| third | only fixes, speedups and documentation | 0.12.0 to 0.12.1 |

The crate `re-parser` has its own version, which is raised only when that crate changes.

## Releasing a version

1. Open an issue for the release. Look through the changes since the last tag and choose the number from the table above.
2. Open a pull request that sets the version and completes the changelog. Its base is `main` for a new line, and the release
   branch for a fix release. The version is in the `Cargo.toml` of the workspace and of each package, where `swiftlet` is also
   named as a dependency, and in `swiftlet-js/package.json`.
3. After the merge, publish a GitHub release with a new tag such as `v0.12.1` on that branch. This uploads the crates, the Python
   package and the npm package.
4. If a newer line is already released, publish with `gh release create v0.12.1 --target release/0.12 --latest=false`, so that
   GitHub keeps showing the newer version as the latest. The npm workflow does the same for npm by itself.
5. For a new line, create its release branch and add it to the table of release branches.

## Before you open a pull request

```bash
make format-rust
make check-rust
make test-python   # after `make build-python-extension`, if the Python package changes
```

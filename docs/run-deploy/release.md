# Release

## Commands
| Key | Command |
|---|---|
| `lockfile` | `cargo check` |
| `tag` | `git tag -a vPASTE_VERSION -m "bookserver PASTE_VERSION"` |
| `push-tag` | `git push origin vPASTE_VERSION` |
| `delete-tag` | `git tag -d vPASTE_VERSION && git push origin --delete refs/tags/vPASTE_VERSION` |

## Deploy
1. The app repository's default branch holds the admin page this release is to ship, and its CI run is green: the release builds the page from that branch.
2. Raise `version` in `Cargo.toml`, bring `Cargo.lock` in line — [`lockfile`](#commands) — and commit both: the workflow builds with `--locked` and stops on a lock file that disagrees. The first release keeps `0.1.0`.
3. Tag that commit — [`tag`](#commands) — and push the tag — [`push-tag`](#commands). `PASTE_VERSION` is `Cargo.toml`'s `version`, such as `0.1.0`.
4. Watch the run on the repo's GitHub page, Actions → Release: three test jobs, `audit`, which fails on a crate in `Cargo.lock` with a RustSec advisory — `cargo audit` in [commands.md](../commands.md) names it and the fixed version — and `page`, which builds the admin page; then three package jobs, then `release`, which refuses a tag that isn't `v` and `Cargo.toml`'s version.
5. Under Releases, the draft named after the tag holds `bookserver-server-<version>-macos-universal.zip`, `-windows-x64.zip` and `-linux-x64.tar.gz`, each with the admin page in `admin/`; its notes start with the app commit the page was built from. Try them before anyone else can: 85's hand checks, and the Docker image built from the Linux download ([docker.md](docker.md) step 9).
6. Publish it: the draft's Edit → Publish release. The notes may change, but their first line, naming the app commit, stays.
7. Publishing starts Actions → Docker: it builds the image from the Linux download, checks that it answers and stops on `SIGTERM`, and pushes `ghcr.io/hendrikdoludda/bookserver` as `<version>` and `latest`. The first time only, make it public: your GitHub profile → Packages → bookserver → Package settings → Change visibility → Public.
8. A red run or a bad draft: delete the draft on the Releases page and the tag — [`delete-tag`](#commands), which leaves the commit alone — then fix, commit, and start again at step 3.

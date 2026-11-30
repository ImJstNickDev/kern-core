<img src="docs/brand/kern.svg" width="58" alt="">

# Kern

Install a utility from a Git repository and choose what it follows. One package can follow `main` while another stays on a release from the same repository. A change to a sibling package leaves both installations alone.

Kern runs on Linux, keeps its state under your XDG directories, and starts with an empty store. Install the binary with a recent stable Rust toolchain and Git.

```sh
cargo install --locked --path .
kern
```

## Try hello

```sh
kern repo add official https://github.com/ImJstNickDev/kern-utilities.git --auth public
kern search hello
kern install official/hello --release
kern hello World
printf 'through the pipe\n' | kern run official/hello -- --stdin
```

Review the repository origin and UUID when adding it. In a script, use `--trust --yes` for this step and `--yes` to accept later changes. Installing a utility gives its publisher code execution with your account's permissions. Manifest permission fields describe what the author expects the utility to do.

## Choose a revision

```sh
kern track official/hello --branch main
kern updates --refresh
kern update official/hello
kern rollback official/hello
kern unpin official/hello
kern track official/hello --version 1.0.0
```

A branch update compares the complete package directory in Git, including executable bits. A release records the version, tag and peeled commit. Where the publisher supplies an archive, select it with `--distribution artifact`. Kern checks its SHA-256 and size before activation.

Rollback selects a previous local activation and puts it on hold. Package data stays in place. `kern uninstall official/hello` preserves that data. An explicit `--purge` also removes the utility's managed configuration, data, state and cache.

## Sources

| Source | Add command |
| --- | --- |
| Committed local repository | `kern repo add lab /absolute/path/to/repo --auth local` |
| SSH | `kern repo add work git@github.com:OWNER/REPO.git --auth ssh` |
| Private GitHub over HTTPS | `kern repo add work https://github.com/OWNER/REPO.git --auth gh` |

For SSH, configure your key and verify the host key before adding the source. For GitHub CLI, sign in with `gh auth login`. To download GitHub release assets from an SSH or public source, add `--asset-auth gh` when approving the source. The `gh` Git transport enables that provider by default. Use `kern repo doctor work` to check access. An installed utility can run while its source is unavailable.

## Terminal and automation

Start `kern tui` for the store. Use the on-screen shortcuts to navigate and review a change. `kern expose official/hello` creates a launcher in your user bin directory. Set `KERN_BIN_DIR` to an absolute path to choose another directory. Generate completions with `kern completion fish`, `bash` or `zsh`.

```sh
kern --json list
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"system.capabilities"}' | kern api serve --stdio
```

Kern ships a Rust library, a CLI and a newline-framed JSON-RPC server. Each opens the same SQLite database. Rust consumers can import `kern_core::native` for typed package queries, selectors, plans and approvals. Run `cargo doc --open` for a working example. The server listens on its own stdin and writes responses on stdout. See the [protocol](docs/protocol.md) for a transaction example.

For broken launchers, missing dependencies or a damaged database, consult the [diagnostic and restore procedure](docs/recovery.md).

## Publish a package

```sh
kern dev init counter --path packages/counter
kern dev validate packages/counter
kern dev run packages/counter -- --help
kern dev pack packages/counter --output counter.tar.gz
```

The [schemas](schemas) describe the registry, index and manifest fields. The manifest names an executable inside the package. The directory is the unit of distribution and must contain the files it needs. To publish a Git release, tag a commit containing the payload, run `kern dev repo index packages/counter --tag counter/v0.1.0` and commit the updated index. The tag and the catalog update belong to separate commits.

Both indexing and registry validation inspect the payload at its exact Git tag, including executable modes. Repeating an index operation verifies the recorded release and preserves its entry. For an asset-only release, the tag establishes provenance and the archive supplies the runnable payload. `kern dev repo validate . --asset-dir ./dist` verifies local archives named in the catalog and also recognizes verified-size, content-addressed copies in the Kern cache. The report lists each checked and unchecked asset by package, tag, platform, name and SHA-256. A registry export without Git metadata also lists unchecked tags. These publisher commands work offline.

`kern dev pack` returns the compressed archive's `sha256` and byte `size`, plus `payload_sha256_v1` for the unpacked file paths, executable bits and contents. The installer records that payload digest and `kern doctor` verifies it. Packing and installing use the same configured compressed size, extracted size and file count limits.

`compatibility.kern` follows Cargo-style version requirements. Use commas for conjunctions, for example `>=0.1.0, <2.0.0`. Accepted forms include exact and comparison operators (`=, >, >=, <, <=`), caret (`^0.2.1`), tilde (`~1.2`) and wildcards (`1.*` or `*`). A bare `1.2.3` means `^1.2.3`. Whitespace-only conjunctions, `||` alternatives and hyphen ranges are rejected. A prerelease build of Kern matches only when a comparator names a prerelease with the same major, minor and patch. For example, `>=1.0.0-rc.1, <2` accepts `1.0.0-rc.2` and rejects `1.1.0-rc.2`. [Version requirement syntax](https://docs.rs/semver/1.0.28/semver/struct.VersionReq.html)

Run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked --all-targets` before submitting a change. The [design decisions](docs/design/decisions.md) record the clarifications to the [original specification](docs/design/specification.md).

The [implementation audit](docs/implementation-audit.md) lists the 33 acceptance scenarios, their test evidence on Linux x86_64 and the limits of the live checks.

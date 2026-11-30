# Verification

The [implementation audit](implementation-audit.md) records the results for K01–K33 against the v1 draft.

The regular test suite creates its own Git repositories, XDG homes and SQLite databases. It runs without GitHub credentials. Python 3, Bash, Git and Linux PTYs are required for the process-level tests.

Run the local checks from the core checkout.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The acceptance matrix links each requirement to its test. The tests that drive a real terminal and the ones that interrupt downloads run as part of Cargo's integration suite. For restore and lock behavior, see [Diagnose and restore a Kern profile](recovery.md).

## Release checks on Linux x86_64

An empty profile returned zero sources, available packages and installed packages through both CLI and stdio. The published v0.1.1 executable created a profile with two hello activations and an exported launcher. Opening the profile with the new executable upgraded SQLite from schema 1 to 2. The activation history matched, the launcher ran and rollback selected hello 1.0.0. The regular CI suite separately exercises a schema-1 fixture. Terminal captures at 116 × 32 and 52 × 20 showed the full and compact Installed layouts with the same package selected.

Fish accepted the generated completion script on the release host. To repeat that check, pipe the output to the shell parser.

```sh
kern completion fish | fish --no-config -n
```

## Live transports

On 30 November 2026, separate XDG profiles fetched the public reference catalog over HTTPS and a private GitHub fixture through each of the following configurations.

| Git | Asset access | Verified |
| --- | --- | --- |
| SSH | Disabled | Branch install, fixed tagged Git install, execution |
| HTTPS with gh | gh | Branch, fixed tag, checksum-verified private asset, execution with an invalid credential after a failed refresh |
| SSH | Explicit gh | Branch, fixed tag and checksum-verified private asset |

These checks used an existing SSH host key and the signed-in GitHub CLI account. The fixture remains private. The release targets Linux x86_64. The manifest format also recognizes aarch64. The executed checks cover x86_64 on Linux and github.com.

To repeat the live checks, supply a private fixture that belongs to your account and publishes `hello/v1.0.0` as both a Git snapshot and a GitHub release asset. Use SSH with a verified host key and sign in to gh with read access to that fixture. The script creates four temporary profiles. It also checks the public hello 1.1.1 asset and the help examples shipped in it.

```sh
python3 tests/live_transports.py --kern target/debug/kern \
  --private-https https://github.com/OWNER/PRIVATE-FIXTURE.git \
  --private-ssh git@github.com:OWNER/PRIVATE-FIXTURE.git
```

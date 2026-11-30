# Verification

The [implementation audit](implementation-audit.md) records the results for K01–K33 and the open defects against the v1 draft.

The regular test suite creates its own Git repositories, XDG homes and SQLite databases. It runs without GitHub credentials. Python 3, Bash, Git and Linux PTYs are required for the process-level tests.

| Contract | Evidence |
| --- | --- |
| Source binding and immutable releases | Registry tests cover SHA-256 Git objects, dirty source files, removed branches, moved annotated tags, SemVer ordering and tombstones. |
| Per-package updates | The branch integration test commits changes to individual package directories. It checks the installed trees before and after a single update, pin, rollback and rewind. |
| Crash recovery | A subprocess dies at publication boundaries. The next manager checks which payload is active and repeats recovery. Receipt tests compare committed and rolled-back results. |
| Execution | A PTY test runs under an interactive shell, suspends the foreground job, resumes it and sends Ctrl+C. Separate tests cover binary streams, timeouts, leases and ownership of exported commands. |
| Clients | A real stdio client adds a fixture after approving trust. A terminal client installs it and runs it. The CLI and runtime RPC then exercise the same installation. |
| Package bytes | Packing twice checks determinism. Archive tests inspect entry types, paths, count, byte limits and executable modes. |

## Live transports

On 30 November 2026, separate XDG profiles fetched the public reference catalog over HTTPS and a private GitHub fixture through each of the following configurations.

| Git | Asset access | Verified |
| --- | --- | --- |
| SSH | Disabled | Branch install, fixed tagged Git install, execution |
| HTTPS with gh | gh | Branch, fixed tag, checksum-verified private asset, execution with an invalid credential after a failed refresh |
| SSH | Explicit gh | Branch, fixed tag and checksum-verified private asset |

These checks used an existing SSH host key and the signed-in GitHub CLI account. The fixture remains private. The release targets Linux x86_64. The manifest format also recognizes aarch64. The executed checks cover x86_64 on Linux and github.com.

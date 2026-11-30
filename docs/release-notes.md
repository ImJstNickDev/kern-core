Changing a package's distribution now keeps its tracking policy. Rollback restores an earlier activation even when both activations used identical bytes. Updates report stale catalog data and check Git entrypoints, dependencies and exposed commands before you apply a plan.

A batch records each package's outcome as it runs. After an interruption, Activity shows which packages changed and which still need attention. Opening an existing profile upgrades its SQLite database to version 2. Earlier operations keep their original history and have no timestamp where the old database recorded none. The registry, package and runtime formats stay at version 1.

Store and Installed support paging. The TUI exposes offline installation, explicit rewinds and withdrawn packages. External clients can validate requests and results against the [stdio schemas](https://github.com/ImJstNickDev/kern-core/tree/v0.2.0/schemas). Use the [recovery guide](https://github.com/ImJstNickDev/kern-core/blob/v0.2.0/docs/recovery.md) to diagnose a broken launcher or restore a damaged profile.

Publishers can validate an exact tagged payload, verify platform-specific archives and repeat an index operation. Packing reports the digest of the installed payload alongside the archive size and checksum.

The Linux x86_64 archive contains the executable, license and third-party notices. Run `sha256sum -c SHA256SUMS` before extracting it. The [acceptance report](https://github.com/ImJstNickDev/kern-core/blob/v0.2.0/docs/implementation-audit.md) links the first-release scenarios to their tests.

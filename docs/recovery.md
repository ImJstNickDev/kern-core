# Diagnose and restore a Kern profile

Run `kern doctor` to check the database, managed paths, installed snapshots, source bindings and exported launchers. Use `kern doctor team/tool` to restrict the package, source and launcher checks to one installation. Diagnostics read local state and work offline. An unhealthy report exits with status 5. `kern --json doctor` exposes the same result under `result`.

A launcher's `intact` field checks the file Kern published. The separate `dispatcher` field shows which executable the launcher resolves as `kern` through PATH. After moving the executable, put its new directory on PATH and repeat the check. Kern can inspect executable files on PATH. An interactive shell can also define aliases and functions; inspect those with the shell's own `type` command.

The source section compares the saved registry UUID, alias, origin and transport against the approved binding. A disabled or removed source remains identifiable for as long as an installed revision refers to it. `kern repo doctor ALIAS` performs the separate remote access check.

## Database restore

1. Close Kern clients and let managed utilities exit. Take a private copy or filesystem snapshot of the affected Kern data directory, including `kern.db`, any `kern.db-wal` and `kern.db-shm`, the installed package directories and their metadata. Preserve the utility's configuration, state and data under their respective XDG roots.
2. Select a known-good backup. A cold backup of the whole data directory or a filesystem snapshot keeps the database together with the payloads it references. An online database-only backup made with SQLite's backup API needs matching payloads. A copy of a live `kern.db` alone can omit committed changes still in the WAL.
3. Restore the backup to a separate private directory. For example, put the backed-up `kern/` data tree under a temporary XDG data root and run `XDG_DATA_HOME=/absolute/path/to/restored-data kern doctor`. Inspect the database check, the active revisions and the source bindings. Restore matching utility data separately if its contents also need recovery.
4. With clients stopped, put the verified data tree in place, retaining the damaged copy separately. Run `kern doctor` again. Check exported commands against the active dispatcher. Files copied to another filesystem can acquire new inodes and appear modified to the launcher ownership check.

If a usable backup is unavailable, preserve the original profile. To start over, use separate XDG roots, approve each source again and reinstall the intended revisions. The package directories alone cannot establish the previous trust and activation history.

## Revision locks

A writer takes the manager lock beside `kern.db` before changing installation state. Runtime resolution takes that lock, obtains a shared lease on the selected revision, and releases the manager lock before waiting for the utility. GC and purge take the manager lock and try an exclusive revision lease before removing the revision. A busy revision remains available to its running process.

The lease covers the managed process. A detached child that needs files after its parent exits should keep them in the utility data directory. Holding an inherited descriptor can delay garbage collection.

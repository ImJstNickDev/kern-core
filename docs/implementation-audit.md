# Kern v0.2.0 acceptance report

30 November 2026 · Linux x86_64 · [Specification §§18–19](design/specification.md#18-test-e-criteri-di-accettazione)

The first audit recorded 20 verified scenarios and 13 partial results. All 33 first-release scenarios have now been exercised on Linux x86_64. The table links CI regressions, live runs and earlier release checks. The original findings remain available in the [v0.1.1 audit](https://github.com/ImJstNickDev/kern-core/blob/v0.1.1/docs/implementation-audit.md).

| ID | Behavior verified | Evidence |
| --- | --- | --- |
| K01 | With zero sources, CLI and RPC return empty lists and the TUI opens all five data pages. A second process can change the list without a loading flash. | [PTY refresh][tui], [empty-profile checks][live] |
| K02 | Two registries advertise the same name. An ambiguous bare install leaves the qualified installation runnable. | [Branch workflow][branch] |
| K03 | Removing a source preserves its UUID binding. Reusing the UUID at another origin is rejected. | [Registry tests][reg] |
| K04 | Rename, disable, remove and reattach preserve the installation. Disabled sources cannot supply updates. | [Branch workflow][branch], [doctor][doctor] |
| K05 | Local committed Git and live public HTTPS and private SSH fetch both a branch snapshot and a fixed Git release. | [Registry tests][reg], [live transport checks][live] |
| K06 | Authenticated gh fetches the private catalog, Git snapshots and archive. The installed utility runs after a failed authenticated refresh. | [Registry tests][reg], [live transport checks][live] |
| K07 | SSH with an expressly enabled gh asset provider installs a private archive. Removing gh blocks operations requiring it and leaves an explicit SSH Git install usable. | [Provider recovery][providers], [live transport checks][live] |
| K08 | A failed refresh preserves the last good catalog, reports its stale observation and leaves the installation runnable offline. | [Lifecycle][engine], [client workflows][clients] |
| K09 | Rolling orders 1.10.0 above 1.9.0. Prerelease and yanked selection require their respective choices. Pin and rollback warn when an earlier release has since been yanked. | [Registry tests][reg], [lifecycle][engine] |
| K10 | Rewritten annotated tags and changed asset identity under a known version are rejected through refresh, uninstall, GC and reinstall. The prior installation remains runnable until the user removes it. | [Registry tests][reg], [lifecycle][engine], [provider recovery][providers] |
| K11 | Wrong length, digest or manifest platform prevents activation. Appending a second architecture to a release leaves the first archive installable. | [Publisher workflows][publisher], [provider recovery][providers], [earlier size check][old] |
| K12 | Changing only package A in a two-package repository produces one update. | [Branch workflow][branch] |
| K13 | An explicit update of A leaves B on its previous revision even after both packages change upstream. | [Branch workflow][branch] |
| K14 | A batch respects the independent branch and release policies of its members. | [Branch workflow][branch] |
| K15 | A change outside the package updates its observed head without replacing the active revision. | [Branch workflow][branch] |
| K16 | Changing a file inside the tracked subtree produces a candidate even at the same manifest version. | [Branch workflow][branch] |
| K17 | Missing branches, moved paths, rewinds, incompatible requirements and invalid Git entrypoints block automatic updates. An explicit rewind has a separate consent step. | [Branch workflow][branch], [lifecycle][engine], [client workflows][clients] |
| K18 | Changing only distribution preserves the selector. A failed tracking change leaves the policy and payload intact. | [Lifecycle][engine] |
| K19 | Rollback can restore an older policy on identical bytes, sets a hold and leaves package data intact. Unpin resumes tracking. | [Lifecycle][engine], [branch workflow][branch] |
| K20 | Reopening after an interrupted transfer or publication yields a complete revision. A killed batch retains each committed outcome. A schema-1 profile keeps its installed package and history after migration. | [Provider recovery][providers], [publication boundaries][pubtests], [batch and migration][engine] |
| K21 | A TUI confirmation held across a CLI update fails as stale. Trust and purge approvals remain bound to the reviewed plan. | [Shared-client workflow][shared], [transactions][tx] |
| K22 | A running utility continues using its revision during update, uninstall and GC. Purge refuses a busy revision. | [Branch workflow][branch], [revision leases and lock order][restore] |
| K23 | Path validation rejects absolute paths and parent components. Archive and Git staging reject disallowed entries and enforce resource limits. The workflow checks both the earlier active installation and a file outside the managed directories. | [Publisher workflows][publisher], [payload tests][payload], [registry tests][reg] |
| K24 | The CLI, stdio and TUI preserve visible README text while stripping terminal and direction controls. CLI diagnostics, TUI Activity, RPC responses and stored history omit a marker supplied on provider stderr. | [Provider recovery][providers], [client workflows][clients], [registry tests][reg] |
| K25 | Rename preserves launchers, modified files survive uninstall, and removing an exported command blocks a candidate. Doctor reports an absent dispatcher. | [Engine tests][pubtests], [lifecycle][engine], [dispatcher relocation][doctor] |
| K26 | Uninstall keeps utility data. Explicit purge removes the owned directories and preserves unrelated files. | [Engine tests][pubtests], [client workflows][clients] |
| K27 | The real hello preserves stdin bytes, argument boundaries, working directory and exit status. Installed execution and the launcher work offline. | [Official utility tests][utilities], [shared-client workflow][shared] |
| K28 | Interactive execution preserves the terminal across suspend, resume and Ctrl+C. The TUI restores its screen after the child exits. | [Runtime PTY][pty], [client workflows][clients] |
| K29 | CLI, stdio and keyboard-driven TUI each complete a synthetic hello lifecycle in independent profiles. A separate test uses all three against the same state. | [Client workflows][clients], [shared-client workflow][shared], [wire contracts][contracts] |
| K30 | Noninteractive trust, purge and rewind require reviewed consent. Refusals preserve the active state and give a domain error. | [Client workflows][clients], [transactions][tx] |
| K31 | Packing reports both archive and payload digests. Indexing and validation examine exact tagged payloads. Repeating an index operation preserves prior immutable entries. A dirty dev installation is an independent snapshot. | [Publisher workflows][publisher], [engine tests][pubtests] |
| K32 | Custom XDG roots isolate state. Removing the fetch cache leaves the installed command usable. Fish accepts the generated completions. | [Cache removal and execution][providers], [CLI tests][cli], [Fish syntax check][live] |
| K33 | The public utility repository publishes only hello, with independent tags and CI pinned to a published core. Its integration check compares rebuilt, indexed and downloaded release bytes. | [Utility CI][uc], [official utility tests][utilities] |

The automated fixtures use temporary Git repositories and SQLite databases, simulated provider commands and Linux PTYs. Live tests separately use github.com, a private fixture, SSH and gh. The tested host and published executable are Linux x86_64. Archive selection also used manifests for aarch64 on that host. GitHub Enterprise and native aarch64 execution were outside this run.

Kern runs installed code with the current user's permissions. Catalog identity and checksums are recorded at install time. Signatures and key rotation remain a [future design issue](https://github.com/ImJstNickDev/kern-core/issues/7). The other future extensions are listed in [§19.2](design/specification.md#192-non-implementare-adesso).

[old]: https://github.com/ImJstNickDev/kern-core/blob/v0.1.1/docs/implementation-audit.md#acceptance-matrix
[tui]: ../tests/tui_refresh.py
[cli]: ../tests/adapters_cli.rs
[branch]: ../tests/branch_updates.py
[reg]: ../src/registry/tests.rs
[doctor]: ../tests/doctor.py
[live]: verification.md
[providers]: ../tests/provider_recovery.py
[engine]: ../tests/lifecycle.py
[clients]: ../tests/client_lifecycle.py
[pubtests]: ../src/engine/tests.rs
[tx]: ../src/transactions.rs
[publisher]: ../tests/publisher_workflow.py
[shared]: ../tests/adapters_workflow.py
[restore]: recovery.md
[payload]: ../tests/payload.rs
[pty]: ../tests/runtime_pty.py
[contracts]: ../tests/kapi_contract.rs
[utilities]: https://github.com/ImJstNickDev/kern-utilities/tree/51cb4f799c48e9e325f6fa32b5ade644b49baf2b/tests
[uc]: https://github.com/ImJstNickDev/kern-utilities/tree/51cb4f799c48e9e325f6fa32b5ade644b49baf2b/.github/workflows

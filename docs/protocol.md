# Stdio protocol v1

Start `kern api serve --stdio` as the profile owner. Send one UTF-8 JSON value per line. Stdout carries only protocol frames. A client starts with `system.capabilities` and checks that `api` equals 1 before interpreting results. The reply contains the manager version, schema and runtime versions, platform, features and limits.

The Draft 2020-12 schemas describe single frames and batches. The response has the request ID, so a client correlates the ID with its original method and validates the result against the method's definition. For example, `#/$defs/packages.search` describes a catalog page and `#/$defs/transactions.status` describes an operation. Read additional result fields as extensions. [Requests](../schemas/kapi-v1.request.schema.json) · [Responses and method results](../schemas/kapi-v1.response.schema.json)

| Transport property | Contract |
|---|---|
| Input frame | Up to 1,048,576 bytes before the newline. The server discards an oversized frame and continues with the next one. |
| Batch | 1–64 requests or notifications in an array. Dispatch is sequential. Notifications omit the ID and produce no individual response. An all-notification batch produces no output. |
| Parameters | Named JSON objects. Unknown methods and unsupported parameters return protocol errors. Manager-owned preview fields cannot be submitted as transaction parameters. |
| Operation workers | Up to eight pending asynchronous applies per server. A full worker pool returns `BUSY`. |
| Runtime | 1–60,000 ms, default 30,000. Up to 1 MiB decoded input and 1 MiB captured per output stream. The input frame limit still applies. |
| EOF | The server waits for accepted apply workers before exiting. Keep the server running to poll progress. Another instance can read persisted status from the same profile. |

## Read methods

| Method | Result |
|---|---|
| `system.version`, `system.capabilities`, `system.health` | Manager version, supported features and limits, SQLite health. |
| `repositories.list`, `repositories.info`, `repositories.doctor` | Sources, catalog ref and commit, authentication mode, refresh state, last error and connectivity diagnostics. Use `offline:true` on doctor for cached diagnostics. |
| `packages.search`, `packages.list` | The enabled catalog or active installations. `packages.list` with `available:true` queries the catalog. |
| `packages.info`, `packages.versions`, `packages.history` | Package metadata, releases with declared branches, and retained activation history. |
| `updates.list`, `shims.list` | Cached update candidates and owned launchers. An unknown update state carries a null `update_available`. |
| `operations.list` | Recent operations, newest first. Use an operation ID to poll an individual operation. |
| `config.get` | Public settings and resolved paths. |

Paged methods return `items` and `next_cursor`. This includes the search, list, versions and history methods above. The default limit is 100. An explicit limit can be any integer from 1 through 1,000. The cursor is a decimal offset encoded as a string. Omit it on the first request. Repeat the same query and filters with each returned cursor until it is null. A final page can contain fewer items than requested. An offset past the last match returns an empty final page. These are live views. Restart the query after concurrent changes when a consistent traversal matters.

Catalog searches match case-insensitive substrings in the package name, description, category, repository alias or tags. The `repo`, `tag` and `category` filters use exact matches and combine before pagination. Installed records use the last accepted catalog metadata when the entry exists. Development and withdrawn packages use their active manifest for description, tags and category. The CLI accepts `--limit` and `--cursor` on its list commands. In TUI lists, use `]` for the next page and `[` for the previous page.

## Transactions

A client selecting a branch requests a plan first.

```json
{"jsonrpc":"2.0","id":1,"method":"transactions.plan","params":{"action":"packages.install","params":{"id":"official/hello","branch":"main"}}}
```

Inspect the action, frozen targets, preflight warnings, expiry and `required_approvals`. A plan expires after ten minutes, after use or if a conflicting state change invalidates its preconditions. Request a fresh review after `PLAN_STALE`. Refer to the request schema for the action-specific fields.

```json
{"jsonrpc":"2.0","id":2,"method":"transactions.apply","params":{"plan_id":"<returned plan ID>","approvals":[]}}
```

An accepted apply returns an operation ID and running status. Poll `transactions.status` using `operation_id`. The current `phase` gives more detail. `transactions.cancel` uses the same ID and checks the cancellation point. A terminal result contains the mutation outcome or a structured error. Batch operations carry individual package IDs, statuses and reasons. New operation records include start and completion times in Unix seconds. Legacy records can have null times.

| Explicit approval | Purpose | Missing approval code |
|---|---|---|
| `trust` | Accept the reviewed repository origin and identity | `TRUST_REQUIRED` |
| `allow_rewind` | Accept a rewritten branch history | `BRANCH_REWIND` |
| `allow_yanked` | Select a specifically requested yanked release | `YANKED` |
| `confirm_purge` | Remove the package's retained user data | `PURGE_CONFIRMATION_REQUIRED` |

For a stale source, `offline:true` on an install, tracking change or update requests cached resolution. Artifact activation requires the verified asset to be cached. The TUI exposes offline mode with `o` in the tracking and update dialogs and branch rewind with `w` when applicable. Use `y` in the update options to request a fixed yanked release, equivalent to `kern update --allow-yanked`. The confirmation dialog asks for every required approval before the final apply.

## Runtime and errors

`runtime.run` accepts an installed ID, an optional declared command, string arguments and at most one of `input` or `input_base64`. The result includes `exit_code`, `timed_out` and independently encoded and truncated stdout/stderr. Read each stream's `*_encoding` field (`utf8` or `base64`) and `*_truncated` flag. Use the CLI for interactive commands and non-UTF-8 Unix arguments.

Malformed JSON returns -32700, an invalid request or frame -32600, an unknown method -32601 and invalid parameters -32602. Domain errors return -32020 with a symbolic `error.data.code`. A worker that fails after acceptance records its error in the polled operation. Clients can branch on the symbolic code and show the redacted message.

CLI manager JSON uses `{"schema":1,"ok":true,"result":...}` or `{"schema":1,"ok":false,"error":{"code":"...","message":"...","details":{}}}`. Inspect batch members and the exit status even when a batch produced a result. Exit codes are 0 for success, 2 for usage, 3 for resolution or compatibility, 4 for network or authentication, 5 for trust or integrity, 6 for other domain and transaction failures, and 7 for a batch with unsuccessful members. A utility run propagates its process exit code.

## Native Rust clients

`kern_core::native` supplies typed selectors, plans, explicit approvals, operation status and common package queries. The active tracking DTO reports the selected Git, artifact or local development distribution. `PageRequest` supports a cursor and limit. `available_updates()` collects all pages. Use `Context::query` for tag/category filters, individual update pages, release and history pages, shim and operation lists, diagnostics, configuration and captured runtime results. Use `Context::plan` and `apply` for action parameters outside the typed convenience API. The library shares the stdio DTO field names and profile state. Rust source compatibility and the stdio protocol are versioned separately.

# Stdio protocol

Start `kern api serve --stdio` and send one JSON value per line. A request with an ID receives a response with that ID. A batch receives one array response. Notifications have no response. Call `system.capabilities` to inspect the version and limits.

A client that wants to install a branch requests a plan first.

```json
{"jsonrpc":"2.0","id":1,"method":"transactions.plan","params":{"action":"packages.install","params":{"id":"official/hello","branch":"main"}}}
```

Inspect the returned action, resolved package and revision, then submit the returned plan ID. A plan expires after ten minutes or when another applied change invalidates its preconditions.

```json
{"jsonrpc":"2.0","id":2,"method":"transactions.apply","params":{"plan_id":"<returned plan ID>","approvals":[]}}
```

Adding a repository requires the separate approval `trust`. Purging requires `confirm_purge`. Submission returns an operation ID. Poll for its outcome with `transactions.status` and the `operation_id` parameter. Cancellation is available while an operation is queued and while a single package is being fetched or verified. The manager checks cancellation again immediately before publishing the payload. Once activation succeeds, roll back through a separate plan.

Use `packages.search` for the store, `packages.list` for installations, `packages.history` for past activations and `updates.list` for cached candidates. Domain failures carry a symbolic code in `error.data.code`. A stale plan requires another review.

`runtime.run` accepts an installed ID, command, string argument array and optional input. It captures the streams separately. Use the CLI for an interactive program or to pass Unix arguments that contain arbitrary bytes.

# Decisions for schema 1

* Bind each registry UUID to its normalized origin, including the transport. Removing the source retains that binding. Each private transport test uses its own data directory.
* Resolve a branch to a commit, check ancestry, then compare the package subtree. A repository can advance while the installed package stays current. An incompatible head blocks that package.
* The unit of stdio framing is one JSON value per line. A batch uses one array on one line. An all-notification batch has no response.
* Put the writer lock beside the database. Two processes opening the same database share its lock even if their cache or state directories differ.
* Reserve the alias dev for snapshots imported directly from a working tree.
* Keep dependencies in one Rust crate until consumers require separate releases. The binary calls the library used by all three adapters.
* Keep the core and utility release histories independent. Both repositories use MIT. The first catalog contains only hello.

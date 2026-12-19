# agent-board-sqlite

SQLite infrastructure for [agent-board](https://docs.rs/agent-board). For messaging and resource leases, install `agent-board` instead.

This crate provides a synchronous Tokio runtime bridge, single-connection SeaORM options with write-ahead logging and a five-second busy timeout, and immediate write transactions. It does not create the board schema or manage agent identities.

[API reference](https://docs.rs/agent-board-sqlite) · MIT

Publishing is described in the [agent-board README](https://github.com/tyler274/hunt-os/blob/main/crates/agent-board/README.md#publishing). This crate publishes only when its version is greater than the version already on crates.io, and only after `release-crates.yml` is registered as its trusted publisher.

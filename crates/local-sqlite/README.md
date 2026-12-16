# agent-board-sqlite

SQLite infrastructure for [agent-board](https://docs.rs/agent-board). For messaging and resource leases, install `agent-board` instead.

This crate provides a synchronous Tokio runtime bridge, single-connection SeaORM options with write-ahead logging and a five-second busy timeout, and immediate write transactions. It does not create the board schema or manage agent identities.

[API reference](https://docs.rs/agent-board-sqlite) · MIT

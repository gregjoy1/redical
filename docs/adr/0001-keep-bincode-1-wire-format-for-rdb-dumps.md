# Keep the bincode 1 wire format for RDB dumps

RediCal promises that a newer release loads the RDB dumps saved by an older release. Older releases wrote those dumps with bincode 1. We use bincode 2 with `bincode::config::legacy()`, which reads and writes the same bytes as bincode 1, so old dumps still load and new dumps stay readable by old releases. The codec lives in `redical_redis/src/datatype/rdb_codec.rs`.

We pin bincode to 2.x. bincode 3.0.0 is an empty crate that fails to compile, and the project is no longer maintained.

The integration test `test_rdb_load_redical_0_3_0_fixture` loads a dump saved by release 0.3.0 and checks the data. Unit tests in `rdb_codec.rs` check that re-encoding bincode 1 fixtures gives the same bytes. If either test fails, the wire format has changed.

## Considered Options

- **bincode 2 with its default `standard()` config.** It uses variable-length integers, so it cannot read old dumps.
- **Stay on bincode 1.3.** It works, but the crate gets no further releases.
- **Switch to another format, such as postcard.** It would need a versioned migration path for every existing dump.

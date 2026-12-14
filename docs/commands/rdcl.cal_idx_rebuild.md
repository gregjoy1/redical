# RDCL.CAL_IDX_REBUILD

### Syntax
```bash
RDCL.CAL_IDX_REBUILD key
```

Rebuild the indexes of the Calendar on `key`, and turn them back on.

Run it at the end of a bulk import, after [`RDCL.CAL_IDX_DISABLE`](rdcl.cal_idx_disable.md). The command then builds the indexes once, not after every write.

The command takes three steps:

1. It checks that each Event is valid.
2. It builds each Event index that is missing. `RDCL.CAL_IDX_DISABLE` clears every Event index, so after it the command builds them all.
3. It rebuilds the Calendar indexes from the Event indexes.

The command does not rebuild an Event index that already exists. Writes keep these up to date while the indexes are on. To build every index from scratch, run `RDCL.CAL_IDX_DISABLE` first.

## Required arguments

### key
The key to store the calendar (also representing it's UID).

## Return value 

`RDCL.CAL_IDX_REBUILD` returns a [boolean](https://redis.io/docs/reference/protocol-spec/#booleans) reply indicating success, or `error`, if unsuccessful, the matching key value is not present or not a Calendar.

For more information about replies, see [Redis serialization protocol specification](https://redis.io/docs/reference/protocol-spec).

## Examples

Create a calendar, disable indexes, bulk import, and rebuild and re-enable the indexes:
```bash
redis> RDCL.CAL_SET key
redis> RDCL.CAL_IDX_DISABLE key

./bulk_import_script.sh|redis-cli --pipe

redis> RDCL.CAL_IDX_REBUILD key
```

Build every index of a Calendar from scratch:
```bash
redis> RDCL.CAL_IDX_DISABLE key
redis> RDCL.CAL_IDX_REBUILD key
```

## See also

[`RDCL.CAL_GET`](rdcl.cal_get.md) | [`RDCL.CAL_SET`](rdcl.cal_set.md) | [`RDCL.CAL_IDX_DISABLE`](rdcl.cal_idx_disable.md)

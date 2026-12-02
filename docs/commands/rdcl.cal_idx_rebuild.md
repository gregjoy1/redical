# RDCL.CAL_IDX_REBUILD

### Syntax
```bash
RDCL.CAL_IDX_REBUILD key
```

Rebuild the indexes of the Calendar on `key`, and turn them back on.

The command does three things:

1. It builds each Event index that is missing, such as those that [`RDCL.CAL_IDX_DISABLE`](rdcl.cal_idx_disable.md) cleared.
2. It keeps each Event index that already exists. Writes keep these up to date while the indexes are on.
3. It rebuilds the Calendar indexes from the Event indexes.

Run it at the end of a bulk import, after `RDCL.CAL_IDX_DISABLE`. The import then builds the indexes once instead of after every write.

The command does not rebuild an Event index that already exists. To build every index from scratch, run `RDCL.CAL_IDX_DISABLE` first.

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

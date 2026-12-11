# RDCL.CAL_IDX_DISABLE

### Syntax
```bash
RDCL.CAL_IDX_DISABLE key
```

Disable and clear all indexes of the Calendar on `key`: the Calendar indexes and the index of each Event.

While the indexes are disabled:

- Writes do not update any index, so a bulk import runs faster.
- [`RDCL.EVI_QUERY`](rdcl.evi_query.md) and [`RDCL.EVT_QUERY`](rdcl.evt_query.md) return an error.

Run [`RDCL.CAL_IDX_REBUILD`](rdcl.cal_idx_rebuild.md) to build the indexes and turn them back on.

## Required arguments

### key
The key to store the calendar (also representing it's UID).

## Return value 

`RDCL.CAL_IDX_DISABLE` returns a [boolean](https://redis.io/docs/reference/protocol-spec/#booleans) reply. It is `true` if the command disabled the indexes, and `false` if they were already disabled. It returns an `error` if the key is not present or does not hold a Calendar.

For more information about replies, see [Redis serialization protocol specification](https://redis.io/docs/reference/protocol-spec).

## Examples

Create a calendar, disable indexes, bulk import, and rebuild and re-enable the indexes:
```bash
redis> RDCL.CAL_SET key
redis> RDCL.CAL_IDX_DISABLE key

./bulk_import_script.sh|redis-cli --pipe

redis> RDCL.CAL_IDX_REBUILD key
```

## See also

[`RDCL.CAL_GET`](rdcl.cal_get.md) | [`RDCL.CAL_SET`](rdcl.cal_set.md) | [`RDCL.CAL_IDX_REBUILD`](rdcl.cal_idx_rebuild.md)

#!/usr/bin/env bash
#
# Regenerates tests/fixtures/rdb/redical-0.3.0.rdb: an RDB dump saved by the
# RediCal module built from release tag 0.3.0.
#
# The integration test `test_rdb_load_redical_0_3_0_fixture` loads this dump
# into the current module. It guards the promise that newer versions load
# dumps saved by older ones.
#
# Usage:
#   REDIS_SERVER=/path/to/redis-7.2/src/redis-server \
#   REDIS_CLI=/path/to/redis-7.2/src/redis-cli \
#   tests/fixtures/rdb/generate-redical-0.3.0.sh [port]
#
# Needs git, cargo with the 1.100 toolchain, and Redis 7.2 binaries.
#
# Save the dump with Redis 7.2. It writes RDB format 11, which Redis 7.2 and
# every 8.x release can read. A newer Redis writes a newer RDB format, and an
# older redis-server, such as the one in CI, refuses to start with it.
# Redis 7.2.17 built from source wrote the committed dump. The script stops if
# the dump is not RDB format 11.

set -euo pipefail

tag="0.3.0"
port="${1:-6590}"
redis_server="${REDIS_SERVER:-redis-server}"
redis_cli="${REDIS_CLI:-redis-cli}"
expected_rdb_header="REDIS0011"
repo_dir="$(git rev-parse --show-toplevel)"
fixture_path="$repo_dir/tests/fixtures/rdb/redical-$tag.rdb"
work_dir="$(mktemp -d)"
worktree_dir="$work_dir/redical-$tag"
dump_dir="$work_dir/dump"

cleanup() {
  "$redis_cli" -p "$port" shutdown nosave >/dev/null 2>&1 || true
  git -C "$repo_dir" worktree remove --force "$worktree_dir" >/dev/null 2>&1 || true
  rm -rf "$work_dir"
}

trap cleanup EXIT

git -C "$repo_dir" worktree add --detach "$worktree_dir" "$tag"

# A release build sets GIT_SHA, so the saved envelope carries a build version.
(
  cd "$worktree_dir"
  GIT_SHA="$(git rev-parse HEAD)" cargo +1.100 build --locked -p redical_redis
)

module_path="$worktree_dir/target/debug/libredical.so"

if [[ "$(uname)" == "Darwin" ]]; then
  module_path="$worktree_dir/target/debug/libredical.dylib"
fi

mkdir -p "$dump_dir"

"$redis_server" \
  --port "$port" \
  --dir "$dump_dir" \
  --dbfilename "redical-$tag.rdb" \
  --save "" \
  --appendonly no \
  --loadmodule "$module_path" \
  --daemonize yes

until "$redis_cli" -p "$port" ping >/dev/null 2>&1; do
  sleep 0.1
done

rdcl() {
  "$redis_cli" -p "$port" "$@"
}

rdcl rdcl.cal_set FIXTURE_CALENDAR
rdcl rdcl.cal_set EMPTY_CALENDAR

rdcl rdcl.evt_set FIXTURE_CALENDAR ONLINE_EVENT "SUMMARY:Online event on Mondays and Wednesdays at 4:00PM RRULE:BYDAY=MO,WE;FREQ=WEEKLY;INTERVAL=1;UNTIL=20210131T170000Z EXDATE:20210104T160000Z DTSTART:20201231T160000Z DTEND:20201231T170000Z LAST-MODIFIED:20210501T090000Z RELATED-TO;RELTYPE=PARENT:PARENT_UID CATEGORIES:CATEGORY TWO,CATEGORY_ONE CLASS:PUBLIC LOCATION-TYPE:ONLINE"

rdcl rdcl.evt_set FIXTURE_CALENDAR OXFORD_EVENT "SUMMARY:Event in Oxford on Mondays and Wednesdays at 5:00PM RRULE:BYDAY=MO,WE;COUNT=3;FREQ=WEEKLY;INTERVAL=1 DTSTART:20201231T170000Z DTEND:20201231T173000Z LAST-MODIFIED:20210501T090000Z RELATED-TO;RELTYPE=PARENT:PARENT_UID CATEGORIES:CATEGORY TWO,CATEGORY_ONE GEO:51.751365550307604;-1.2601196837753945 LOCATION-TYPE:HALL"

rdcl rdcl.evt_set FIXTURE_CALENDAR LONDON_EVENT "SUMMARY:Event in London every four months LAST-MODIFIED:20241001T100000Z RRULE:COUNT=3;FREQ=MONTHLY;INTERVAL=4 DTSTART;TZID=Europe/London:20241001T100000 DURATION:PT1H CLASS:CONFIDENTIAL GEO:51.50740017561507;-0.12698231869919185"

rdcl rdcl.evo_set FIXTURE_CALENDAR OXFORD_EVENT 20210104T170000Z "LAST-MODIFIED:20210501T090000Z CATEGORIES:CATEGORY_ONE,OVERRIDDEN_CATEGORY X-SPACES-BOOKED:12"

rdcl rdcl.evo_set FIXTURE_CALENDAR OXFORD_EVENT 20201231T170000Z "LAST-MODIFIED:20210501T090000Z SUMMARY:Overridden event in Oxford summary text RELATED-TO;RELTYPE=PARENT:OVERRIDDEN_PARENT_UID CATEGORIES:OVERRIDDEN_CATEGORY"

rdcl rdcl.evo_set FIXTURE_CALENDAR LONDON_EVENT 20250201T100000Z "LAST-MODIFIED:20241001T100000Z SUMMARY:Overridden event in London"

rdcl save

rdb_header="$(head -c 9 "$dump_dir/redical-$tag.rdb")"

if [[ "$rdb_header" != "$expected_rdb_header" ]]; then
  echo "Expected RDB header $expected_rdb_header, got $rdb_header. Use Redis 7.2 binaries." >&2
  exit 1
fi

cp "$dump_dir/redical-$tag.rdb" "$fixture_path"

echo "Wrote $fixture_path"

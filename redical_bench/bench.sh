#!/usr/bin/env bash
# Manage the benchmark redis-server and run the seeder and driver.
#
# Usage: redical_bench/bench.sh seed|run|profile|stop
#
# Settings come from the environment (the Makefile sets them):
#   TIER, SCENARIO, BENCH_PORT, BENCH_SEED, BENCH_ARGS, BENCH_DIR, BENCH_MODULE, BENCH_BIN
set -euo pipefail

TIER="${TIER:-1x}"
SCENARIO="${SCENARIO:-all}"
BENCH_PORT="${BENCH_PORT:-6500}"
BENCH_SEED="${BENCH_SEED:-20260601}"
BENCH_ARGS="${BENCH_ARGS:-}"
BENCH_DIR="${BENCH_DIR:-target/bench}"
BENCH_BIN="${BENCH_BIN:-target/bench-release}"
BENCH_MODULE="${BENCH_MODULE:?BENCH_MODULE is required}"

DATA_DIR="$BENCH_DIR/redis-$TIER"
RESP_FILE="$BENCH_DIR/$TIER.resp"
MANIFEST="$BENCH_DIR/$TIER.manifest.json"
LOG_FILE="$DATA_DIR/redis.log"

cli() {
  redis-cli -p "$BENCH_PORT" "$@"
}

now() {
  perl -MTime::HiRes=time -e 'printf "%.3f\n", time'
}

elapsed_since() {
  perl -e "printf '%.2f', $(now) - $1"
}

is_running() {
  cli PING >/dev/null 2>&1
}

stop_server() {
  if is_running; then
    cli SHUTDOWN NOSAVE >/dev/null 2>&1 || true

    while is_running; do sleep 0.1; done
  fi
}

# Start redis-server with the module. It loads $DATA_DIR/dump.rdb if present.
start_server() {
  mkdir -p "$DATA_DIR"

  local started
  started=$(now)

  redis-server \
    --port "$BENCH_PORT" \
    --dir "$(cd "$DATA_DIR" && pwd)" \
    --dbfilename dump.rdb \
    --save "" \
    --appendonly no \
    --enable-debug-command yes \
    --logfile "$(cd "$DATA_DIR" && pwd)/redis.log" \
    --daemonize yes \
    --loadmodule "$(pwd)/$BENCH_MODULE"

  until cli PING 2>/dev/null | grep -q PONG; do sleep 0.05; done
  until cli INFO persistence | grep -q '^loading:0'; do sleep 0.05; done

  echo "bench: redis-server ready on port $BENCH_PORT after $(elapsed_since "$started")s"
  grep -h "DB loaded from disk" "$LOG_FILE" | tail -1 || true
}

server_pid() {
  cli INFO server | awk -F: '/^process_id:/ { print $2 }' | tr -d '\r'
}

seed() {
  mkdir -p "$BENCH_DIR"
  "$BENCH_BIN/seeder" --tier "$TIER" --seed "$BENCH_SEED" --out "$RESP_FILE" >"$BENCH_DIR/$TIER.stats.json"
  echo "bench: data stats in $BENCH_DIR/$TIER.stats.json"

  stop_server
  rm -f "$DATA_DIR/dump.rdb" "$LOG_FILE"
  start_server

  local started output
  started=$(now)
  output=$(redis-cli -p "$BENCH_PORT" --pipe --pipe-timeout 0 <"$RESP_FILE")
  echo "$output" | tail -2
  echo "bench: piped $RESP_FILE in $(elapsed_since "$started")s"

  if echo "$output" | grep -q 'errors: [1-9]'; then
    echo "bench: some seed commands failed" >&2
    exit 1
  fi

  started=$(now)
  cli SAVE >/dev/null
  echo "bench: SAVE took $(elapsed_since "$started")s ($(du -h "$DATA_DIR/dump.rdb" | cut -f1))"

  stop_server
  start_server

  cli INFO memory | grep -E '^used_memory_human' || true
  cli DBSIZE
}

ensure_server() {
  if ! is_running; then
    start_server
  fi
}

run_driver() {
  "$BENCH_BIN/driver" \
    --manifest "$MANIFEST" \
    --port "$BENCH_PORT" \
    --scenario "$SCENARIO" \
    --seed "$BENCH_SEED" \
    --out "$BENCH_DIR/$TIER-$SCENARIO.json" \
    $BENCH_ARGS
}

profile() {
  ensure_server

  if ! command -v samply >/dev/null; then
    cat <<EOF
bench: samply is not installed. Install it with 'cargo install samply', then run:

  samply record --save-only -o $BENCH_DIR/profile-$TIER-$SCENARIO.json.gz -p $(server_pid) &
  make bench TIER=$TIER SCENARIO=$SCENARIO
  kill -INT %1
  samply load $BENCH_DIR/profile-$TIER-$SCENARIO.json.gz
EOF
    exit 1
  fi

  local profile_file="$BENCH_DIR/profile-$TIER-$SCENARIO.json.gz"

  samply record --save-only -o "$profile_file" -p "$(server_pid)" &
  local samply_pid=$!

  sleep 1
  run_driver

  kill -INT "$samply_pid"
  wait "$samply_pid" || true

  echo "bench: profile saved. Open it with: samply load $profile_file"
}

case "${1:-}" in
  seed) seed ;;
  run) ensure_server && run_driver ;;
  profile) profile ;;
  stop) stop_server ;;
  *)
    echo "usage: $0 seed|run|profile|stop" >&2
    exit 2
    ;;
esac

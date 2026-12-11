.PHONY: all run test clean distclean deps pack setup fmt check check-integration check-all bench-build bench-seed bench bench-profile bench-stop

module_name=libredical.so

# override
OSNICK?=$(shell /bin/cat /etc/os-release|/bin/grep -Po '(?<=PRETTY_NAME=")(.*)(?=")'|/bin/tr ' ' '_'|/bin/tr '[:upper:]' '[:lower:]')
ARCH?=x86_64
OS?=Linux
REDISVERSION?=7.2.4
VERSION?=99.99.99
REDIS_SERVER_PATH?=redis/redis-server

TARGETBASEDIR=target
ifdef RELEASE
RELEASEFLAGS=--release
TARGETDIR=${TARGETBASEDIR}/release
else
TARGETDIR=${TARGETBASEDIR}/debug
endif
module_dest=${TARGETDIR}/${module_name}

all::
	cargo build ${RELEASEFLAGS}

run: all
	redis-server --loadmodule ${module_dest}

test: all
	cargo test --all

clean:
	rm -rf ${module_dest} dump.rdb

distclean:
	rm -rf ${TARGETBASEDIR} dump.rdb redis *.zip

deps:
	pip3 install ramp-packer
	curl -s https://redismodules.s3.amazonaws.com/redis-stack/dependencies/redis-${REDISVERSION}-${OS}-${OSNICK}-${ARCH}.tgz --output redis.tgz
	tar -xpf redis.tgz
	rm *.tgz
	mv redis* redis
	chmod a+x redis/*

pack:
	ramp pack -m ramp.yml target/release/libredical.so -o libredical.Linux-${OSNICK}-${ARCH}.${VERSION}.zip

setup:
	git config core.hooksPath .githooks

fmt:
	cargo fmt --all

check:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test
	cargo machete

# Integration tests use REDICAL_TEST_PORT and REDICAL_TEST_PORT + 1.
REDICAL_TEST_PORT ?= 6480

# The fuzz crate only links under cargo-afl, so check it instead of building it.
# The bench crate is not a default member, so test it here.
# Integration tests need redis-server on PATH.
check-integration:
	cargo build
	REDICAL_TEST_PORT=$(REDICAL_TEST_PORT) cargo test --all integration
	cargo check -p redical_ical_afl_fuzz_target
	cargo test -p redical_bench

check-all: check check-integration

# Benchmarks. See docs/perf/README.md.
TIER ?= 1x
SCENARIO ?= all
BENCH_PORT ?= 6500
BENCH_SEED ?= 20260601
BENCH_ARGS ?=
BENCH_DIR = target/bench
BENCH_BIN = target/bench-release
BENCH_MODULE = $(BENCH_BIN)/libredical.$(if $(filter Darwin,$(shell uname)),dylib,so)
BENCH_ENV = TIER=$(TIER) SCENARIO=$(SCENARIO) BENCH_PORT=$(BENCH_PORT) BENCH_SEED=$(BENCH_SEED) \
	BENCH_ARGS="$(BENCH_ARGS)" BENCH_DIR=$(BENCH_DIR) BENCH_BIN=$(BENCH_BIN) BENCH_MODULE=$(BENCH_MODULE)

bench-build:
	cargo build --profile bench-release -p redical_redis -p redical_bench

bench-seed: bench-build
	$(BENCH_ENV) redical_bench/bench.sh seed

bench: bench-build
	$(BENCH_ENV) redical_bench/bench.sh run

bench-profile: bench-build
	$(BENCH_ENV) redical_bench/bench.sh profile

bench-stop:
	$(BENCH_ENV) redical_bench/bench.sh stop

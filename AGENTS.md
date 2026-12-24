## Commands

Run `make setup` once per clone. It enables the git hooks in `.githooks/`.

- `make fmt`: format all code. Run it before you commit.
- `make check`: check format, run clippy on every crate, unit tests, and `cargo machete`. Run it before you push; the pre-push hook runs it too.
- `make check-all`: run `make check`, then build, run integration tests, and check the fuzz crate compiles. Needs `redis-server` on `PATH`. Run it before you hand off work.
- To run `make check-all` in parallel, for example in another worktree, set `REDICAL_TEST_PORT` to a free port: `make check-all REDICAL_TEST_PORT=6490`. The tests use that port and the next one.

When a hook fails, fix the cause and commit again. Never use `--no-verify`.

## Performance

Performance work, or a change to how commands read or write a Calendar: benchmark it with `docs/perf/README.md`, and judge it by the `hot_key` scenario.

## Agent skills

### Issue tracker

Issues live as local markdown files under `.scratch/<feature>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five triage roles; each label string matches its role name. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

# AGENTS.md

Notes for contributors and coding agents.

## Layout

| Path | What |
|---|---|
| `herdr-plugin.toml` | The herdr plugin manifest: build, startup hook, focus hook |
| `src/main.rs` | Entry point only: the CLI (clap) and one library call per command |
| `src/config.rs` | `ranch.toml` types and file discovery |
| `src/plan.rs` | Load the ranch file; checks and resolution into herdr layout requests |
| `src/agent.rs` | Agent-neutral: identity, adapter dispatch by kind, wrapper lookup by binary name |
| `src/agent/claude.rs` | Claude Code adapter: settings file, memory folder, launch flags |
| `src/agent/claude/wrapper.rs` | The `claude` wrapper |
| `src/diff.rs` | Compare a plan with the server (shared by `plan` and `apply`) |
| `src/apply.rs` | `ranch apply`: add what is missing |
| `src/status.rs` | `ranch status` |
| `src/export.rs` | `ranch export` |
| `src/hooks.rs` | `ranch boot` / `ranch on-focus`: start programs, claims per server run |
| `src/run.rs` | `ranch run`: become the pane's program |
| `src/state.rs` | Pane id → program, per herdr session, in the plugin state folder |
| `src/herdr.rs` | herdr socket client |
| `src/repo.rs` | Repos: source cache, checkouts, `.env` link, `.env.local` render, local excludes |
| `src/ports.rs` | Port registry: stable ports per workspace |
| `src/tokens.rs` | `{namespace.name}` token replacement |
| `crates/herdr-testkit` | Throwaway herdr servers for tests; `tests/herdr_facts.rs` pins herdr behavior ranch depends on |
| `docs/examples/` | One folder per feature: `ranch.toml` (user docs) + `expect.toml` (expected result) |
| `tests/` | `examples.rs` (runs every example; makes local git remotes for repo examples), `commands.rs` (plan, status, export round trips), `manifest.rs`, `live_claude.rs` (ignored by default) |

## Commands

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --test live_claude -- --ignored --test-threads 1   # spends tokens
EXAMPLE=09 cargo test --test examples -- --nocapture           # one example
HERDR_TESTKIT_KEEP=1 cargo test --workspace                    # keep temp folders for debugging
```

## Rules

- Tests never touch a real herdr session. Use `herdr_testkit::TestServer`; it isolates HOME and removes inherited `HERDR_*` variables.
- The default suite is free and CI-safe. Tests that need a login or spend tokens go in a `live_*` file with `#[ignore = "live: ..."]`.
- A new feature gets an example in `docs/examples/` and a row in its `README.md`. The example's `ranch.toml` comments are user docs.
- A new check must be shown to fail before it counts.
- When ranch relies on a herdr behavior, pin it in `herdr_facts.rs`.
- `herdr-plugin.toml` and `Cargo.toml` versions move together (`tests/manifest.rs` checks this).
- `main.rs` stays an entry point: CLI definitions and dispatch. Behavior goes in the library.
- Agent-specific code goes in `src/agent/<kind>.rs`; the rest of the code stays agent-neutral.
- Every item has a doc comment, private ones too (`missing_docs` and `clippy::missing_docs_in_private_items` are on). Say what it is for and anything surprising, not what the code repeats.
- Tests go last in their file (`#[cfg(test)] mod tests`).
- No personal names, paths or private workspace details in this repo.

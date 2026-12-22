# Changelog

All notable changes to this project are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-22

### Added

- `ranch check` and `ranch apply`: declare workspaces, tabs, splits, cwd, env and commands in `ranch.toml`. `apply` adds only what is missing and reports extras.
- `ranch plan` shows `update` for an existing tab whose program changed, and `ranch apply` records the new program for its next start.
- `ranch apply` removes the records of panes that are closed in herdr; `ranch plan` shows them as `forget`.
- `preflight` on a program: checks that `ranch run` runs before it starts the program, each with an optional `repair` that runs in the pane. One repair serves all panes that start together. A failed check blocks the program until `ranch run` or the next focus; nothing retries by itself.
- The `claude` wrapper adds the flags of the agent's declared `command` that the caller did not pass, so a hand-typed `claude -r` gets `--remote-control`. A subcommand such as `claude auth login` does not get them.
- The `claude` wrapper leaves a `claude` that an agent runs from its own shell unchanged: no agent name, no agent memory.
- Config discovery: `--config`, then `./ranch.toml`, then the plugin config folder.
- Start on focus: programs start the first time their workspace gets focus after a server start, through herdr's `[[startup]]` and `workspace.focused` hooks. `start = "eager"` starts at once.
- Agent resume on focus with `resume = [..., "{session_id}"]`, using herdr's recorded agent session.
- Agent identity (`<workspace>/<agent>`) and per-agent memory for Claude Code (`kind = "claude"`, `memory = "default" | "own" | "none"`; the default leaves Claude's memory as it is).
- The `claude` wrapper: identity for hand-typed starts, quarantine for panes without an agent in workspaces with `memory = "own"`. Ranch panes get it, and `ranch` itself, on PATH from their start line, with no install.
- Resume only a Claude conversation that was saved; an unused one starts a new conversation.
- Program presets: `[program.<name>]` declares `command`, `resume`, `start`, `env`, `kind` and `memory` once; a tab or pane uses it with `program = "<name>"`, and its own keys win.
- `agents_md` (opt-in): `apply` writes an `AGENTS.md` into each workspace folder from ranch's template or your own. It replaces only its own files and writes no new file inside a git repo.
- `docs/agents.md`: a guide for coding agents that manage a setup with ranch.
- `ranch plan`: what `apply` would do, with `--exit-code` (2 when changes are pending) and `--json`.
- `ranch status`: hooks, herdr setting, pane states, agent memory, orphans, quarantine, wrapper, problems; `--json`.
- `ranch export`: a ranch file from the live server; managed panes exact, other panes as comments with suggestions.
- `--session` on all commands; state is kept per herdr session.
- Repos (`[[repo]]`, workspace `repos`, tab `repo`): one checkout per workspace, cloned from a source cache; existing checkouts are never changed (#1).
- Env files: a shared `env/<repo>/.env` linked into each checkout, and a per-workspace `.env.local` rendered from `env/<repo>/.env.local` (#1).
- Ports: stable ports per workspace from each repo's ranges (#1).
- Tokens: `{port.*}`, `{workspace.*}`, `{repo.*.path}`, `{var.*}` in commands, env values and templates; workspace `vars` and `env` (#1).
- `herdr-testkit`: throwaway herdr servers for tests, and pinned herdr facts.

[Unreleased]: https://github.com/colingagnon/herdr-ranch/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/colingagnon/herdr-ranch/releases/tag/v0.1.0

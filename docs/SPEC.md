# herdr-ranch — specification

Status: draft, version 0.1. Each behavior marked **tested** has a test in this repo: an example in `docs/examples/` (run by `tests/examples.rs`) or a unit test. Each herdr fact in §12 has a pinned test in `crates/herdr-testkit/tests/herdr_facts.rs`.

---

## 1. Purpose

herdr-ranch is a herdr plugin. One TOML file declares a herdr session: workspaces, tabs, panes, the programs in them, and the coding agents with their identity and memory. ranch builds that session, starts programs only when they are needed, and keeps each agent's memory separate.

## 2. Terms

herdr terms keep their herdr meaning.

| Term | Meaning |
|---|---|
| server, session | One herdr server and its named namespace (socket, panes, saved state) |
| workspace | A herdr workspace: one entry in the sidebar. It owns tabs. |
| tab | A herdr tab: one layout in a workspace |
| pane | A herdr pane: one terminal in a tab |
| focus | The workspace, tab or pane that is selected now |
| agent (herdr) | A coding-agent process that herdr recognizes in a pane |
| agent session | The agent's own conversation ID, which herdr's integration records |
| cold restart | The server stops and starts. herdr restores the shape, not the processes. |

ranch terms:

| Term | Meaning |
|---|---|
| ranch file | The TOML config |
| managed pane | A pane that ranch created and that has a program in ranch state |
| program | The `command` (and optional `resume`) of a managed pane |
| dormant | A managed pane whose program has not started. It is a plain shell. |
| hooks | The two short ranch commands that herdr runs: `ranch boot` (startup) and `ranch on-focus` (workspace focus) |
| claim | A file that marks a pane as started in the current server run |
| agent (ranch) | A declared agent: a managed pane with an `agent` id |
| agent id | `<workspace id>/<agent>`, for example `backend/reviewer` |
| adapter | Code for one agent kind that maps identity and memory to that agent's own mechanism |

## 3. Goals

- G1. One file declares a full session. A build from an empty server gives the same result every time.
- G2. Nothing runs until it is needed. A workspace's programs start when the workspace gets focus.
- G3. Each declared agent has a stable identity from the config, never from herdr runtime IDs.
- G4. Each agent reads and writes only its own memory. A start with no known identity never writes into a shared store.
- G5. A cold restart needs no manual steps. Programs start again, agents resume their own conversations, identity and memory stay the same.
- G6. A bad config changes nothing.
- G7. ranch never destroys state that it did not create, and never without consent.
- G8. One Rust binary. It installs with `herdr plugin install`.
- G9. Agent-neutral core. Agent-specific behavior lives in adapters.

## 4. Non-goals (v1)

- Remote machines (`herdr --machine`).
- Process supervision. herdr owns processes; ranch only starts them.
- Memory content or format. The agent owns them.
- Sync of memory between machines.

## 5. Config

Format: TOML. Unknown keys are an error.

Location, first match wins (**tested**, unit test and examples 01, 13):
1. `--config <path>`;
2. `./ranch.toml` in the current folder;
3. the default: `$HERDR_PLUGIN_CONFIG_DIR/ranch.toml`, that is `~/.config/herdr/plugins/config/colingagnon.ranch/ranch.toml`.

ranch prints the file it uses, and why, on stderr: `ranch: config <path> (./ranch.toml)`. stdout stays for the command's own output.

### 5.1 Workspace

```toml
[[workspace]]
label = "Backend Team"   # sidebar label; unique in the file
id = "backend"           # slug for agent ids; default: the label, if it is a slug
cwd = "~/work/backend"   # relative paths start at the ranch file's folder; `~` is HOME
```

A workspace needs at least one tab.

### 5.2 Tab and pane nodes

A tab is a node with a `label`. A node is a pane or a split.

| Key | On | Meaning |
|---|---|---|
| `label` | tab, pane | Tab label (unique in the workspace), or pane label |
| `cwd` | tab, pane, split | Relative to the parent's cwd. Must exist. |
| `env` | tab, pane, split | Env for the program. Children inherit; their own keys win. |
| `command` | tab, pane | argv of the program. Not run through a shell. |
| `start` | tab, pane | `focus` (default) or `eager`. Needs `command`. |
| `resume` | tab, pane | argv used instead of `command` when herdr holds an agent session for the pane. `{session_id}` is replaced. Needs `command`. |
| `split` | tab, split | `right` (side by side) or `down` (stacked). Needs 2 or more `panes`. |
| `ratio` | tab, split | Size of the first child, between 0 and 1. Default: equal sizes. |
| `panes` | tab, split | Child nodes, in order |
| `agent` | tab, pane | Agent slug. Needs `command`. |
| `kind` | tab, pane | Agent kind for the adapter. v1: `claude`. Needs `agent`. |
| `memory` | tab, pane | `default` (Claude's own per-folder memory; ranch changes nothing), `own` or `none`. Needs `agent`. |
| `program` | tab, pane | Name of a program preset (§5.5). Not on a split. |
| `preflight` | tab, pane | Checks to pass before the program starts (§8.4): a list of `{ check = [argv], repair = [argv] }`; `repair` is optional. Needs `command`. |

herdr splits are binary. A split of n panes becomes a chain: `right(a, right(b, c))`. **Tested** (example 05).

### 5.3 Example

```toml
[[workspace]]
label = "backend"
cwd = "~/work/backend"

  [[workspace.tab]]
  label = "Reviewer"
  agent = "reviewer"
  kind = "claude"
  command = ["claude"]
  resume = ["claude", "--resume", "{session_id}"]

  [[workspace.tab]]
  label = "dev"
  split = "right"
  ratio = 0.6
  panes = [
    { label = "server", command = ["npm", "run", "dev"], env = { PORT = "3000" } },
    { label = "shell" },
  ]
```

### 5.4 Checks

The whole file is checked before the first change to herdr. Any error stops `apply`, and herdr stays unchanged. **Tested** (examples e01–e10):
- no tabs in a workspace; a duplicate workspace label or tab label;
- a `cwd` that does not exist or is not a folder;
- a split with fewer than 2 panes; `label`, `command`, `start`, `resume` or `agent` on a split;
- `start`, `resume`, `agent` or `preflight` without `command`; `kind` or `memory` without `agent`; an empty preflight `check` or `repair`;
- an agent slug that is not `[a-z][a-z0-9-]*` (max 32); a workspace with agents whose id is not a slug;
- a duplicate agent id; an unknown `kind`; an unknown key.
- a `program` that is not declared, or on a split; a preset name that is not a slug; a key in a preset other than those in §5.5. **Tested** (examples e15, e16).

### 5.5 Program presets

A `[program.<name>]` table declares how a program runs, once. A tab or pane uses it with `program = "<name>"`. **Tested** (example 18, unit tests).

```toml
[program.claude-remote]
kind = "claude"
memory = "own"
command = ["claude", "--remote-control"]
resume = ["claude", "--remote-control", "--resume", "{session_id}"]
```

- A preset holds only `command`, `resume`, `start`, `env`, `kind`, `memory` and `preflight`. `agent`, `label`, `cwd`, `repo` and the split keys stay on the tab or pane: the preset says how, the tab says who and where. An agent id must be unique, so a preset never holds one.
- A key on the tab or pane wins over the preset's key. `env` merges key by key, in this order: the workspace's (and any split's), the preset's, the node's own.
- `kind` and `memory` apply only to a node with an `agent`, so one preset serves agent panes and plain panes.
- A preset cannot use another preset.
- `plan` expands presets before all other checks. State, hooks and `ranch run` see only the expanded program, and `ranch export` writes the expanded keys.
- ranch gives no meaning to the argv. A provider-specific feature, for example Claude Code's `--remote-control`, goes in a preset, not in ranch's schema.

## 6. Identity

- `agent_id = <workspace id>/<agent>`. Both parts come from the config.
- herdr runtime IDs (`w1`, `w1:p2`) are not identity. ranch maps them to agent ids in its state.
- The same agent slug in two workspaces gives two identities. **Tested** (example 11).
- Resolution for a start, first match wins:
  1. `RANCH_AGENT_ID` in the env, if it names a declared agent;
  2. the pane (`HERDR_PANE_ID`), looked up in ranch state. Pane IDs survive a cold restart; pane env does not. **Tested** (example 12).
  3. Otherwise: no identity (see §9.3).

## 7. Commands

| Command | Status | Effect |
|---|---|---|
| `ranch check [--config <file>]` | built | Check the file. Change nothing. |
| `ranch apply [--config <file>] [--session <name>]` | built | Add what is missing; write state and adapter files; report (§7.1) |
| `ranch run` | built | Typed into a pane by a hook: becomes the pane's program (§8.2) |
| `ranch boot`, `ranch on-focus` | built | herdr hooks (§8.1). Not for the operator. |
| `claude` (wrapper) | built | §9.2 |
| `ranch plan [--config] [--session] [--json] [--exit-code]` | built | Show what `apply` would do; exit 2 with `--exit-code` when changes are pending. **Tested** (`tests/commands.rs`). |
| `ranch status [--session] [--json]` | built | Hook health (last `boot`, errors from `herdr plugin log`); each managed pane: dormant or started; each agent: identity and memory folder; orphaned memory folders |
| `ranch export [--session] [--output FILE] [--force]` | built | Write a ranch file from the live server (§7.2). **Tested**: round trip (`tests/commands.rs`). |

`apply` changes the session it runs in (`HERDR_SOCKET_PATH`), or the session named with `--session`, or the default session.

### 7.2 `ranch export`

- Managed panes are written exactly, from ranch state: command, resume, env, start, agent, kind, memory.
- Other panes become comments with a suggestion, never active keys: the program that runs in the foreground (unless it is a shell), or the agent that herdr recognizes, with a suggested agent config. Applying an export never starts anything by surprise.
- Workspace cwd: the first pane's cwd. Paths under HOME are written as `~/...`; pane cwds inside the workspace cwd are written relative to it.
- Splits are written as herdr stores them: two panes per split, ratios rounded to 3 decimals.
- Duplicate labels (allowed in herdr, not in ranch) get ` (2)`, ` (3)`, ...
- herdr's pane cwd follows the shell (`cd` changes it, and herdr saves it). An export therefore records where each shell is now, not where its tab was first set up.
- Limits: herdr does not expose a pane's env, so plain shell panes lose any env they had; a single-pane tab's pane label is not kept (a tab has only its tab label).

### 7.1 `apply` on a running server

Decided 2026-11-16. **Tested** (example 13).
- `apply` matches what exists by label: workspace label, then tab label in that workspace.
- It creates what is missing and keeps what exists. It never closes or moves anything.
- A changed program of an existing tab (`command`, `resume`, `env`, `start`, agent keys, or a preset that it uses) is an `update`: `apply` records the new program in ranch state. The running process and its claim are not touched. The new program runs at the pane's next start. **Tested** (example 19).
  - Match of programs to live panes: an agent by its id, then an unchanged program, then the rest by position. The match by position needs the planned number of panes, because the operator can add, close or swap panes.
  - If there is no safe match, or if ranch does not manage the tab's panes, the tab is reported as `differs` and left as it is.
  - To use the new program at once: exit the program, then type `ranch run` in its pane.
  - herdr drops the agent session when the agent exits, so `ranch run` then starts a new conversation. To resume the old one, first give herdr its session id again, in that pane: `herdr pane report-agent-session $HERDR_PANE_ID --source herdr:claude --agent claude --agent-session-id <id>`. **Tested** (example 19, fact `agent_exit_drops_the_session_ref`).
  - Not updated: the cwd, the split layout, and the env of the shell under the program.
- A pane in ranch state that herdr no longer has is a `forget`: `apply` removes its record. herdr does not use a closed pane id again. Agent memory is not touched. **Tested** (`closed_panes_are_forgotten`).
- Items on the server that are not in the file are reported as `extra` and left as they are.
- Running `apply` twice changes nothing the second time.
- No consent prompt for these changes, until a real case shows a need.
- stdout lists each item: `created …`, `kept …`, `updated …`, `forgot …`, `differs … (<reason>; left as is)`, `extra … (not in the file; left as is)`.

## 8. Starting programs

### 8.1 herdr hooks (no long-running process)

Decided 2026-11-16. ranch runs no process of its own. herdr runs two short ranch commands from the plugin manifest:

| Manifest entry | Command | Does |
|---|---|---|
| `[[startup]]` | `ranch boot` | Starts `eager` panes and the panes of the focused workspace |
| `[[events]] on = "workspace.focused"` | `ranch on-focus` | Starts the panes of the focused workspace |

- `on-focus` reads the workspace ID from `HERDR_PLUGIN_EVENT_JSON`. It exits at once if ranch manages nothing in that workspace. Otherwise it waits 250 ms and acts only if the workspace still has focus (focus events come in bursts).
- **Run ID:** the inode and change time of the herdr socket file. herdr creates the socket new at each server start, so every hook computes the same ID with no race.
- **Claims:** before a start, a hook creates `claims/<run>/<pane>` with exclusive create. Only the first hook wins, so hooks that run at the same time never start a pane twice. `boot` removes claims of earlier runs.
- `apply` starts the focused workspace itself, at the end. herdr sends no focus event when the focus does not change, and the events from workspace creation come before `apply` saves its state. **Tested** (example 09).
- Hooks write to `ranch.log` in the plugin state folder. herdr records each hook's exit status (`herdr plugin log list --plugin colingagnon.ranch`).

**Risk:** `workspace.focused` is not in herdr's plugin docs. See §16.

### 8.2 Rules

- `start = "focus"`: the pane is a plain shell until its workspace gets focus. Then a hook starts the program. One workspace focus starts the dormant panes of **all tabs** in that workspace. **Tested** (example 09).
- `start = "eager"`: the program starts at once (at `apply`), and again after each cold restart, with no focus. An eager agent resumes its conversation. **Tested** (examples 07, 20).
- Every program starts the same way, through `ranch run` in the pane's shell. `layout.apply` only creates the shell.
- The workspace that has focus starts at once: after `apply`, and at server start (`ranch boot`). **Tested** (examples 09, 10).
- Each pane starts at most once per server run (claims). If the operator stops a program, it does not start again until the next server start (decided 2026-11-16). A pane whose foreground process is not its shell is busy and is skipped. **Tested** (example 09).
- A start types one short line into the pane's shell: ` <path to ranch> run`, with a **leading space**. bash (`HISTCONTROL=ignorespace` or `ignoreboth`), zsh (`setopt HIST_IGNORE_SPACE`) and fish keep such lines out of shell history (decided 2026-11-16; a surveyed public plugin uses the same method).
- `ranch run` looks up its pane (`HERDR_PANE_ID`) in ranch state and replaces itself with the pane's program, with the pane's env. This restores the env that herdr drops on a cold restart. The shell stays underneath, so the operator gets the shell back when the program stops. **Tested** (example 09).
- For a pane with `resume`, if herdr holds an agent session for the pane, `ranch run` uses `resume` with `{session_id}`. Otherwise it uses `command`. **Tested** (example 10).
- A focus from the TUI keyboard emits the same event as an API focus. **Tested** (fact `tui_workspace_switch_emits_focus_event`). Mouse focus: not tested.

### 8.3 Required herdr setting

herdr's native agent restore starts every agent at once after a cold restart. That defeats G2. The operator must set:

```toml
[session]
resume_agents_on_restore = false
```

herdr still records each agent session, so ranch resumes it on focus. **Tested** (facts `native_claude_resume_is_eager`, `resume_off_keeps_the_session_ref`). This setting is per OS user and applies to all agents, including agents that ranch does not manage. `ranch status` must warn when it is not set.

### 8.4 Preflight checks

A program can need something that ranch cannot see, for example a login. `preflight` lists checks; ranch gives no meaning to their argv (decided 2026-12-21: generic, no polling, no restart loop). **Tested** (example 21, unit tests).

- `ranch run` runs the checks in the pane, in order, before it starts the program, with the program's env. `argv[0]` is looked up outside the wrapper folder, as for the program.
- A check passes on exit status 0. A check that runs longer than 10 seconds is killed and fails.
- When a check fails and has a `repair`, the pane runs the repair in the foreground, with its terminal (for example an interactive login), then the check again.
- When the check still fails, or has no `repair`, the program is blocked: `ranch run` prints the reason (the check and the last lines of its output), gives up the pane's claim for the server run, and exits to the shell. No process runs in the pane.
- One lock file per check (in the session folder) makes panes that start together take turns. A pane that waits prints which pane runs the repair. After the wait, it uses the result written during the wait: one repair serves all of them. A pane that the user closes during a repair leaves a "did not finish" result, so the waiting panes stay blocked and do not start a second repair.
- Nothing retries by itself. `ranch run` in the pane retries. So does the next focus of the workspace, because the blocked pane gave up its claim.
- A program with no `preflight` starts as before.

## 9. Agents

### 9.1 Claude Code adapter (`kind = "claude"`)

- At `apply`, ranch writes `<state>/agents/<workspace>/<agent>.settings.json`:
  - `memory = "default"` (the default): `{}`. Claude keeps its own memory per working folder. Opt in to the others.
  - `memory = "own"`: `{"autoMemoryDirectory": "~/.claude/agent-memory/<workspace>/<agent>"}`. ranch creates the folder if it is missing, and it never deletes it.
  - `memory = "none"`: `{"autoMemoryEnabled": false}`.
- `ranch run` starts the agent as `claude --settings <file> --name <agent_id> <args>`, for both `command` and `resume`. The state keeps the command as declared; the adapter adds its flags at start time. **Tested** (example 11, unit tests).
- The started process gets `RANCH_AGENT_ID=<agent_id>`.
- Verified with the real Claude Code (live suite, §13):
  - The folder from `--settings` is the memory that Claude loads and writes. "Keep a memory of …" writes there, and the next run reads it.
  - An agent with its own folder does not see another agent's memory in the same working folder.
  - With an own folder, the default per-project store does not load as well. With `memory = "none"`, nothing loads, and there is no fallback to the default store.
  - `--settings` adds to the other settings scopes; it does not replace them.
  - No default store appears for the working folder.

### 9.2 The `claude` wrapper

For a `claude` that someone types by hand in a pane, for example after a cold restart.

- The ranch binary acts as the wrapper when it runs under the name `claude`. Each start line puts `<state>/bin` (links `ranch` and `claude` to the ranch binary) first on the pane shell's PATH (`set -gx` for fish), so ranch panes need no install. `ranch run` looks up the declared program outside that folder, so it runs as declared, and the program keeps the full PATH. For other panes the operator can link it into a folder before the real `claude` on PATH. It finds the real `claude` later on PATH, or at `RANCH_REAL_CLAUDE`.
- Outside herdr (`HERDR_ENV` not set), it runs the real `claude` unchanged.
- A nested `claude`, which an agent runs from its own shell, runs unchanged (decided 2026-12-13). It inherits the agent's env, but it must not get the agent's name or memory. The sign is `CLAUDECODE`, which Claude Code sets for its commands. **Tested** (example 12). Limit: a herdr server that a Claude Code process starts passes `CLAUDECODE` to all its panes, so there a hand-typed `claude` gets no identity; programs that ranch starts are not affected.
- With an identity (§6), it adds `--settings` and `--name` unless the caller passed them. ranch's own starts already have them, so the wrapper adds nothing to those. **Tested** (example 12).
- With an identity, it also adds the flags of the agent's declared `command` (each flag with the words after it, up to the next flag) that the caller did not pass. So a hand-typed `claude -r` gets the declared `--remote-control` (decided 2026-12-21). These flags go after the caller's args, before a `--`: a flag with an optional value, such as `--remote-control [name]`, takes the next word as its value. A caller whose first arg is one word with no space and no leading `-` runs a subcommand (`claude auth login`) and gets no declared flags; a one-word prompt counts as a subcommand too. **Tested** (unit tests).
- It must never block a start. On any error, it runs the real `claude` unchanged.

### 9.3 No identity: quarantine

- In a pane with no agent identity, in a workspace where an agent has `memory = "own"`: the wrapper adds `--settings <state>/agents/_quarantine.settings.json` (`autoMemoryDirectory = ~/.claude/agent-memory/_quarantine`). It prints a warning and sets `CLAUDE_REMOTE_CONTROL_SESSION_NAME_PREFIX=unassigned`. **Tested** (example 12).
- In a workspace that is not in the ranch file: unchanged. **Tested** (example 12).
- `ranch status` lists quarantine notes for the operator to sort.

### 9.4 Shared knowledge

Facts that all agents in a workspace need belong in curated files (`AGENTS.md`, `CLAUDE.md`), not in auto-memory. ranch does not create a shared memory mode.

### 9.5 The workspace `AGENTS.md` (opt-in)

- Top-level key `agents_md`: `true` uses ranch's template, a string is the path of the user's template (relative to the ranch file, or `~/...`). Absent or `false`: ranch writes nothing.
- `apply` renders the template with the workspace's tokens and writes `<workspace cwd>/AGENTS.md`. A bad token fails `check`. The file is in the agent's own folder, so no agent needs an import from outside it.
- The first line marks the file as ranch's. ranch replaces a file with this line, so a template change reaches every workspace. ranch never changes a file without it. ranch writes no new file in a folder inside a git work tree, because it would show as untracked there. **Tested** (example 17, unit tests).
- Claude Code (2.1.329) loads `AGENTS.md` only when it finds no `CLAUDE.md` for the project, and a `CLAUDE.md` in a parent folder counts. One `CLAUDE.md` above the workspaces makes the file a no-op for Claude agents in all of them (tested by hand, not in the suite). Put shared rules in the template instead.
- ranch's template has no list of agents. It explains the id pattern, how to find an agent with `herdr agent list` (the id is the pane's terminal title), and how to message it.
- [docs/agents.md](agents.md) is the guide for an agent that manages a setup with ranch.

## 10. State and files

| Path | Content | Owner |
|---|---|---|
| `$HERDR_PLUGIN_CONFIG_DIR/ranch.toml` | The ranch file (default location) | operator |
| `$HERDR_PLUGIN_STATE_DIR/sessions/<session>/state.json` | Pane ID → workspace, tab, program, agent. Per herdr session, because pane IDs repeat across sessions. | ranch |
| `$HERDR_PLUGIN_STATE_DIR/agents/…settings.json` | Generated adapter settings. Do not edit. | ranch |
| `$HERDR_PLUGIN_STATE_DIR/sessions/<session>/claims/<run>/` | One file per started pane in the current server run | ranch |
| `$HERDR_PLUGIN_STATE_DIR/sessions/<session>/boot.done` | Marker that `boot` finished; holds the run id | ranch |
| `$HERDR_PLUGIN_STATE_DIR/ranch.log` | Hook log | ranch |
| `~/.claude/agent-memory/<ws>/<agent>/` | Agent memory | the agent |

- ranch writes the state file atomically (temp file, then rename).
- The state dir comes from herdr. Outside a plugin call, ranch uses the same path herdr gives the plugin: `$XDG_STATE_HOME` or `~/.local/state`, then `/herdr/plugins/<plugin id>/`.
- Plugins, state and memory are per OS user. Two OS users never share a path.

## 11. Plugin packaging

```toml
id = "colingagnon.ranch"
name = "ranch"
version = "0.1.0"
min_herdr_version = "0.9.2"
platforms = ["linux", "macos"]

[[build]]
command = ["cargo", "build", "--release", "--locked"]

[[startup]]
command = ["target/release/ranch", "boot"]

[[events]]
on = "workspace.focused"        # not in herdr's plugin docs: see §16
command = ["target/release/ranch", "on-focus"]

[[actions]]
id = "status"
title = "ranch: status"
contexts = ["workspace"]
command = ["target/release/ranch", "status"]
```

- `[[build]]` runs only on `herdr plugin install` from GitHub. It needs `cargo` on the machine.
- The global wrapper link is optional: ranch panes get the wrapper from their start line. `ranch status` shows where `claude` on PATH points.

## 12. herdr facts that ranch depends on

Pinned in `herdr_facts.rs`. They hold on herdr 0.9.2 and 0.9.5.

| Fact | Used for |
|---|---|
| A cold restart keeps workspace, tab and pane IDs, labels, cwd and splits | State keyed by pane ID |
| A cold restart drops pane env and does not run pane commands again | `ranch run` restores both |
| `env` on `workspace.create` reaches only its root pane | ranch sets env per pane |
| Native agent restore is eager; turning it off keeps the agent session readable | §8.3 |
| `pane.report_agent` with `resume_argv` runs after a restart, eagerly | Not used (one process per pane was rejected) |
| `[[startup]]` runs at every server start, not at link | `ranch boot` |
| `[[events]] on = "workspace.focused"` runs on every workspace focus (API and TUI keyboard), with the workspace ID in `HERDR_PLUGIN_EVENT_JSON`. Not documented (§16). | `ranch on-focus` |
| The agent session is gone when the agent process exits, and can be reported again | §7.1 |
| herdr sends no focus event when the focus does not change | `apply` starts the focused workspace itself |
| A startup hook may run long, and herdr does not stop it on server stop | Why ranch keeps no process running |
| Focus emits `workspace_focused` (API and TUI keyboard) | The trigger |
| `layout.apply` builds a tab with splits, labels, cwd, env and commands | `apply` |

## 13. Tests

| Suite | Default | Content |
|---|---|---|
| test kit: isolation | yes | Each test server has its own temp HOME; all inherited `HERDR_*` variables are removed; teardown stops the server and kills strays |
| herdr facts | yes | §12 |
| examples | yes | Every folder in `docs/examples/`: `ranch.toml` (user docs) and `expect.toml` (expected result). Run in parallel. |
| manifest | yes | `herdr-plugin.toml` agrees with the crate (version, id, hook commands) |
| live Claude | no (`#[ignore]`) | Real Claude Code; uses a login and tokens |

Rules:
- The default suite is free, offline-safe and CI-safe. It uses stub agents.
- A test that spends tokens or needs a login goes in a `live_*` file with `#[ignore]`.
- Each example is also user documentation. The examples index must list every example (a test checks this).
- A new check must be shown to fail before it counts.
- Tests never touch the operator's live herdr session.

## 14. Safety

- ranch never closes a workspace, tab or pane that it did not create. To remove anything, it needs the operator's consent (`apply` to be designed, §15).
- ranch never deletes a memory folder. A removed agent's folder is reported as orphaned.
- Tests use throwaway servers with their own HOME; the operator's session is never a test target.

## 15. Decisions and open questions

Decided (2026-11-16):
- Q1. Plugin id `colingagnon.ranch`. Binary `ranch`. Repo and crate `herdr-ranch`. License MIT.
- Q2. File location: `--config`, then `./ranch.toml`, then the default (§5). ranch names the file on stderr.
- Q3. `apply` adds only, with no consent prompts (§7.1).
- Q4. A program that the operator stops stays stopped until the next server start (§8.2).
- Q7. Starts are typed with a leading space as ` ranch run` (§8.2).
- Q10. herdr hooks, not a long-running watcher (§8.1).

Open:
- Q5. Repos, env and ports per workspace: in scope for 0.1.0 (operator, 2026-11-16). Tracked in issue #1, with its open questions (clones or worktrees, private repos, port range, env for plain shells).
- Q6. Migration of existing memory stores and conversations into per-agent folders (low priority; the target path may change).
- Q11. Claude Code 2.1.346 does not connect Remote Control again after a new login (observed 2026-12-21). An agent that started while the login was expired stays offline until someone types `/remote-control` in it. A preflight check of the login (§8.4) keeps such agents from starting before the login.
- Q8. Mouse focus and subagent memory: still to verify. (`--name` sets the Remote Control session title, so each session has its agent id as title: Claude Code docs, 2026-12-13.)
- Q9. Windows support (herdr supports it; ranch assumes POSIX shells and Unix sockets today).

## 16. Risks

| Risk | Effect | Mitigation |
|---|---|---|
| `[[events]] on = "workspace.focused"` is not in herdr's plugin docs (they list only `worktree.created`). A herdr release could change or remove it. | Programs no longer start on focus. Programs that already run are not affected. | A fact test (`event_hook_runs_on_workspace_focus`) fails at once on a herdr build without it; run the default suite against each new herdr release. Fallback design: one long-running listener that subscribes to `workspace.focused` on the socket (documented socket API; built and tested in an earlier prototype). When ranch has users, open an issue with herdr to ask that the event be documented and kept. |
| Typed start lines depend on the shell's history settings | Without `ignorespace`, the short ` ranch run` line appears in history | Document the shell setting. The line is short and holds no secrets: argv and env stay in ranch state. |
| `resume_agents_on_restore = false` is a per-user herdr setting | Agents that ranch does not manage also lose eager native resume | Document; `ranch status` warns when it is not set. |

## 17. Repos, env files and ports

Issue #1. Decided 2026-11-16: in scope for 0.1.0. **Tested**: examples 14 (repos), 15 (env files), 16 (ports), e11–e14 (errors); `tests/commands.rs` (status drift, export round trip); unit tests for tokens, ports and URLs.

### 17.1 Layout

Everything lives beside `ranch.toml`, so a setup is one portable folder:

```
<setup>/                           the folder of ranch.toml
  ranch.toml
  .ranch/env/<repo>/.env           shared env per repo (operator-owned; secrets live here)
  .ranch/env/<repo>/.env.local     template with tokens (optional)
  .ranch/checkouts/<repo>/         ranch's source cache: a clone that nobody works in

<workspace cwd>/<path>/            the workspace's own checkout of the repo
  .env        -> <setup>/.ranch/env/<repo>/.env   symlink
  .env.local                       rendered from the template for this workspace
```

Tools such as Vite, Next.js and dotenv-flow load `.env` and then `.env.local`, and `.env.local` wins: shared values in `.env`, per-workspace values in `.env.local`.

### 17.2 Config

```toml
[[repo]]
name = "app"
url = "git@github.com:org/app.git"     # anything `git clone` accepts; ./ or ../ is relative to ranch.toml
ref = "main"                           # optional; default: the remote's default branch
ports = { web = [3000, 3099] }         # optional; name = [from, to]

[[workspace]]
label = "web"
cwd = "~/work/web"                     # created by apply when the workspace has repos
repos = ["app", { name = "api", path = "backend" }]   # path default: the repo name
vars = { db = "web_dev" }              # tokens {var.<name>}
env = { NODE_ENV = "development" }     # inherited by every tab and pane

  [[workspace.tab]]
  label = "dev"
  repo = "app"                         # cwd = this workspace's checkout of app
  command = ["npm", "run", "dev"]
  env = { PORT = "{port.web}" }
```

Checks (in addition to §5.4): repo names are unique and slugs; a workspace uses only defined repos, each once; checkout paths are unique in a workspace; port names are unique across all repos, ranges are valid (`from <= to`, non-zero); a workspace with ports needs a slug id; `repo` and `cwd` are not both set on one node; a token with a known namespace and an unknown name is an error.

### 17.3 Tokens

One syntax: `{namespace.name}`.

| Token | Value |
|---|---|
| `{port.<name>}` | This workspace's port with that name |
| `{workspace.id}`, `{workspace.label}`, `{workspace.cwd}` | The workspace |
| `{repo.<name>.path}` | Absolute path of this workspace's checkout |
| `{var.<name>}` | A value from the workspace's `vars` |
| `{session_id}` | The agent's native session (`resume` only; resolved at start) |

Tokens work in `.env.local` templates, `env` values, `command` and `resume`. Braces that do not hold a known token stay as they are, so `${HOME}` and JSON are safe. Values are resolved when a program starts (`ranch run`) and when `apply` renders `.env.local`; the state and `export` keep the tokens as written.

### 17.4 Behavior

Repos, at `apply`, before the tabs:
1. Cache: `.ranch/checkouts/<repo>` is cloned when missing, and fetched when it exists. Only the cache is fetched.
2. A missing workspace checkout: `git clone --reference-if-able <cache> --dissociate <url> <path>`, then `git checkout <ref>` when `ref` is set.
3. An existing checkout is never changed. `status` reports drift: not a git repo, another `origin` URL, uncommitted changes.
4. git runs with the operator's credentials and `GIT_TERMINAL_PROMPT=0`: a missing credential fails at once with git's message.

Env files, at each `apply`, per checkout:
- `.env`: a symlink to `.ranch/env/<repo>/.env`. A missing target is created empty. An existing regular file or a link elsewhere is left alone and reported.
- `.env.local`: rendered from `.ranch/env/<repo>/.env.local`, with a first line `# Generated by ranch from .ranch/env/<repo>/.env.local. Edit the template, not this file.` No template: no file.
- `.env` and `.env.local` are added to the checkout's `.git/info/exclude` (local, never pushed).
- ranch never reads values from `.env`.

Ports:
- Registry `<state dir>/ports.json`: `<workspace id>/<name>` -> port. A port stays with its workspace.
- A new port: the lowest port in the repo's range that is not in the registry and that can be bound on 127.0.0.1.
- A full range is an error that names the repo and the range.
- Per OS user: two OS users on one machine need ranges that do not overlap.
- `plan` and `check` allocate in memory only; `apply` saves the registry.

`plan` lists `clone` and `allocate` lines. `status` lists each checkout (ok, missing, drift), each port (free or in use), and `.env` problems. `export` writes `[[repo]]`, `repos`, `vars` and workspace `env` from state, and `repo = "<name>"` for tabs in a checkout.

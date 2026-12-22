# ranch for coding agents

This page is for a coding agent that manages a user's herdr setup with ranch. Read it before you change anything. The full specification is [SPEC.md](SPEC.md). Each folder in [examples/](examples/README.md) is one feature with a tested `ranch.toml`.

## What ranch is

ranch is a herdr plugin. One file, `ranch.toml`, declares a herdr session: workspaces, tabs, panes, the programs in them, coding agents, repos, env files and ports. `ranch apply` adds what is missing to the running herdr server. herdr hooks then start each program when its workspace first gets focus after a server start.

`apply` only adds. It never closes, moves or changes a workspace, tab, pane or checkout that exists, and it never stops a program. When the program of an existing tab changes, `plan` shows `update`, and the new program runs at its next start. Something in herdr that is not in the file is reported as an extra and left alone.

## Files

| Path | What it is | Who edits it |
|---|---|---|
| `ranch.toml` | The declared setup | The user, or you with the user's approval |
| `.ranch/env/<repo>/.env` | Shared env of a repo, linked into each checkout. Secrets live here. | The user |
| `.ranch/env/<repo>/.env.local` | Template, rendered per workspace with tokens | The user |
| `.ranch/checkouts/<repo>/` | ranch's source cache. Nobody works in it. | ranch only |
| `<workspace>/AGENTS.md` | With `agents_md`: notes for agents, written at each `apply`, if its first line is ranch's marker | The template, not the file |
| `~/.claude/agent-memory/<workspace>/<agent>/` | An agent's memory, with `memory = "own"` | The agent |

The ranch file is found in this order: `--config <file>`, then `./ranch.toml`, then the plugin config folder. ranch names the file it uses on stderr.

## The safe workflow

1. Read `ranch.toml` and `ranch status` first. `status` shows each pane (dormant, started, missing), each agent and its memory, and a list of problems.
2. Change `ranch.toml`. Keep the user's comments and order.
3. Run `ranch check`. It finds every error before anything changes.
4. Run `ranch plan`. Show the user what `apply` would do.
5. Run `ranch apply` only when the user agrees.
6. Run `ranch status` again, and report what changed.

Use `--session <name>` on `plan`, `apply`, `status` and `export` when you work on a session that is not the one you run in.

## Rules

- Do not run `ranch apply` without the user's approval. It changes the running server.
- Do not create, close or move tabs or panes by hand to change the layout. Change `ranch.toml`, then apply.
- Do not edit anything in `.ranch/` except the env files, and those only when the user asks. Never copy secrets out of `.ranch/env/`.
- Do not delete a checkout or a memory folder. ranch never deletes them, and nor should you.
- Do not stop the herdr server (`herdr server stop`). That ends every program and agent in the session.
- Do not type into another agent's pane. Use the agent's id to message it.
- `ranch export` writes the live server as TOML. Use it to compare, not to overwrite the user's file.

## The file in short

Top level: `agents_md` (opt-in: `true` or a template path), `[program.<name>]` presets, `[[repo]]` and `[[workspace]]`.

| Key | On | Meaning |
|---|---|---|
| `name`, `url`, `ref`, `ports` | repo | A git repo (any URL), its first branch, and port ranges: `ports = { web = [38100, 38199] }` |
| `label`, `id`, `cwd` | workspace | Sidebar label, slug id (default: the label), folder (relative to the ranch file, or `~/...`) |
| `repos` | workspace | Repos checked out in this workspace: `["web"]` or `[{ name = "web", path = "site" }]` |
| `vars`, `env` | workspace | Values for `{var.<name>}`, and env for every program in the workspace |
| `label`, `cwd`, `repo`, `env` | tab, pane | Tab or pane label; folder, or the folder of a repo checkout |
| `command`, `resume`, `start` | tab, pane | argv of the program; argv to resume an agent (`{session_id}`); `focus` (default) or `eager` |
| `split`, `ratio`, `panes` | tab, split | `right` or `down`, size of the first child, child nodes |
| `program` | tab, pane | A preset name: the preset's `command`, `resume`, `start`, `env`, `kind`, `memory`; the tab's own keys win |
| `agent`, `kind`, `memory` | tab, pane | Agent slug, `claude`, and `default` (Claude's own, the default), `own` or `none` |

Tokens in commands, env values and `.env.local` templates: `{port.<name>}`, `{workspace.id}`, `{workspace.label}`, `{workspace.cwd}`, `{repo.<name>.path}`, `{var.<name>}`.

## Agents

- An agent's id is `<workspace id>/<agent>`, for example `web/reviewer`. Agents use the id to address each other. A tab label is not an agent name.
- ranch starts each agent with `--name <id>`. With `memory = "own"` it also gives the agent its own memory folder, so agents in the same folder do not share one memory.
- An agent resumes its own conversation when its workspace gets focus after a restart.
- An agent that the user reaches remotely needs `start = "eager"`. Without it, the agent starts only when someone opens its workspace.
- `preflight` checks (for example `claude auth status`) run before a program starts. A failed check blocks the program, and its pane shows the reason. After the user fixes the cause, the user types `ranch run` in the pane. Claude Code does not connect Remote Control again after a new login, so an agent that started before the login needs `/remote-control` typed in it.
- A hand-typed `claude` in an agent's pane gets the flags of the agent's declared `command`, for example `--remote-control`.
- To restart an agent with a changed program: the user exits the agent, then types `ranch run` in its pane. That starts a new conversation, because herdr drops the session id when the agent exits. To keep the conversation, run this in the pane before `ranch run`, with the id that Claude Code prints at exit: `herdr pane report-agent-session $HERDR_PANE_ID --source herdr:claude --agent claude --agent-session-id <id>`. Typing `claude` there does not use the declared flags.
- To find another agent, run `herdr agent list`. The agent id is in `terminal_title_stripped`; use that entry's `pane_id`. Claude Code agents can also message the session that has the id as its name.
- With `agents_md` in `ranch.toml`, each workspace folder gets an `AGENTS.md` from a template. Change the template, not the file. Claude Code skips `AGENTS.md` when a `CLAUDE.md` exists in the folder or in a parent folder, so put shared rules in the template, not in a `CLAUDE.md` above the workspaces. Do not import files from outside the workspace folder in `CLAUDE.md` or `AGENTS.md`: Claude Code asks the user to approve such an import in each folder.

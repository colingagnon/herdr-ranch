# herdr-ranch

Declarative workspaces for [herdr](https://herdr.dev). One TOML file declares your workspaces, tabs, panes, the programs in them, and your coding agents. ranch builds what is missing, starts each program only when you open its workspace, and can give each agent its own memory.

> **Status:** early draft (0.1). Linux and macOS. Tested with herdr 0.9.5.

## What it does

- **One file, whole session.** Workspaces, tabs, splits, working folders, env and commands, in `ranch.toml`.
- **Nothing runs until you need it.** A program starts the first time its workspace gets focus after a server start. Dormant workspaces cost nothing.
- **Survives restarts.** After a cold herdr restart, programs start again with their env (herdr itself drops both), and agents resume their own conversations.
- **Agents with their own memory (opt-in).** With `memory = "own"`, two Claude Code agents in the same folder no longer share one memory store.
- **Safe to re-run.** `ranch apply` only adds what is missing. It never closes or moves anything.

## Install

ranch is a herdr plugin written in Rust. Install needs a Rust toolchain (`cargo`):

```bash
herdr plugin install colingagnon/herdr-ranch
```

herdr runs `cargo build --release --locked` during install. The binary is then at `<plugin root>/target/release/ranch`. To find the plugin root:

```bash
herdr plugin list --plugin colingagnon.ranch --json
```

In every pane that ranch starts a program in, `ranch` is already on PATH. For your other shells, and for the first `apply`, put it on your PATH yourself, for example with a link in `~/.local/bin`. Run `ranch` in the folder of your `ranch.toml`, or pass `--config <file>`.

### Required herdr setting

herdr resumes every agent at once after a restart. To keep dormant agents dormant, turn that off in herdr's `config.toml`:

```toml
[session]
resume_agents_on_restore = false
```

herdr still records each agent's session; ranch resumes it when you open the workspace. This setting applies to all your agents.

## Quick start

`ranch.toml`:

```toml
[[workspace]]
label = "web"
cwd = "~/work/web"

  [[workspace.tab]]
  label = "Reviewer"
  agent = "reviewer"
  kind = "claude"
  command = ["claude"]
  resume = ["claude", "--resume", "{session_id}"]

  [[workspace.tab]]
  label = "dev"
  split = "right"
  panes = [
    { label = "server", command = ["npm", "run", "dev"], env = { PORT = "3000" } },
    { label = "shell" },
  ]
```

Then, in a herdr pane:

```bash
ranch check     # check the file; changes nothing
ranch plan      # show what apply would do; changes nothing
ranch apply     # create what is missing
ranch status    # health, and what runs where
```

## Commands

| Command | Does | Changes the server |
|---|---|---|
| `ranch check` | Checks the file | no |
| `ranch plan` | Shows what `apply` would create, update, keep, or leave as extra. `--exit-code`: exit 2 when changes are pending. | no |
| `ranch apply` | Creates what is missing, and records changed programs for their next start. Never closes, moves or stops anything. | adds only |
| `ranch status` | Hooks, the herdr setting, each pane (dormant / started / missing), each agent's memory, orphaned memory, quarantine, the wrapper, and a list of problems | no |
| `ranch export` | Writes a ranch file from the live server (`--output FILE`, `--force`). Panes that ranch manages are exact; for other panes, comments show what runs there. | no |

All commands take `--session <name>` (default: the current session). `plan`, `apply` and `status` take `--json`.

Start from an existing session:

```bash
ranch export --output ranch.toml   # then edit: copy the suggestions you want
ranch plan                         # check the result against the server
```

ranch looks for the file in this order: `--config <path>`, `./ranch.toml`, then `~/.config/herdr/plugins/config/colingagnon.ranch/ranch.toml`. It prints the file it uses on stderr.

## How programs start

- `start = "focus"` (the default): the pane is a plain shell until its workspace gets focus. Then ranch starts the program in it.
- `start = "eager"`: the program starts at once, and again after each server start. Use it for agents that you reach remotely: they are up before anyone opens their tab. See [example 20](docs/examples/20-always-on-agent/ranch.toml).
- The workspace that has focus starts at once, after `apply` and after a server start.
- Each program starts at most once per server run. If you stop it, it stays stopped until the next server start, or until you type `ranch run` in its pane.
- To change a program that runs: edit the file, run `ranch apply`, exit the program, and type `ranch run` in its pane. An agent then starts a new conversation. [Example 19](docs/examples/19-change-a-program/ranch.toml) shows how to resume the old one. After a herdr restart, all of this happens without you.

ranch starts a program by typing a short line into the pane's shell: ` ranch run`, with a leading space. Most shells keep such lines out of history:

| Shell | Setting |
|---|---|
| bash | `HISTCONTROL=ignorespace` or `ignoreboth` (the Ubuntu default) |
| zsh | `setopt HIST_IGNORE_SPACE` |
| fish | by default |

`ranch run` then becomes the program, with its env. Your shell stays underneath.

ranch runs no process of its own. herdr calls it from two hooks: at server start, and when a workspace gets focus.

## Repos, env files and ports

```toml
[[repo]]
name = "app"
url = "git@github.com:org/app.git"     # anything git clone accepts
ports = { web = [3000, 3099] }

[[workspace]]
label = "web"
cwd = "~/work/web"                     # created by apply if missing
repos = ["app"]                        # checkout at ~/work/web/app
vars = { db = "web_dev" }

  [[workspace.tab]]
  label = "dev"
  repo = "app"                         # runs in the checkout
  command = ["npm", "run", "dev"]
  env = { PORT = "{port.web}" }
```

Beside `ranch.toml`:

| Path | What |
|---|---|
| `.ranch/env/<repo>/.env` | Shared env, linked into every checkout as `.env`. Put secrets here; ranch never reads it. |
| `.ranch/env/<repo>/.env.local` | Template, rendered into each checkout's `.env.local` with that workspace's tokens |
| `.ranch/checkouts/<repo>/` | ranch's source cache. New checkouts clone from it; nobody works in it. |

- **Repos:** `apply` clones missing checkouts. It never changes an existing checkout: no fetch, no pull. `status` reports drift (another `origin`, uncommitted changes).
- **Tokens:** `{port.<name>}`, `{workspace.id}`, `{workspace.label}`, `{workspace.cwd}`, `{repo.<name>.path}` and `{var.<name>}`, in commands, env values and templates. Other braces, such as `${HOME}`, stay as they are. A typo such as `{port.wbe}` is an error.
- **Ports:** each workspace gets its own stable port per name, from the repo's range. Port names are unique across repos. The registry is per OS user, so two OS users on one machine need ranges that do not overlap.
- `.env` and `.env.local` go into each checkout's `.git/info/exclude`, so they are never committed by accident.

## Agents and memory

```toml
agent = "reviewer"    # identity: <workspace id>/reviewer
kind = "claude"       # Claude Code adapter
memory = "own"        # opt-in; the default leaves Claude's memory as it is; "none" turns it off
```

- The identity is `<workspace id>/<agent>`. The workspace id is its label, or `id = "..."` when the label is not a slug.
- ranch starts Claude Code with `--settings <file> --name <identity>`. With `memory = "own"`, the settings file points `autoMemoryDirectory` at `~/.claude/agent-memory/<workspace>/<agent>`. ranch creates that folder and never deletes it.
- Shared facts for all agents of a workspace belong in `AGENTS.md` or `CLAUDE.md`, not in memory.

### Program presets

Agent tabs often repeat the same `command`, `resume`, `kind` and `memory`. Declare them once and use them by name:

```toml
[program.claude-remote]
kind = "claude"
memory = "own"
command = ["claude", "--remote-control"]
resume = ["claude", "--remote-control", "--resume", "{session_id}"]

[[workspace]]
label = "web"
cwd = "~/work/web"

  [[workspace.tab]]
  label = "Reviewer"
  agent = "reviewer"
  program = "claude-remote"
```

A key on the tab wins over the preset's key, and `env` merges. A preset holds no `agent`, `label`, `cwd` or `repo`. ranch does not read the flags, so a preset works the same for any program or agent CLI. See [example 18](docs/examples/18-program-presets/ranch.toml).

### Preflight checks (opt-in)

A program can need something that ranch cannot see, for example a login. Declare checks, and ranch runs them in the pane before it starts the program:

```toml
[[program.claude-remote.preflight]]
check  = ["claude", "auth", "status"]   # exit 0 = ready
repair = ["claude", "auth", "login"]    # optional; runs in the pane
```

- When a check fails, the pane runs the `repair` in the foreground, then the check again. When many panes start at once, one pane runs the repair and the others wait for it: one login serves all agents.
- Without a `repair`, or when it fails, the program is blocked. The pane shows the reason and goes back to its shell. Fix the cause, then type `ranch run` in the pane or focus the workspace again. Nothing retries by itself.
- A check that runs longer than 10 seconds fails.

Claude Code does not connect Remote Control again after a new login. An agent that starts while the login is expired stays offline until you type `/remote-control` in it. A login check prevents that. See [example 21](docs/examples/21-preflight/ranch.toml).

### An AGENTS.md in each workspace (opt-in)

```toml
agents_md = true                    # ranch's template
# agents_md = "AGENTS.template.md"  # or your own, with tokens
```

`apply` writes an `AGENTS.md` into each workspace folder. ranch's template tells agents how ids work, how to find and message another agent with the herdr CLI, and that the layout comes from `ranch.toml`. ranch replaces only files that it wrote (they start with a marker line), leaves your own `AGENTS.md` alone, and writes no new file in a folder inside a git repo. Claude Code skips `AGENTS.md` when it finds a `CLAUDE.md` in that folder or a parent folder, so do not keep a `CLAUDE.md` above your workspaces. See [example 17](docs/examples/17-agents-md/ranch.toml).

### The `claude` wrapper

A `claude` that you type by hand does not get these flags. The wrapper fixes that, with nothing to install: in each pane that ranch starts a program in, the start line puts a folder with `ranch` and a `claude` link to it first on that shell's PATH. Exit the agent, type `claude`, and it gets its identity back. The declared program itself runs without the wrapper.

To get the same in panes that ranch does not start (plain shells), link it yourself, in a folder before the real `claude` on your PATH:

```bash
mkdir -p ~/.local/share/ranch/bin
ln -s "<plugin root>/target/release/ranch" ~/.local/share/ranch/bin/claude
export PATH="$HOME/.local/share/ranch/bin:$PATH"   # in your shell profile
```

| Where you type `claude` | What happens |
|---|---|
| A declared agent's pane | Its `--settings` and `--name` are added, and the flags of its declared `command` that you did not type (for example `--remote-control`). A subcommand such as `claude auth login` gets only `--settings` and `--name`. |
| Another pane in a workspace where an agent has `memory = "own"` | Memory goes to `~/.claude/agent-memory/_quarantine`, with a warning |
| Anywhere else | The real `claude` runs unchanged |

## Documentation

- [docs/agents.md](docs/agents.md): for a coding agent that manages your setup. Point your agent at it.
- [docs/examples/](docs/examples/README.md): one folder per feature. Each `ranch.toml` explains itself; the test suite runs every example.
- [docs/SPEC.md](docs/SPEC.md): the full specification, decisions and open questions.

## Risks

- ranch uses herdr's `workspace.focused` plugin event, which herdr's plugin docs do not list yet. A test in this repo fails at once if a herdr release removes it. See [SPEC §16](docs/SPEC.md#16-risks).
- `resume_agents_on_restore = false` affects all agents, including agents that ranch does not manage.

## Development

```bash
cargo test --workspace                                       # default suites: free, no login needed
cargo test --test live_claude -- --ignored --test-threads 1  # real Claude Code: uses your login and tokens
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

The default suites start throwaway herdr servers with their own temporary HOME. They never touch your running session. They need `herdr` on PATH (or `HERDR_TESTKIT_BIN`) and `script` from util-linux. See [AGENTS.md](AGENTS.md) for the layout and rules.

## License

[MIT](LICENSE)

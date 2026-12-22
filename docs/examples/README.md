# Examples

Each folder is one example. `ranch.toml` is the config, and its comments explain the feature. `expect.toml` is what herdr must show after `apply`. The test suite runs every example (`cargo test --test examples`), so these files are always correct for the current code.

Each example runs with the plugin installed, so its herdr hooks are active: `ranch boot` at server start, and `ranch on-focus` on each workspace focus.

## Features

| Example | Shows |
|---|---|
| [01-one-workspace](01-one-workspace/ranch.toml) | The smallest config: one workspace, one tab |
| [02-tabs](02-tabs/ranch.toml) | Several tabs, each in its own folder |
| [03-several-workspaces](03-several-workspaces/ranch.toml) | Several workspaces, in sidebar order |
| [04-split](04-split/ranch.toml) | Two panes side by side, with a size ratio |
| [05-nested-splits](05-nested-splits/ranch.toml) | Splits inside splits; three panes in one split |
| [06-env](06-env/ranch.toml) | Environment variables per tab, split and pane |
| [07-command](07-command/ranch.toml) | Start a program in a pane at once (`start = "eager"`) |
| [08-home-paths](08-home-paths/ranch.toml) | Paths that start with `~` |
| [09-start-on-focus](09-start-on-focus/ranch.toml) | Start commands only when their workspace opens (default) |
| [10-agent-resume](10-agent-resume/ranch.toml) | An agent that resumes its own conversation on focus |
| [11-agent-memory](11-agent-memory/ranch.toml) | Agent identity, and its own memory per agent |
| [12-claude-wrapper](12-claude-wrapper/ranch.toml) | Identity for a `claude` typed by hand; quarantine; pass-through |
| [13-apply-again](13-apply-again/ranch.toml) | Run `apply` again after a change: adds only what is missing; where the file is found |
| [14-repos](14-repos/ranch.toml) | Git repos, one checkout per workspace, from a source cache |
| [15-env-files](15-env-files/ranch.toml) | A shared `.env` per repo, and a `.env.local` per workspace from a template |
| [16-ports](16-ports/ranch.toml) | Stable ports per workspace from each repo's ranges |
| [17-agents-md](17-agents-md/ranch.toml) | An `AGENTS.md` in each workspace folder, from one template (opt-in) |
| [18-program-presets](18-program-presets/ranch.toml) | Program presets: `command`, `resume`, `env` and agent keys declared once, used by name |
| [19-change-a-program](19-change-a-program/ranch.toml) | Change the program of an existing tab: `apply` records it, the next start uses it |
| [20-always-on-agent](20-always-on-agent/ranch.toml) | An agent that starts with herdr and resumes, with no visit to its tab |
| [21-preflight](21-preflight/ranch.toml) | Checks that must pass before a program starts, with one repair for many panes |

## Errors

The config is checked in full before herdr changes. A bad config changes nothing.

| Example | Error |
|---|---|
| [e01-no-tabs](e01-no-tabs/ranch.toml) | A workspace with no tabs |
| [e02-missing-folder](e02-missing-folder/ranch.toml) | A folder that does not exist |
| [e03-duplicate-workspace](e03-duplicate-workspace/ranch.toml) | Two workspaces with one label |
| [e04-split-needs-two-panes](e04-split-needs-two-panes/ranch.toml) | A split with one pane |
| [e05-unknown-key](e05-unknown-key/ranch.toml) | A typo in a key |
| [e06-start-needs-command](e06-start-needs-command/ranch.toml) | `start` without `command` |
| [e07-duplicate-agent](e07-duplicate-agent/ranch.toml) | One agent declared twice |
| [e08-agent-needs-command](e08-agent-needs-command/ranch.toml) | An agent without `command` |
| [e09-agent-id-not-slug](e09-agent-id-not-slug/ranch.toml) | An agent id that is not a slug |
| [e10-workspace-needs-id](e10-workspace-needs-id/ranch.toml) | Agents in a workspace whose label is not a slug |
| [e11-unknown-repo](e11-unknown-repo/ranch.toml) | A workspace uses an undefined repo |
| [e12-duplicate-port-name](e12-duplicate-port-name/ranch.toml) | Two repos with one port name |
| [e13-unknown-token](e13-unknown-token/ranch.toml) | A typo in a token |
| [e14-repo-and-cwd](e14-repo-and-cwd/ranch.toml) | `repo` and `cwd` on one tab |
| [e15-unknown-program](e15-unknown-program/ranch.toml) | A `program` that is not declared |
| [e16-agent-in-program](e16-agent-in-program/ranch.toml) | An `agent` in a program preset |

## Add an example

1. Make a folder: `NN-name` for a feature, `eNN-name` for an error.
2. Write `ranch.toml`. Start it with comments that explain the feature to a user.
3. Write `expect.toml`. The keys are documented at the top of `tests/examples.rs`.
4. Add a row to this file. A test fails if an example is not listed.
5. Run `EXAMPLE=NN cargo test --test examples`.

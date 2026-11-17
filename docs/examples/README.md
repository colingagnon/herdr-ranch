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

## Add an example

1. Make a folder: `NN-name` for a feature, `eNN-name` for an error.
2. Write `ranch.toml`. Start it with comments that explain the feature to a user.
3. Write `expect.toml`. The keys are documented at the top of `tests/examples.rs`.
4. Add a row to this file. A test fails if an example is not listed.
5. Run `EXAMPLE=NN cargo test --test examples`.

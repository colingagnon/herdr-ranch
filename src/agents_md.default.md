# Workspace {workspace.label}

This folder is the workspace `{workspace.id}` in a herdr session. ranch declares the session in a `ranch.toml` file.

## Agents

- Each agent has an id `<workspace>/<agent>`. The agents in this workspace have ids that start with `{workspace.id}/`. A tab label is not an agent id.
- To find an agent, run `herdr agent list`. The agent id is in `terminal_title_stripped`. Use the `pane_id` of that entry.
- To message an agent:
  - Claude Code: send a message to the session with the agent id as its name.
  - Any agent: `herdr agent prompt <pane_id> "<text>"`.
- Do not type into another agent's pane with `herdr pane` commands.

## Layout

- The workspaces, tabs and panes, and the programs in them, come from `ranch.toml`. Do not create, close or move tabs or panes to change the layout. Ask the user to change `ranch.toml`.
- Do not stop the herdr server. That ends every program and agent in the session.

//! The `ranch` binary: the command line, and one call per command.
//!
//! All behavior lives in the `herdr_ranch` library. When the binary runs
//! under an agent's name (a link such as `claude` -> `ranch`), it acts as
//! that agent's wrapper instead.

#![warn(missing_docs, clippy::missing_docs_in_private_items)]

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use herdr_ranch::herdr::Client;
use herdr_ranch::hooks::Hook;
use herdr_ranch::{agent, apply, diff, export, hooks, plan, run, status};

/// Exit code of `ranch plan --exit-code` when changes are pending.
const EXIT_PENDING: u8 = 2;

/// Declarative herdr workspaces.
#[derive(Parser)]
#[command(name = "ranch", version, about, long_about = None)]
struct Cli {
    /// The command to run.
    #[command(subcommand)]
    command: Cmd,
}

/// The `ranch` commands.
#[derive(Subcommand)]
enum Cmd {
    /// Check a ranch file. Changes nothing.
    Check(ConfigArg),
    /// Show what `apply` would do. Changes nothing.
    Plan {
        /// Where the ranch file is.
        #[command(flatten)]
        config: ConfigArg,
        /// Which session, and the output format.
        #[command(flatten)]
        target: Target,
        /// Exit with code 2 when changes are pending (1 stays for errors).
        #[arg(long)]
        exit_code: bool,
    },
    /// Create what is missing on the herdr server. Never removes anything.
    Apply {
        /// Where the ranch file is.
        #[command(flatten)]
        config: ConfigArg,
        /// Which session, and the output format.
        #[command(flatten)]
        target: Target,
    },
    /// Show ranch's health and what runs where. Changes nothing.
    Status(Target),
    /// Write a ranch file from the live server. Changes nothing.
    Export {
        /// Which session.
        #[command(flatten)]
        target: Target,
        /// Write to this file instead of stdout.
        #[arg(long, short, value_name = "FILE")]
        output: Option<PathBuf>,
        /// Overwrite the output file if it exists.
        #[arg(long, requires = "output")]
        force: bool,
    },
    /// Become this pane's program. ranch types this into dormant panes.
    #[command(hide = true)]
    Run,
    /// herdr `[[startup]]` hook.
    #[command(hide = true)]
    Boot,
    /// herdr `workspace.focused` hook.
    #[command(hide = true, name = "on-focus")]
    OnFocus,
}

/// Where the ranch file is.
#[derive(Args)]
struct ConfigArg {
    /// Ranch file. Default: ./ranch.toml, then the plugin config folder.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
}

/// Which herdr session, and the output format.
#[derive(Args)]
struct Target {
    /// herdr session. Default: the current one.
    #[arg(long, value_name = "NAME")]
    session: Option<String>,
    /// Print JSON instead of text.
    #[arg(long)]
    json: bool,
}

impl Target {
    /// A client for the chosen session.
    fn client(&self) -> Result<Client> {
        Client::new(self.session.as_deref())
    }
}

fn main() -> ExitCode {
    let result = match agent::wrapper_for_this_process() {
        Some(wrapper) => wrapper().map(|()| ExitCode::SUCCESS),
        None => dispatch(Cli::parse()),
    };
    result.unwrap_or_else(|e| {
        eprintln!("ranch: {e:#}");
        ExitCode::FAILURE
    })
}

/// Run one command.
fn dispatch(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Cmd::Check(c) => {
            let plan = plan::load(c.config.as_deref())?;
            println!("ok: {} workspace(s)", plan.workspaces.len());
        }
        Cmd::Plan {
            config,
            target,
            exit_code,
        } => {
            let (plan, client) = (plan::load(config.config.as_deref())?, target.client()?);
            let diff = diff::diff(&client, &plan)?;
            diff.print(client.session(), target.json, false)?;
            if exit_code && diff.is_pending() {
                return Ok(ExitCode::from(EXIT_PENDING));
            }
        }
        Cmd::Apply { config, target } => {
            let (plan, client) = (plan::load(config.config.as_deref())?, target.client()?);
            apply::apply(&client, &plan)?.print(client.session(), target.json, true)?;
        }
        Cmd::Status(target) => status::status(&target.client()?)?.print(target.json)?,
        Cmd::Export {
            target,
            output,
            force,
        } => {
            export::write(
                &export::export(&target.client()?)?,
                output.as_deref(),
                force,
            )?;
        }
        Cmd::Run => run::exec()?,
        Cmd::Boot => hooks::run(Hook::Boot)?,
        Cmd::OnFocus => hooks::run(Hook::OnFocus)?,
    }
    Ok(ExitCode::SUCCESS)
}

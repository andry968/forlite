//! CLI entry point for `forlite-mcp`.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use rmcp::ServiceExt;

use formcp::install;
use formcp::transport::state_file_path;
use formcp::ForliteMcp;

#[derive(Parser, Debug)]
#[command(
    name = "forlite-mcp",
    version,
    about = "Forlite MCP stdio bridge (AI agent access to the open forlite case)"
)]
struct Cli {
    /// Path to active.json (defaults to FORLITE_STATE_FILE or ~/.forlite/active.json).
    #[arg(long, env = "FORLITE_STATE_FILE")]
    state_file: Option<PathBuf>,

    /// Alternative name for --state-file (same as env FORLITE_STATE_FILE).
    #[arg(long = "config", hide = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Print copy-paste config snippets for supported MCP harnesses.
    PrintConfig {
        /// State file path to include in the snippets.
        #[arg(long, env = "FORLITE_STATE_FILE")]
        state_file: Option<PathBuf>,
    },
    /// Install the `forlite` entry into detected harness configs (or one harness).
    Install {
        /// Only this harness: claude-code, claude-desktop, cursor, codex, opencode, hermes-agent, pi.
        #[arg(long)]
        harness: Option<String>,
        #[arg(long, env = "FORLITE_STATE_FILE")]
        state_file: Option<PathBuf>,
    },
    /// Remove the `forlite` entry from harness configs.
    Disconnect {
        #[arg(long)]
        harness: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let explicit = cli.config.as_ref().or(cli.state_file.as_ref());
    let state_file = state_file_path(explicit.map(|p| p.as_path()));

    match cli.command {
        None => {
            let server = ForliteMcp::new(state_file);
            let running = server.serve(rmcp::transport::io::stdio_pipes()).await?;
            running.waiting().await?;
        }
        Some(Command::PrintConfig { state_file: sf }) => {
            let sf = state_file_path(sf.as_deref().or(explicit.map(|p| p.as_path())));
            print!("{}", install::print_config_text(&sf.to_string_lossy()));
        }
        Some(Command::Install {
            harness,
            state_file: sf,
        }) => {
            let sf = state_file_path(sf.as_deref().or(explicit.map(|p| p.as_path())));
            let home = install::home_dir();
            let sf_str = sf.to_string_lossy().to_string();
            let outcomes = match harness.as_deref() {
                Some(id) => vec![install::install_harness(&home, id, &sf_str)],
                None => install::install_detected(&home, &sf_str),
            };
            println!("{}", serde_json::to_string_pretty(&outcomes)?);
        }
        Some(Command::Disconnect { harness }) => {
            let home = install::home_dir();
            let outcomes = match harness.as_deref() {
                Some(id) => vec![install::disconnect_harness(&home, id)],
                None => install::disconnect_detected(&home),
            };
            println!("{}", serde_json::to_string_pretty(&outcomes)?);
        }
    }
    Ok(())
}

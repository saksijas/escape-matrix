//! `room` — the Room binary (spec §15.1, §15.4).

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "room",
    version,
    about = "Room: headless multi-agent ideation chamber"
)]
#[command(arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

/// Each v0 task adds its own subcommands here, fenced `// v0 Task <n>`.
#[derive(Debug, Subcommand)]
enum Command {}

fn main() {
    // `arg_required_else_help` makes clap exit before `None` reaches here.
    if let Some(command) = Cli::parse().command {
        match command {}
    }
}

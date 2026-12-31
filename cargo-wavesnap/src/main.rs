//! `cargo wavesnap`: review and draw snapshots of recordings.
//!
//! A failing [`assert_snapshot`](wavesnap::assert_snapshot) writes the new snapshot next to the
//! accepted one as `<name>.wave.new` (a *pending* snapshot). This tool finds pending snapshots
//! in the workspace and accepts or rejects them:
//!
//! | Command | |
//! |---|---|
//! | `cargo wavesnap pending` | list pending snapshots (`new` or `changed`) |
//! | `cargo wavesnap review` | interactive review: list, diff, time cursor, zoom (keys: `?`, see the `tui` module) |
//! | `cargo wavesnap review --plain` | one diff at a time, press `a`ccept `r`eject `s`kip `q`uit (`A`/`R`/`S`: all remaining); also when piped |
//! | `cargo wavesnap accept [FILTER]` | accept all pending snapshots whose path contains `FILTER` (a whole path selects just that one) |
//! | `cargo wavesnap reject [FILTER]` | delete them instead |
//! | `cargo wavesnap report [--open]` | write an HTML page with all pending snapshots (images, `.wave` diffs, commands) to `target/wavesnap/report.html` |
//! | `cargo wavesnap show FILE` | draw a snapshot file |
//! | `cargo wavesnap diff OLD NEW` | draw the differences of two files; exit code 1 if they differ |
//!
//! Accepting moves the pending picture (`.svg.new` or `.md.new`) along with the snapshot; accepting
//! and rejecting both delete that of the differences (`.diff.svg` or `.diff.html`).
//!
//! `review` and `report` show a snapshot as its test does, which a file next to it says (`.review`).
//! `show` and `diff` only have the recordings: they draw curves of all signals.
//!
//! Pending snapshots are searched in the workspace root (`--root` overrides it), skipping
//! `target` and hidden directories. Drawings fit the terminal width (`COLUMNS` overrides it)
//! and use colors on a terminal (`NO_COLOR`, `CLICOLOR_FORCE`).
//!
//! Exit codes: 0 success, 1 `diff` found differences, 2 error.

mod pending;
mod report;
mod review;
mod tui;

use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use wavesnap::View;
use wavesnap::render::{TermOptions, terminal, terminal_diff};

use crate::pending::{Pending, Problem, find, load, matching, workspace_root};

/// Invoked as `cargo wavesnap ...`: cargo passes `wavesnap` as the first argument.
#[derive(Parser)]
#[command(name = "cargo", bin_name = "cargo")]
enum Cargo {
    Wavesnap(Cli),
}

/// Review and draw snapshots of recordings.
#[derive(Args)]
#[command(version)]
struct Cli {
    /// Where to look for pending snapshots [default: the workspace root].
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List pending snapshots.
    Pending,
    /// Review pending snapshots: an interactive view on a terminal, a prompt otherwise.
    Review {
        /// Use the prompt even on a terminal.
        #[arg(long)]
        plain: bool,
    },
    /// Accept pending snapshots whose path contains FILTER (all without FILTER).
    Accept { filter: Option<String> },
    /// Reject (delete) pending snapshots whose path contains FILTER (all without FILTER).
    Reject { filter: Option<String> },
    /// Write an HTML page with all pending snapshots.
    Report {
        /// Where to write it [default: target/wavesnap/report.html under the root].
        #[arg(long)]
        output: Option<PathBuf>,
        /// Open it in the browser.
        #[arg(long)]
        open: bool,
    },
    /// Draw a snapshot file.
    Show { file: PathBuf },
    /// Draw the differences between two snapshot files.
    Diff { old: PathBuf, new: PathBuf },
}

fn main() -> ExitCode {
    let Cargo::Wavesnap(cli) = Cargo::parse();
    match run(cli) {
        Ok(code) => code,
        Err(message) => {
            // Parse errors are complete rustc-style reports already.
            if message.starts_with("error: ") {
                eprint!("{message}");
            } else {
                eprintln!("error: {message}");
            }
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    let root = || cli.root.clone().unwrap_or_else(workspace_root);
    let pending_in =
        |root: &PathBuf| find(root).map_err(|e| format!("can't search `{}`: {e}", root.display()));
    let opts = term_options();
    match cli.command {
        Command::Pending => {
            list(&pending_in(&root())?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Review { plain } => {
            let pending = pending_in(&root())?;
            if pending.is_empty() {
                println!("no pending snapshots");
                return Ok(ExitCode::SUCCESS);
            }
            // The TUI on a terminal; single keys with --plain; lines when piped.
            let term = console::Term::stdout();
            let interactive = term.is_term() && io::stdin().is_terminal();
            let result = if interactive && !plain {
                tui::run(pending)
            } else if interactive {
                review::review(&pending, &mut review::Keys(term), &mut io::stdout(), &opts)
            } else {
                let mut lines = review::Lines(io::stdin().lock());
                review::review(&pending, &mut lines, &mut io::stdout(), &opts)
            };
            let summary = result.map_err(|e| e.to_string())?;
            println!(
                "\n{} accepted, {} rejected, {} skipped",
                summary.accepted, summary.rejected, summary.skipped
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Accept { filter } => Ok(resolve(
            &pending_in(&root())?,
            filter.as_deref(),
            "accepted",
            |p| p.accept(None),
        )),
        Command::Reject { filter } => Ok(resolve(
            &pending_in(&root())?,
            filter.as_deref(),
            "rejected",
            Pending::reject,
        )),
        Command::Report { output, open } => {
            let root = root();
            let pending = pending_in(&root)?;
            let path = output.unwrap_or_else(|| root.join("target/wavesnap/report.html"));
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("can't create `{}`: {e}", dir.display()))?;
            }
            std::fs::write(&path, report::report(&pending))
                .map_err(|e| format!("can't write `{}`: {e}", path.display()))?;
            println!("wrote {} ({} pending)", path.display(), pending.len());
            if open {
                open_in_browser(&path)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Show { file } => {
            let shown = file.display().to_string();
            let snapshot = load(&file, &shown)?;
            print!("{}", terminal(&snapshot.recording, &View::default(), &opts));
            Ok(ExitCode::SUCCESS)
        }
        Command::Diff { old, new } => {
            let old = load(&old, &old.display().to_string())?;
            let new = load(&new, &new.display().to_string())?;
            let diff = wavesnap::diff(&old.recording, &new.recording);
            if diff.is_empty() {
                println!("no differences");
                return Ok(ExitCode::SUCCESS);
            }
            print!(
                "{}",
                terminal_diff(
                    &old.recording,
                    &new.recording,
                    &diff,
                    &View::default(),
                    &opts
                )
            );
            Ok(ExitCode::FAILURE)
        }
    }
}

/// Accepts or rejects the pending snapshots matching `filter`. One that fails doesn't stop the
/// others.
fn resolve(
    all: &[Pending],
    filter: Option<&str>,
    done: &str,
    action: fn(&Pending) -> Result<(), Problem>,
) -> ExitCode {
    let selected = matching(all.to_vec(), filter);
    if selected.is_empty() {
        println!(
            "no pending snapshots{}",
            filter.map_or(String::new(), |f| format!(" match `{f}`"))
        );
    }
    let mut code = ExitCode::SUCCESS;
    for p in &selected {
        match action(p) {
            Ok(()) => println!("{done} {}", p.shown),
            Err(e) => {
                eprintln!("error: {}: {e}", p.shown);
                code = ExitCode::from(2);
            }
        }
    }
    code
}

/// One line per pending snapshot, plus how to review them.
fn list(pending: &[Pending]) {
    if pending.is_empty() {
        println!("no pending snapshots");
        return;
    }
    for p in pending {
        println!("{:<7} {}", p.status(), p.shown);
    }
    println!(
        "\n{} pending; review with `cargo wavesnap review`",
        pending.len()
    );
}

/// Opens `path` with the system's default application.
fn open_in_browser(path: &std::path::Path) -> Result<(), String> {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    let status = command
        .arg(path)
        .status()
        .map_err(|e| format!("can't open `{}`: {e}", path.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("can't open `{}`: {status}", path.display()))
    }
}

/// Terminal options for stdout; the width is the terminal's unless `COLUMNS` is set.
fn term_options() -> TermOptions {
    let mut opts = TermOptions::from_env_for(&io::stdout());
    if std::env::var_os("COLUMNS").is_none()
        && let Some((_, width)) = console::Term::stdout().size_checked()
    {
        opts.width = usize::from(width);
    }
    opts
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cargo;

    #[test]
    fn cli_definition_is_valid() {
        Cargo::command().debug_assert();
    }
}

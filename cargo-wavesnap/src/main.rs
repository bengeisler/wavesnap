//! `cargo wavesnap`: reviews the recordings of wavesnap tests. The README explains how to use it.
//!
//! When a test fails, [`assert_snapshot`](wavesnap::assert_snapshot) writes the new recording next to the accepted one. Its
//! name ends with `.wave.new`, and it is called *pending* in this code. This program searches for such files, shows them, and
//! accepts or rejects them:
//!
//! - To accept one, it replaces the accepted recording and its picture.
//! - To reject one, it deletes the new files.
//! - In both cases, it also deletes the picture of the differences.
//!
//! `review` and `report` show a recording as its test does. The `.review` file next to it says how. `show` and `diff` only have
//! the recordings, so they draw all signals as curves.
//!
//! The width and the colors depend on the terminal, and on the variables `COLUMNS`, `NO_COLOR` and `CLICOLOR_FORCE`.
//!
//! The exit code is 0 if all went well, 1 if `diff` has found differences or if a branch checks less than before
//! (with `--strict`), and 2 if something went wrong.

mod base;
mod line_diff;
mod pending;
mod report;
mod review;
mod tui;

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use wavesnap::View;
use wavesnap::render::{TermOptions, terminal, terminal_diff};

use crate::base::Comparison;
use crate::pending::{Pending, Problem, find, load, matching, workspace_root};
use crate::review::Summary;

/// Invoked as `cargo wavesnap ...`: cargo passes `wavesnap` as the first argument.
#[derive(Parser)]
#[command(name = "cargo", bin_name = "cargo")]
enum Cargo {
    Wavesnap(Cli),
}

/// Review the recordings of wavesnap tests.
#[derive(Args)]
#[command(version)]
struct Cli {
    /// Where to look for recordings [default: the workspace].
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the recordings that wait for a review.
    Pending {
        #[command(flatten)]
        against: Against,
        /// Fail if the branch checks less than REV.
        #[arg(long, requires = "base")]
        strict: bool,
    },
    /// Go through all recordings that wait for a review, and accept or reject them.
    Review {
        /// Show one after the other and ask, instead of using the whole terminal.
        #[arg(long)]
        plain: bool,
        #[command(flatten)]
        against: Against,
    },
    /// Accept all recordings that wait for a review, or only those with FILTER in their path.
    Accept { filter: Option<String> },
    /// Reject them: delete the new recordings, and keep the accepted ones.
    Reject { filter: Option<String> },
    /// Write a web page with all recordings that wait for a review.
    Report {
        /// The file to write [default: target/wavesnap/report.html].
        #[arg(long)]
        output: Option<PathBuf>,
        /// Open it in the browser.
        #[arg(long)]
        open: bool,
        #[command(flatten)]
        against: Against,
        /// Fail if the branch checks less than REV.
        #[arg(long, requires = "base")]
        strict: bool,
    },
    /// Draw a `.wave` file.
    Show { file: PathBuf },
    /// Draw the differences between two `.wave` files.
    Diff { old: PathBuf, new: PathBuf },
}

/// Another state of the project to compare with.
#[derive(Args)]
struct Against {
    /// Review what this branch has changed since it started from REV, such as `main`, even if it is accepted already.
    /// This runs the tests, but doesn't change your files.
    #[arg(long, value_name = "REV")]
    base: Option<String>,
    /// Arguments for `cargo test`, such as `--all-features`. If you only run some of the tests, the recordings of the
    /// others count as not checked any more.
    #[arg(last = true, requires = "base")]
    test_args: Vec<String>,
}

impl Against {
    /// `None` without `--base`.
    fn compare(&self, root: &Path) -> Result<Option<Comparison>, String> {
        let compare = |base: &String| base::compare(root, base, &self.test_args);
        self.base.as_ref().map(compare).transpose()
    }
}

/// With `strict`, a failure if something is checked less.
fn code(comparison: &Comparison, strict: bool) -> ExitCode {
    if strict && comparison.less().next().is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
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
    let opts = term_options();
    match cli.command {
        Command::Pending { against, strict } => {
            let root = root();
            let Some(comparison) = against.compare(&root)? else {
                list(&pending_in(&root)?);
                return Ok(ExitCode::SUCCESS);
            };
            for p in &comparison.pending {
                println!("{:<9} {}", p.status(), p.shown);
            }
            print!("{}", comparison.summary());
            Ok(code(&comparison, strict))
        }
        Command::Review { plain, against } => review_all(&root(), plain, &against, &opts),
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
        Command::Report {
            output,
            open,
            against,
            strict,
        } => {
            let root = root();
            let path = output.unwrap_or_else(|| root.join("target/wavesnap/report.html"));
            let code = write_report(&root, &path, &against, strict)?;
            if open {
                open_in_browser(&path)?;
            }
            Ok(code)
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

/// The pending snapshots of the project in `root`.
fn pending_in(root: &Path) -> Result<Vec<Pending>, String> {
    find(root).map_err(|e| format!("can't search `{}`: {e}", root.display()))
}

/// `cargo wavesnap review`.
fn review_all(
    root: &Path,
    plain: bool,
    against: &Against,
    opts: &TermOptions,
) -> Result<ExitCode, String> {
    let comparison = against.compare(root)?;
    let pending = match &comparison {
        Some(comparison) => comparison.pending.clone(),
        None => pending_in(root)?,
    };
    if let Some(comparison) = &comparison {
        print!("{}", comparison.summary());
    }
    if pending.is_empty() {
        if comparison.is_none() {
            println!("no pending snapshots");
        }
        return Ok(ExitCode::SUCCESS);
    }
    // The TUI on a terminal; single keys with --plain; lines when piped.
    let term = console::Term::stdout();
    let interactive = term.is_term() && io::stdin().is_terminal();
    let result = if interactive && !plain {
        tui::run(pending)
    } else if interactive {
        review::review(&pending, &mut review::Keys(term), &mut io::stdout(), opts)
    } else {
        let mut lines = review::Lines(io::stdin().lock());
        review::review(&pending, &mut lines, &mut io::stdout(), opts)
    };
    let summary = result.map_err(|e| e.to_string())?;
    let Summary {
        accepted,
        rejected,
        skipped,
        wrong,
    } = summary;
    if comparison.is_some() {
        println!("\n{accepted} ok, {rejected} not ok, {skipped} skipped");
        for snapshot in wrong {
            println!("not ok: {snapshot}");
        }
    } else {
        println!("\n{accepted} accepted, {rejected} rejected, {skipped} skipped");
    }
    Ok(ExitCode::SUCCESS)
}

/// `cargo wavesnap report`.
fn write_report(
    root: &Path,
    path: &Path,
    against: &Against,
    strict: bool,
) -> Result<ExitCode, String> {
    let comparison = against.compare(root)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("can't create `{}`: {e}", dir.display()))?;
    }
    let (page, count) = if let Some(comparison) = &comparison {
        let count = format!("{} to look at", comparison.pending.len());
        (report::comparison(comparison), count)
    } else {
        let pending = pending_in(root)?;
        (
            report::report(&pending),
            format!("{} pending", pending.len()),
        )
    };
    std::fs::write(path, page).map_err(|e| format!("can't write `{}`: {e}", path.display()))?;
    if let Some(comparison) = &comparison {
        print!("{}", comparison.summary());
    }
    println!("wrote {} ({count})", path.display());
    Ok(comparison.map_or(ExitCode::SUCCESS, |comparison| code(&comparison, strict)))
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
fn open_in_browser(path: &Path) -> Result<(), String> {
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

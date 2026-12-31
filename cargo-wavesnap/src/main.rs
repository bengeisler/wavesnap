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
    Pending {
        #[command(flatten)]
        against: Against,
        /// Fail if something is checked less than in the base.
        #[arg(long, requires = "base")]
        strict: bool,
    },
    /// Review pending snapshots: an interactive view on a terminal, a prompt otherwise.
    Review {
        /// Use the prompt even on a terminal.
        #[arg(long)]
        plain: bool,
        #[command(flatten)]
        against: Against,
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
        #[command(flatten)]
        against: Against,
        /// Fail if something is checked less than in the base.
        #[arg(long, requires = "base")]
        strict: bool,
    },
    /// Draw a snapshot file.
    Show { file: PathBuf },
    /// Draw the differences between two snapshot files.
    Diff { old: PathBuf, new: PathBuf },
}

/// Another state of the project to compare with.
#[derive(Args)]
struct Against {
    /// Compare with the snapshots where this branch started from REV, such as `main`, whatever the branch has
    /// accepted since. Runs the tests, but changes no files of the project.
    #[arg(long, value_name = "REV")]
    base: Option<String>,
    /// Arguments for `cargo test`, such as `--all-features`. With a filter for tests, the snapshots of the others
    /// count as unchecked.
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

mod tui;

use anyhow::{bail, Context};
use cc_core::fuzzy::Fuzzy;
use cc_core::launch::{self, Action, Kind};
use cc_core::{ago, human_size, one_line, LoadOptions, Project};
use clap::{Args, Parser, Subcommand};
use std::io::IsTerminal;
use std::path::Path;

/// Browse Claude Code projects and sessions (from ~/.claude/projects) and jump back in.
///
/// With no subcommand, opens the interactive picker. Picks are handed to the shell
/// through the `cc` PowerShell function (see shell/cc.ps1); without it, the command
/// line is printed to stdout.
#[derive(Parser)]
#[command(name = "ccproj", version, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,

    /// Initial filter for the picker.
    query: Vec<String>,

    #[command(flatten)]
    common: Common,
}

#[derive(Args, Clone, Default)]
struct Common {
    /// Include temp/scratchpad projects and empty chats.
    #[arg(short, long, global = true)]
    all: bool,
    /// Emit POSIX `cd ... && claude` instead of PowerShell.
    #[arg(long, global = true)]
    sh: bool,
}

#[derive(Args, Clone, Default)]
struct ActionFlags {
    /// Start a new chat instead of resuming the latest.
    #[arg(short = 'N', long, conflicts_with_all = ["continue_", "cd"])]
    new: bool,
    /// Use `claude --continue`.
    #[arg(short = 'c', long = "continue", conflicts_with = "cd")]
    continue_: bool,
    /// Only change directory.
    #[arg(long)]
    cd: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Interactive picker (the default).
    Pick { query: Vec<String> },
    /// List projects, most recent first.
    Ls {
        /// Filter.
        query: Vec<String>,
        /// Max rows.
        #[arg(short, long)]
        n: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// List the chats of the best-matching project.
    Sessions {
        query: Vec<String>,
        #[arg(short, long, default_value_t = 20)]
        n: usize,
    },
    /// Search chat titles and prompts across every project.
    Find {
        text: Vec<String>,
        #[arg(short, long, default_value_t = 25)]
        n: usize,
    },
    /// Jump to the best-matching project and resume its latest chat.
    Go {
        query: Vec<String>,
        #[command(flatten)]
        action: ActionFlags,
    },
    /// Like `go`, but in a new Windows Terminal tab.
    Open {
        query: Vec<String>,
        #[command(flatten)]
        action: ActionFlags,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("ccproj: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let common = cli.common.clone();
    let load = |c: &Common| {
        cc_core::load(&LoadOptions { all: c.all }).context("reading ~/.claude/projects")
    };

    match cli.cmd {
        None => pick(&load(&common)?, &cli.query.join(" "), &common),
        Some(Cmd::Pick { query }) => pick(&load(&common)?, &query.join(" "), &common),
        Some(Cmd::Ls { query, n, json }) => ls(&load(&common)?, &query.join(" "), n, json, common.all),
        Some(Cmd::Sessions { query, n }) => sessions(&load(&common)?, &query.join(" "), n),
        Some(Cmd::Find { text, n }) => find(&load(&common)?, &text.join(" "), n),
        Some(Cmd::Go { query, action }) => {
            let projects = load(&common)?;
            let p = best(&projects, &query.join(" "))?;
            let (dir, act) = target_for(p, &action);
            emit(&dir, &act, &common)
        }
        Some(Cmd::Open { query, action }) => {
            let projects = load(&common)?;
            let p = best(&projects, &query.join(" "))?;
            let (dir, act) = target_for(p, &action);
            launch::open_in_terminal(&dir, &p.name(), &act)
        }
    }
}

fn pick(projects: &[Project], query: &str, common: &Common) -> anyhow::Result<()> {
    match tui::run(projects, query)? {
        None => Ok(()),
        Some(tui::Choice { dir, action, title, new_tab }) => {
            if new_tab {
                launch::open_in_terminal(&dir, &title, &action)
            } else {
                emit(&dir, &action, common)
            }
        }
    }
}

fn target_for(p: &Project, f: &ActionFlags) -> (std::path::PathBuf, Action) {
    if f.cd {
        p.launch_target(None, Kind::Cd)
    } else if f.new {
        p.launch_target(None, Kind::New)
    } else if f.continue_ {
        (p.path.clone(), Action::Continue)
    } else {
        p.launch_target(None, Kind::Resume)
    }
}

fn best<'a>(projects: &'a [Project], query: &str) -> anyhow::Result<&'a Project> {
    let ranked = Fuzzy::new().rank_projects(projects, query);
    match ranked.first() {
        Some(&i) => Ok(&projects[i]),
        None => bail!("no project matches {query:?}"),
    }
}

/// Hand the command to the `cc` wrapper (via the file in CCPROJ_EMIT) or print it.
fn emit(dir: &Path, action: &Action, common: &Common) -> anyhow::Result<()> {
    if !dir.is_dir() {
        bail!("{} no longer exists", dir.display());
    }
    let line = if common.sh { launch::sh_line(dir, action) } else { launch::powershell_line(dir, action) };
    match std::env::var_os("CCPROJ_EMIT") {
        Some(file) => std::fs::write(file, &line).context("writing CCPROJ_EMIT")?,
        None => println!("{line}"),
    }
    Ok(())
}

struct Paint {
    on: bool,
}

impl Paint {
    fn new() -> Self {
        Paint { on: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() }
    }
    fn c(&self, code: &str, s: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    fn dim(&self, s: &str) -> String {
        self.c("2", s)
    }
    fn bold(&self, s: &str) -> String {
        self.c("1", s)
    }
    fn cyan(&self, s: &str) -> String {
        self.c("36", s)
    }
    fn red(&self, s: &str) -> String {
        self.c("31", s)
    }
}

fn ls(projects: &[Project], query: &str, n: Option<usize>, json: bool, all: bool) -> anyhow::Result<()> {
    let order = if all && query.trim().is_empty() {
        (0..projects.len()).collect()
    } else {
        Fuzzy::new().rank_projects(projects, query)
    };
    let rows = order.iter().take(n.unwrap_or(usize::MAX)).map(|&i| &projects[i]);
    if json {
        let v: Vec<&Project> = rows.collect();
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let p = Paint::new();
    let rows: Vec<&Project> = rows.collect();
    let name_w = rows.iter().map(|r| r.name().chars().count()).max().unwrap_or(10).min(32);
    for r in rows {
        let name = format!("{:<name_w$}", one_line(&r.name(), name_w));
        let name = if r.exists { p.bold(&name) } else { p.red(&name) };
        let title = match (r.chats().first(), r.parent_name()) {
            (Some(c), _) => one_line(c.session.title(), 70),
            (None, Some(parent)) => format!("(folder in {parent}, no chats)"),
            _ => String::new(),
        };
        println!(
            "{:>4}  {:>3}  {:>6}  {}  {}",
            p.cyan(&ago(r.last_active)),
            r.chats().len(),
            p.dim(&human_size(r.total_size())),
            name,
            p.dim(&title),
        );
    }
    Ok(())
}

fn sessions(projects: &[Project], query: &str, n: usize) -> anyhow::Result<()> {
    let proj = best(projects, query)?;
    let p = Paint::new();
    println!("{}  {}", p.bold(&proj.name()), p.dim(&proj.path.to_string_lossy()));
    for c in proj.chats().into_iter().take(n) {
        let s = c.session;
        let branch = match c.via_name() {
            Some(v) => format!(" (via {v})"),
            None => s.git_branch.as_deref().map(|b| format!(" [{b}]")).unwrap_or_default(),
        };
        println!(
            "{:>4}  {}  {}{}",
            p.cyan(&ago(s.last_active)),
            p.dim(&s.id[..8.min(s.id.len())]),
            one_line(s.title(), 80),
            p.dim(&branch)
        );
    }
    Ok(())
}

fn find(projects: &[Project], text: &str, n: usize) -> anyhow::Result<()> {
    let all: Vec<(&Project, &cc_core::Session)> =
        projects.iter().flat_map(|p| p.sessions.iter().map(move |s| (p, s))).collect();
    let refs: Vec<&cc_core::Session> = all.iter().map(|(_, s)| *s).collect();
    let order = Fuzzy::new().rank_sessions(&refs, text);
    let p = Paint::new();
    for &i in order.iter().take(n) {
        let (proj, s) = all[i];
        println!(
            "{:>4}  {:<20}  {}  {}",
            p.cyan(&ago(s.last_active)),
            p.bold(&one_line(&proj.name(), 20)),
            one_line(s.title(), 70),
            p.dim(&s.id[..8.min(s.id.len())]),
        );
    }
    Ok(())
}

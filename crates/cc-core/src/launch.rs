//! Turning a pick into something runnable: a PowerShell line, or a new Windows Terminal tab.

use std::path::Path;
use std::process::Command;

/// What the user asked for, before it's resolved against a project/chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Resume,
    New,
    Cd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `claude --resume <id>`
    Resume(String),
    /// `claude --continue` (most recent chat in that folder)
    Continue,
    /// Plain `claude`
    New,
    /// Just go to the folder.
    Cd,
}

impl Action {
    pub fn claude_args(&self) -> Option<Vec<String>> {
        match self {
            Action::Resume(id) => Some(vec!["--resume".into(), id.clone()]),
            Action::Continue => Some(vec!["--continue".into()]),
            Action::New => Some(vec![]),
            Action::Cd => None,
        }
    }
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Resume => "resume",
            Kind::New => "new chat",
            Kind::Cd => "cd",
        }
    }

    /// Resume <-> New (Cd stays Cd).
    pub fn flipped(self) -> Kind {
        match self {
            Kind::Resume => Kind::New,
            Kind::New => Kind::Resume,
            Kind::Cd => Kind::Cd,
        }
    }
}

fn enter_kind_file() -> Option<std::path::PathBuf> {
    Some(dirs::cache_dir()?.join("ccproj").join("enter-mode"))
}

/// What Enter does on a project (not a specific chat): resume its latest chat, or start a new one.
/// Shared by the picker and the launcher; toggled with ctrl+t and remembered.
pub fn enter_kind() -> Kind {
    match enter_kind_file().and_then(|f| std::fs::read_to_string(f).ok()).as_deref().map(str::trim) {
        Some("new") => Kind::New,
        _ => Kind::Resume,
    }
}

pub fn set_enter_kind(kind: Kind) {
    let Some(f) = enter_kind_file() else { return };
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(f, if kind == Kind::New { "new" } else { "resume" });
}

/// Variables a running Claude Code session sets for its own children. If ccproj was started from
/// inside a session (e.g. `install.ps1` run by Claude), these would leak into every tab it opens
/// and the new claude would think it's a child of a session that no longer exists: no colours, no
/// status line.
const SESSION_VARS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "AI_AGENT",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
];
const SESSION_PREFIXES: &[&str] =
    &["CLAUDE_CODE_SESSION", "CLAUDE_CODE_CHILD", "CLAUDE_CODE_MESSAGING"];

fn is_session_var(name: &str) -> bool {
    SESSION_VARS.contains(&name) || SESSION_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Strip [`SESSION_VARS`] from a child's environment.
pub fn scrub_session_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(is_session_var) {
            cmd.env_remove(k);
        }
    }
}

/// The claude invocation to use: `$CCPROJ_CLAUDE` (e.g. `claude --model opus`) or `claude`.
pub fn claude_cmd() -> String {
    std::env::var("CCPROJ_CLAUDE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.contains(';'))
        .unwrap_or_else(|| "claude".into())
}

fn claude_line(args: Vec<String>) -> String {
    let mut line = claude_cmd();
    for a in args {
        line.push(' ');
        line.push_str(&a);
    }
    line
}

/// Single-quoted PowerShell literal.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// e.g. `Set-Location -LiteralPath 'C:\dev\x'; claude --resume 1234`
pub fn powershell_line(dir: &Path, action: &Action) -> String {
    let mut out = format!("Set-Location -LiteralPath {}", ps_quote(&dir.to_string_lossy()));
    if let Some(args) = action.claude_args() {
        out.push_str("; ");
        out.push_str(&claude_line(args));
    }
    out
}

/// POSIX flavour for Git Bash and friends.
pub fn sh_line(dir: &Path, action: &Action) -> String {
    let d = dir.to_string_lossy().replace('\\', "/");
    let mut out = format!("cd '{}'", d.replace('\'', r"'\''"));
    if let Some(args) = action.claude_args() {
        out.push_str(" && ");
        out.push_str(&claude_line(args));
    }
    out
}

/// Open a new tab in the most recent Windows Terminal window (or a new window if none),
/// running claude inside pwsh so the shell stays after claude exits.
pub fn open_in_terminal(dir: &Path, title: &str, action: &Action) -> anyhow::Result<()> {
    let shell = if which("pwsh") { "pwsh" } else { "powershell" };
    let mut cmd = Command::new("wt");
    // wt hands its own environment to the new tab.
    scrub_session_env(&mut cmd);
    cmd.args(["-w", "0", "new-tab", "--title", title, "-d"]).arg(dir);
    cmd.arg(shell).arg("-NoLogo").arg("-NoExit");
    if let Some(args) = action.claude_args() {
        // `;` is wt's own command separator, so the -Command payload must not contain one
        // (claude_cmd() refuses values with `;`).
        cmd.arg("-Command").arg(claude_line(args));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()?;
    Ok(())
}

fn which(exe: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|p| p.join(format!("{exe}.exe")).is_file())
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        let line = powershell_line(Path::new(r"C:\it's\here"), &Action::Resume("abc".into()));
        let c = claude_cmd(); // `claude`, or $CCPROJ_CLAUDE
        assert_eq!(line, format!(r"Set-Location -LiteralPath 'C:\it''s\here'; {c} --resume abc"));
        assert_eq!(sh_line(Path::new(r"C:\a b"), &Action::New), format!("cd 'C:/a b' && {c}"));
    }

    #[test]
    fn session_vars() {
        assert!(is_session_var("CLAUDECODE"));
        assert!(is_session_var("CLAUDE_CODE_SESSION_ID"));
        assert!(is_session_var("CLAUDE_CODE_CHILD_SESSION"));
        assert!(!is_session_var("CLAUDE_CONFIG_DIR"));
        assert!(!is_session_var("CLAUDE_CODE_USE_BEDROCK"));
        assert!(!is_session_var("CCPROJ_CLAUDE"));
    }
}

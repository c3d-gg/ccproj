# ccproj

Every Claude Code project and chat on your machine, one keypress away. Find a chat and press
Enter to get `cd <folder>; claude --resume <id>`, either in your current shell or in a new
Windows Terminal tab.

It comes as a terminal picker (`cc`) and a gpui launcher window you summon with `ctrl+alt+c`.
Both read the history Claude Code already keeps in `~/.claude/projects`.

![launcher](docs/launcher.png)

Started Claude in `dev` instead of the project folder? Search anyway. Folders inside `dev` show up
while you type, and chats started in `dev` that worked in `tile-forge` are listed under it, marked
**via dev**:

![nested search](docs/nested-search.png)

*(Screenshots use generated demo data. See `scripts/demo-data.py`.)*

## Install (Windows)

Needs [rustup](https://rustup.rs), Windows Terminal, PowerShell 7 and Claude Code.

```powershell
./install.ps1             # build, copy to ~/.local/bin, add `cc` to $PROFILE, start the launcher at login
./install.ps1 -NoStartup  # same, without the login shortcut
./install.ps1 -Uninstall  # undo all of it
```

`rust-toolchain.toml` pins Rust 1.100.1, because gpui 0.3 needs ≥ 1.95. rustup fetches it for this
folder only.

## Terminal: `cc`

| | |
|---|---|
| `cc` | picker: type to filter, `enter` resumes the latest chat in this shell, `tab` picks a specific chat |
| `cc orbit` | picker, pre-filtered |
| `cc go orbit` | straight to `orbit-idle`'s latest chat (`-N` new chat, `-c` `--continue`, `--cd` just cd) |
| `cc open orbit` | same, in a new Windows Terminal tab |
| `cc ls [query] [--json]` | projects, most recent first |
| `cc sessions <query>` | chats in a project |
| `cc find <words>` | search chat titles and prompts across all projects |
| `-a` / `--all` | include temp/scratchpad folders, empty chats and nested folders |

Picker keys: `enter` resume · `ctrl+o` resume in a new tab · `ctrl+n` new chat · `ctrl+t` resume/new
toggle (see below) · `ctrl+g` cd only ·
`tab`/`→` chats · `ctrl+a` select the query · `ctrl+backspace` delete a word · `esc` back/clear/quit.

`ccproj.exe` can't change its parent shell's directory. The `cc` function (`shell/cc.ps1`) hands it
a temp file through `CCPROJ_EMIT`, then runs the line it writes there and adds it to history.
Without the wrapper the line goes to stdout, so from bash: `eval "$(ccproj go orbit --sh)"`.

## Launcher: `ccproj-gui`

It stays running in the background with no window. `ctrl+alt+c` shows it on the monitor your mouse
is on, and clicking away or `esc` hides it again. Running `ccproj-gui.exe` again just shows the
existing window.

`enter` / double-click resume in a new Windows Terminal tab · `ctrl+t` or click the
**resume | new chat** switch to flip what `enter` does (`shift+enter` does the other one) ·
`ctrl+n` new chat in the folder ·
`ctrl+g` open the folder · `ctrl+c` copy the command · `ctrl+a` select the query · `ctrl+r` rescan ·
`ctrl+q` quit. `--query <text>` opens it with a filter typed in.

### Resume or start fresh

`ctrl+t` switches `enter` on a project between **resume** (its latest chat) and **new chat** (plain
`claude` in that folder). The choice is shared by `cc` and the launcher and kept across runs, in
`%LOCALAPPDATA%\ccproj\enter-mode`. Picking a specific chat with `tab` always resumes that chat.

## Nested projects

A project folder is a **container** if it holds 3+ projects directly and isn't a code project
itself, like `Documents` or `dev`. For each container:

- **Subfolders** up to 2 levels deep that look like projects (`.git`, `Cargo.toml`, `package.json`,
  `project.godot`, `go.mod`, `CLAUDE.md`, …) are listed. They only appear while you're typing a
  filter, marked `in dev`. `ctrl+n` starts a chat there.
- **Its chats are scanned for paths under it.** A chat that mentions `dev\tile-forge` 4+ times
  also shows under `tile-forge`, marked **via dev**. Resuming it runs from `dev`, because Claude
  Code stores chats by the folder they started in.

## Settings

Environment variables:

- `CCPROJ_HOTKEY`: launcher hotkey, e.g. `win+alt+c`, `ctrl+alt+f12` (or pass `--hotkey`). Default
  `ctrl+alt+c`.
- `CCPROJ_CLAUDE`: the claude command to run, e.g. `claude --dangerously-skip-permissions`.
- `CLAUDE_CONFIG_DIR`: honoured, same as Claude Code.

## How it reads chats

- **Only the ends of each file.** Chat logs can be 150 MB+, so each `<session>.jsonl` is read only
  at its head (cwd, git branch, first prompt) and its tail (AI title, last prompt, last activity).
- **Cached.** Results are kept in `%LOCALAPPDATA%\ccproj\` and keyed on file size and modification
  time. A full scan of ~300 chats takes ~0.3 s cold and ~0.05 s warm, so the launcher rescans
  every time it opens.
- **Container scans are incremental.** These read whole files, but chat logs are append-only, so
  each file is read once and later runs only read the new bytes.
- **The folder comes from the chats.** Each project's real path is taken from the chats' `cwd`,
  because the folder names under `~/.claude/projects` are lossy: `\`, `:` and `-` all become `-`.

## Notes

- **Started from inside Claude Code?** A Claude session passes its own variables (`CLAUDECODE`,
  `CLAUDE_CODE_SESSION_ID`, …) to everything it starts, and Windows Terminal hands them on to new
  tabs, where a new claude can start without colour or a status line. ccproj strips these before
  opening a tab.
- **Windows only for now.** The core and CLI are mostly portable. The launcher's hotkey and
  show/hide are Win32, and launching assumes Windows Terminal + `pwsh`.
- **Old chats disappear.** Claude Code deletes chat logs after 30 days by default. Raise
  `cleanupPeriodDays` in `~/.claude/settings.json` to keep them longer. Expect a couple of GB a
  month with heavy use.
- **`cc` shadows MinGW's `cc.exe`,** but only in interactive PowerShell. Build tools spawn
  executables directly and aren't affected.
- **Layout:** `crates/cc-core` (scan, cache, nested detection, fuzzy ranking, launch commands),
  `crates/ccproj` (CLI + ratatui TUI), `crates/ccproj-gui` (gpui window, Win32 hotkey).

## License

MIT

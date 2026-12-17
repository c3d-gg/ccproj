//! Interactive picker. Draws on stderr so stdout stays free for the chosen command.

use cc_core::fuzzy::Fuzzy;
use cc_core::launch::{Action, Kind};
use cc_core::{ago, human_size, one_line, Chat, Project, Session};
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use std::io::{stderr, Stderr};
use std::path::PathBuf;

pub struct Choice {
    pub dir: PathBuf,
    pub title: String,
    pub action: Action,
    /// Open in a new Windows Terminal tab instead of this shell.
    pub new_tab: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    Projects,
    Sessions,
}

struct App<'a> {
    projects: &'a [Project],
    fuzzy: Fuzzy,
    focus: Focus,
    pquery: String,
    squery: String,
    pview: Vec<usize>,
    sview: Vec<usize>,
    plist: ListState,
    slist: ListState,
    status: Option<String>,
    /// Ctrl+A: the whole query is selected; the next edit replaces it.
    selected: bool,
    /// What enter does on a project: resume its latest chat or start a new one (ctrl+t).
    enter_kind: Kind,
}

const ACCENT: Color = Color::Rgb(217, 119, 87);

impl<'a> App<'a> {
    fn new(projects: &'a [Project], query: &str) -> Self {
        let mut app = App {
            projects,
            fuzzy: Fuzzy::new(),
            focus: Focus::Projects,
            pquery: query.to_string(),
            squery: String::new(),
            pview: Vec::new(),
            sview: Vec::new(),
            plist: ListState::default(),
            slist: ListState::default(),
            status: None,
            selected: false,
            enter_kind: cc_core::launch::enter_kind(),
        };
        app.refilter_projects();
        app
    }

    fn project(&self) -> Option<&'a Project> {
        let i = *self.pview.get(self.plist.selected()?)?;
        Some(&self.projects[i])
    }

    fn chat(&self) -> Option<Chat<'a>> {
        let p = self.project()?;
        let i = *self.sview.get(self.slist.selected()?)?;
        p.chats().get(i).copied()
    }

    /// The chat details/launch refer to: the selected one, or the project's newest.
    fn current_chat(&self) -> Option<Chat<'a>> {
        if self.focus == Focus::Sessions {
            self.chat()
        } else {
            self.project()?.chats().first().copied()
        }
    }

    fn refilter_projects(&mut self) {
        self.pview = self.fuzzy.rank_projects(self.projects, &self.pquery);
        self.plist.select(if self.pview.is_empty() { None } else { Some(0) });
        self.reset_sessions();
    }

    fn reset_sessions(&mut self) {
        self.squery.clear();
        self.refilter_sessions();
    }

    fn refilter_sessions(&mut self) {
        self.sview = match self.project() {
            Some(p) => {
                let chats = p.chats();
                let refs: Vec<&Session> = chats.iter().map(|c| c.session).collect();
                self.fuzzy.rank_sessions(&refs, &self.squery)
            }
            None => Vec::new(),
        };
        self.slist.select(if self.sview.is_empty() { None } else { Some(0) });
    }

    fn query_mut(&mut self) -> &mut String {
        match self.focus {
            Focus::Projects => &mut self.pquery,
            Focus::Sessions => &mut self.squery,
        }
    }

    fn requery(&mut self) {
        match self.focus {
            Focus::Projects => self.refilter_projects(),
            Focus::Sessions => self.refilter_sessions(),
        }
    }

    fn step(&mut self, delta: isize) {
        let (state, len) = match self.focus {
            Focus::Projects => (&mut self.plist, self.pview.len()),
            Focus::Sessions => (&mut self.slist, self.sview.len()),
        };
        if len == 0 {
            return;
        }
        let cur = state.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, len as isize - 1) as usize;
        state.select(Some(next));
        if self.focus == Focus::Projects {
            self.reset_sessions();
        }
    }

    fn choose(&mut self, kind: Kind, new_tab: bool) -> Option<Choice> {
        let p = self.project()?;
        let chat = if self.focus == Focus::Sessions { self.chat() } else { None };
        let (dir, action) = p.launch_target(chat, kind);
        if !dir.is_dir() {
            self.status = Some(format!("{} no longer exists", dir.display()));
            return None;
        }
        Some(Choice { dir, title: p.name(), action, new_tab })
    }

    /// A picked chat is always resumed; a project follows the toggle.
    fn enter(&mut self, new_tab: bool) -> Option<Choice> {
        let kind = if self.focus == Focus::Sessions { Kind::Resume } else { self.enter_kind };
        self.choose(kind, new_tab)
    }

    /// Ok(Some(choice)) to finish, Ok(None) to keep going, Err(()) to quit.
    fn key(&mut self, k: KeyEvent) -> Result<Option<Choice>, ()> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        self.status = None;
        let was_selected = std::mem::take(&mut self.selected);
        match k.code {
            KeyCode::Char('a') if ctrl => self.selected = !self.query_mut().is_empty(),
            KeyCode::Backspace | KeyCode::Delete if was_selected => {
                self.query_mut().clear();
                self.requery();
            }
            // Terminals send ctrl+backspace as ctrl+h or as backspace with ctrl held.
            KeyCode::Backspace | KeyCode::Char('h') if ctrl => {
                cc_core::delete_word(self.query_mut());
                self.requery();
            }
            KeyCode::Char('c') if ctrl => return Err(()),
            KeyCode::Char('n') if ctrl => return Ok(self.choose(Kind::New, alt)),
            KeyCode::Char('g') if ctrl => return Ok(self.choose(Kind::Cd, false)),
            KeyCode::Char('o') if ctrl => return Ok(self.enter(true)),
            KeyCode::Char('t') if ctrl => {
                self.enter_kind = self.enter_kind.flipped();
                cc_core::launch::set_enter_kind(self.enter_kind);
            }
            KeyCode::Enter => return Ok(self.enter(alt)),
            KeyCode::Char('u') | KeyCode::Char('w') if ctrl => {
                self.query_mut().clear();
                self.requery();
            }
            KeyCode::Char('j') if ctrl => self.step(1),
            KeyCode::Char('k') if ctrl => self.step(-1),
            KeyCode::Char(c) if !ctrl => {
                if was_selected {
                    self.query_mut().clear();
                }
                self.query_mut().push(c);
                self.requery();
            }
            KeyCode::Backspace => {
                if self.query_mut().pop().is_some() {
                    self.requery();
                } else if self.focus == Focus::Sessions {
                    self.focus = Focus::Projects;
                }
            }
            KeyCode::Down => self.step(1),
            KeyCode::Up => self.step(-1),
            KeyCode::PageDown => self.step(10),
            KeyCode::PageUp => self.step(-10),
            KeyCode::Home => self.step(-100_000),
            KeyCode::End => self.step(100_000),
            KeyCode::Tab | KeyCode::Right => {
                if self.focus == Focus::Projects && !self.sview.is_empty() {
                    self.focus = Focus::Sessions;
                }
            }
            KeyCode::BackTab | KeyCode::Left => self.focus = Focus::Projects,
            KeyCode::Esc => {
                if self.focus == Focus::Sessions {
                    if self.squery.is_empty() {
                        self.focus = Focus::Projects;
                    } else {
                        self.reset_sessions();
                    }
                } else if !self.pquery.is_empty() {
                    self.pquery.clear();
                    self.refilter_projects();
                } else {
                    return Err(());
                }
            }
            _ => {}
        }
        Ok(None)
    }
}

struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(stderr(), SetCursorStyle::DefaultUserShape, LeaveAlternateScreen);
    }
}

pub fn run(projects: &[Project], query: &str) -> anyhow::Result<Option<Choice>> {
    if projects.is_empty() {
        anyhow::bail!("no Claude projects found in {}", cc_core::claude_projects_dir().display());
    }
    enable_raw_mode()?;
    execute!(stderr(), EnterAlternateScreen, SetCursorStyle::BlinkingBar)?;
    let _guard = Guard;
    let mut term: Terminal<CrosstermBackend<Stderr>> = Terminal::new(CrosstermBackend::new(stderr()))?;

    let mut app = App::new(projects, query);
    loop {
        term.draw(|f| draw(f, &mut app))?;
        if let Event::Key(k) = event::read()? {
            if k.kind != KeyEventKind::Press {
                continue;
            }
            match app.key(k) {
                Err(()) => return Ok(None),
                Ok(Some(choice)) => return Ok(Some(choice)),
                Ok(None) => {}
            }
        }
    }
}

fn draw(f: &mut Frame, app: &mut App) {
    let [top, mid, foot] =
        Layout::vertical([Constraint::Length(3), Constraint::Min(5), Constraint::Length(1)]).areas(f.area());
    draw_query(f, app, top);

    let [left, right] = Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(mid);
    draw_projects(f, app, left);

    let [sessions, details] = Layout::vertical([Constraint::Min(4), Constraint::Length(8)]).areas(right);
    draw_sessions(f, app, sessions);
    draw_details(f, app, details);

    let hint = match &app.status {
        Some(msg) => Line::from(Span::styled(format!(" {msg}"), Style::new().fg(Color::Red))),
        None => Line::from(vec![
            key(" enter"),
            Span::raw(match (app.focus, app.enter_kind) {
                (Focus::Projects, Kind::New) => " new chat  ",
                _ => " resume  ",
            }),
            key("^o"), Span::raw(" new tab  "),
            key("^t"),
            Span::raw(match app.enter_kind {
                Kind::New => " resume/[new]  ",
                _ => " [resume]/new  ",
            }),
            key("^n"), Span::raw(" new chat  "),
            key("^g"), Span::raw(" cd only  "),
            key("tab"), Span::raw(" chats  "),
            key("esc"), Span::raw(" back/quit"),
        ])
        .dim(),
    };
    f.render_widget(Paragraph::new(hint), foot);
}

fn key(s: &str) -> Span<'_> {
    Span::styled(s, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))
}

fn panel(title: Line<'_>, focused: bool) -> Block<'_> {
    let b = Block::bordered().border_type(BorderType::Rounded).title(title);
    if focused {
        b.border_style(Style::new().fg(ACCENT))
    } else {
        b.border_style(Style::new().dark_gray())
    }
}

fn draw_query(f: &mut Frame, app: &App, area: Rect) {
    let (label, q, count) = match app.focus {
        Focus::Projects => ("projects", &app.pquery, format!("{}/{}", app.pview.len(), app.projects.len())),
        Focus::Sessions => (
            "chats",
            &app.squery,
            format!("{}/{}", app.sview.len(), app.project().map(|p| p.chats().len()).unwrap_or(0)),
        ),
    };
    let prompt = Span::styled("› ", Style::new().fg(ACCENT).bold());
    let line = if app.selected {
        Line::from(vec![prompt, Span::styled(q.as_str(), Style::new().bg(Color::Rgb(90, 58, 44)))])
    } else if q.is_empty() {
        Line::from(vec![prompt, Span::styled(format!("search {label}…"), Style::new().dark_gray())])
    } else {
        Line::from(vec![prompt, Span::raw(q.as_str())])
    };
    // The terminal's own cursor (a blinking bar, see `run`): at the start of the placeholder,
    // or after the text. Hidden while the query is selected.
    if !app.selected {
        let typed = if q.is_empty() { 0 } else { Line::from(q.as_str()).width() as u16 };
        let x = (area.x + 3 + typed).min(area.right().saturating_sub(2));
        f.set_cursor_position((x, area.y + 1));
    }
    let block = panel(Line::from(format!(" claude · {label} ")).bold(), true)
        .title_bottom(Line::from(format!(" {count} ")).right_aligned().dim());
    f.render_widget(Paragraph::new(line).block(block), area);
}

fn draw_projects(f: &mut Frame, app: &mut App, area: Rect) {
    let width = area.width.saturating_sub(4) as usize;
    let items: Vec<ListItem> = app
        .pview
        .iter()
        .map(|&i| {
            let p = &app.projects[i];
            let n = p.chats().len();
            let count = if n == 0 { String::new() } else { n.to_string() };
            let parent = p.parent_name().filter(|_| p.is_nested_only()).map(|n| format!(" in {n}")).unwrap_or_default();
            let name_w = width.saturating_sub(5 + count.len() + 2);
            let name = one_line(&p.name(), name_w);
            let room = name_w.saturating_sub(name.chars().count());
            let parent = if room > 4 { format!(" {}", one_line(parent.trim(), room - 1)) } else { String::new() };
            let pad = name_w.saturating_sub(name.chars().count() + parent.chars().count());
            let name_style = if !p.exists {
                Style::new().fg(Color::Red).crossed_out()
            } else if p.is_nested_only() {
                Style::new().fg(Color::Gray)
            } else {
                Style::new()
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:>4} ", ago(p.last_active)), Style::new().fg(Color::Cyan)),
                Span::styled(name, name_style),
                Span::styled(parent, Style::new().dark_gray().italic()),
                Span::raw(" ".repeat(pad + 1)),
                Span::styled(count, Style::new().dark_gray()),
            ]))
        })
        .collect();
    let focused = app.focus == Focus::Projects;
    let list = List::new(items)
        .block(panel(Line::from(" projects "), focused))
        .highlight_style(highlight(focused))
        .highlight_symbol("▌");
    f.render_stateful_widget(list, area, &mut app.plist);
}

fn highlight(focused: bool) -> Style {
    if focused {
        Style::new().bg(Color::Rgb(60, 40, 34)).add_modifier(Modifier::BOLD)
    } else {
        Style::new().bg(Color::Rgb(40, 40, 40))
    }
}

fn draw_sessions(f: &mut Frame, app: &mut App, area: Rect) {
    let Some(p) = app.project() else {
        f.render_widget(panel(Line::from(" chats "), false), area);
        return;
    };
    let width = area.width.saturating_sub(4) as usize;
    let chats = p.chats();
    let items: Vec<ListItem> = app
        .sview
        .iter()
        .filter_map(|&i| chats.get(i))
        .map(|c| {
            let s = c.session;
            let (tag, tag_style) = match c.via_name() {
                Some(v) => (format!(" via {v}"), Style::new().fg(Color::Yellow).dim()),
                None => (
                    s.git_branch.as_deref().map(|b| format!(" {b}")).unwrap_or_default(),
                    Style::new().fg(Color::Magenta).dim(),
                ),
            };
            let title_w = width.saturating_sub(5 + tag.chars().count());
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:>4} ", ago(s.last_active)), Style::new().fg(Color::Cyan)),
                Span::raw(one_line(s.title(), title_w)),
                Span::styled(tag, tag_style),
            ]))
        })
        .collect();
    let focused = app.focus == Focus::Sessions;
    let path = p.path.to_string_lossy();
    let mut title = vec![Span::raw(" "), Span::raw(one_line(&path, width.saturating_sub(4))), Span::raw(" ")];
    if !p.path_known {
        title.push(Span::styled("(path guessed) ", Style::new().fg(Color::Yellow)));
    }
    let list = List::new(items)
        .block(panel(Line::from(title), focused))
        .highlight_style(highlight(focused))
        .highlight_symbol("▌");
    f.render_stateful_widget(list, area, &mut app.slist);
}

fn draw_details(f: &mut Frame, app: &App, area: Rect) {
    let block = panel(Line::from(" details "), false);
    let Some(c) = app.current_chat() else {
        let msg = match app.project() {
            Some(p) if p.exists => "No chats here yet. ctrl+n starts one in this folder.",
            _ => "",
        };
        f.render_widget(Paragraph::new(Line::from(msg).dark_gray()).block(block), area);
        return;
    };
    let s = c.session;
    let mut meta = vec![
        Span::styled(s.id.clone(), Style::new().dark_gray()),
        Span::raw("  "),
        Span::styled(human_size(s.size), Style::new().dark_gray()),
    ];
    if let Some(started) = s.started {
        meta.push(Span::styled(
            format!("  started {}", started.with_timezone(&chrono::Local).format("%b %d %H:%M")),
            Style::new().dark_gray(),
        ));
    }
    let mut lines = vec![Line::from(Span::raw(s.title().to_string()).bold()), Line::from(meta)];
    if let Some(v) = c.via {
        lines.push(Line::from(Span::styled(
            format!("started in {} — resumes there", v.display()),
            Style::new().fg(Color::Yellow).dim(),
        )));
    }
    if let Some(fp) = &s.first_prompt {
        lines.push(Line::from(vec![Span::styled("first ", Style::new().fg(ACCENT)), Span::raw(fp.clone())]));
    }
    if let Some(lp) = s.last_prompt.as_ref().filter(|lp| Some(*lp) != s.first_prompt.as_ref()) {
        lines.push(Line::from(vec![Span::styled("last  ", Style::new().fg(ACCENT)), Span::raw(lp.clone())]));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn snapshot(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Renders against your own ~/.claude history:
    /// `cargo test -p ccproj -- --ignored --nocapture` to eyeball the layout.
    #[test]
    #[ignore]
    fn renders_real_data() {
        let projects = cc_core::load(&Default::default()).unwrap();
        let mut app = App::new(&projects, "");
        println!("{}", snapshot(&mut app, 120, 24));
        for c in "mmo".chars() {
            app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)).unwrap();
        }
        println!("{}", snapshot(&mut app, 110, 22));
        app.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)).unwrap();
        assert!(app.selected);
        app.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)).unwrap();
        assert_eq!(app.pquery, "");
        for c in "mmo x".chars() {
            app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)).unwrap();
        }
        app.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL)).unwrap();
        assert_eq!(app.pquery, "mmo ");
        app.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)).unwrap();
        app.key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)).unwrap();
        assert_eq!(app.pquery, "m");
        app.pquery = "mmo".into();
        app.refilter_projects();
        app.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap();
        println!("{}", snapshot(&mut app, 110, 22));
        let choice = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)).unwrap().unwrap();
        println!("{:?} {:?}", choice.dir, choice.action);
    }
}

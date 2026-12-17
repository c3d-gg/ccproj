//! ccproj-gui: a hotkey-summoned launcher for Claude Code projects.
//!
//!   ccproj-gui                    show the window now (and stay resident)
//!   ccproj-gui --background       start hidden, wait for the hotkey (for Startup)
//!   ccproj-gui --hotkey win+shift+c
//!   ccproj-gui --query dice          open with a filter typed in
//!
//! Running it again while it's resident just brings the window up.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod hotkey;
mod native;

use cc_core::fuzzy::Fuzzy;
use cc_core::launch::{self, Kind};
use cc_core::{ago, human_size, one_line, Chat, LoadOptions, Project, Session};
use gpui::{
    div, prelude::*, px, rgb, size, uniform_list, App, Bounds, ClickEvent, ClipboardItem, Context,
    FocusHandle, FontWeight, KeyDownEvent, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, WindowBounds, WindowKind, WindowOptions,
};
use std::ops::Range;
use std::time::{Duration, Instant};

const BLINK: Duration = Duration::from_millis(530);

const DEFAULT_HOTKEY: &str = "ctrl+alt+c";
const WIDTH: i32 = 920;
const HEIGHT: i32 = 580;

mod color {
    pub const BG: u32 = 0x1f1e1d;
    pub const PANEL: u32 = 0x262624;
    pub const BORDER: u32 = 0x3a3936;
    pub const FG: u32 = 0xebe8e3;
    pub const DIM: u32 = 0x9a968f;
    pub const FAINT: u32 = 0x6b6862;
    pub const ACCENT: u32 = 0xd97757;
    pub const SEL: u32 = 0x40291f;
    pub const SEL_BLUR: u32 = 0x302f2c;
    pub const TIME: u32 = 0x7fb4ca;
    pub const BRANCH: u32 = 0xb48ead;
    pub const ERR: u32 = 0xe06c6c;
    pub const VIA: u32 = 0xd8b46a;
    pub const SELECTION: u32 = 0x5a3a2c;
}

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Projects,
    Sessions,
}

struct Launcher {
    projects: Vec<Project>,
    fuzzy: Fuzzy,
    focus: FocusHandle,
    pane: Pane,
    pquery: String,
    squery: String,
    pview: Vec<usize>,
    sview: Vec<usize>,
    psel: usize,
    ssel: usize,
    pscroll: UniformListScrollHandle,
    sscroll: UniformListScrollHandle,
    status: Option<(String, bool)>,
    /// Ctrl+A: the whole query is selected; the next edit replaces it.
    selected: bool,
    /// Blink phase of the text cursor; held solid for a moment after each keypress.
    caret_on: bool,
    last_input: Instant,
    hwnd: native::Hwnd,
    hotkey_label: String,
    /// What enter does on a project: resume its latest chat or start a new one (ctrl+t).
    enter_kind: Kind,
}

impl Launcher {
    fn new(cx: &mut Context<Self>, hwnd: native::Hwnd, hotkey_label: String) -> Self {
        let mut this = Launcher {
            projects: Vec::new(),
            fuzzy: Fuzzy::new(),
            focus: cx.focus_handle(),
            pane: Pane::Projects,
            pquery: String::new(),
            squery: String::new(),
            pview: Vec::new(),
            sview: Vec::new(),
            psel: 0,
            ssel: 0,
            pscroll: UniformListScrollHandle::new(),
            sscroll: UniformListScrollHandle::new(),
            status: None,
            selected: false,
            caret_on: true,
            last_input: Instant::now(),
            hwnd,
            hotkey_label,
            enter_kind: launch::enter_kind(),
        };
        this.reload();
        this
    }

    /// Re-read the index (cached, ~tens of ms) and reset the view.
    fn reload(&mut self) {
        match cc_core::load(&LoadOptions::default()) {
            Ok(p) => {
                self.projects = p;
                self.status = None;
            }
            Err(e) => self.status = Some((format!("{e:#}"), true)),
        }
        self.pane = Pane::Projects;
        self.pquery.clear();
        self.selected = false;
        self.refilter_projects();
    }

    fn project(&self) -> Option<&Project> {
        self.projects.get(*self.pview.get(self.psel)?)
    }

    fn chat(&self) -> Option<Chat<'_>> {
        self.project()?.chats().get(*self.sview.get(self.ssel)?).copied()
    }

    /// The selected chat, or (on the project list) the project's newest.
    fn current_chat(&self) -> Option<Chat<'_>> {
        match self.pane {
            Pane::Sessions => self.chat(),
            Pane::Projects => self.project()?.chats().first().copied(),
        }
    }

    fn refilter_projects(&mut self) {
        self.pview = self.fuzzy.rank_projects(&self.projects, &self.pquery);
        self.psel = 0;
        self.pscroll.scroll_to_item(0, ScrollStrategy::Top);
        self.reset_sessions();
    }

    fn reset_sessions(&mut self) {
        self.squery.clear();
        self.refilter_sessions();
    }

    fn refilter_sessions(&mut self) {
        let Some(&pi) = self.pview.get(self.psel) else {
            self.sview.clear();
            return;
        };
        let chats = self.projects[pi].chats();
        let refs: Vec<&Session> = chats.iter().map(|c| c.session).collect();
        self.sview = self.fuzzy.rank_sessions(&refs, &self.squery);
        self.ssel = 0;
        self.sscroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn step(&mut self, delta: isize) {
        let (sel, len) = match self.pane {
            Pane::Projects => (&mut self.psel, self.pview.len()),
            Pane::Sessions => (&mut self.ssel, self.sview.len()),
        };
        if len == 0 {
            return;
        }
        *sel = (*sel as isize + delta).clamp(0, len as isize - 1) as usize;
        let at = *sel;
        match self.pane {
            Pane::Projects => {
                self.pscroll.scroll_to_item(at, ScrollStrategy::Nearest);
                self.reset_sessions();
            }
            Pane::Sessions => self.sscroll.scroll_to_item(at, ScrollStrategy::Nearest),
        }
    }

    fn query_mut(&mut self) -> &mut String {
        match self.pane {
            Pane::Projects => &mut self.pquery,
            Pane::Sessions => &mut self.squery,
        }
    }

    fn requery(&mut self) {
        match self.pane {
            Pane::Projects => self.refilter_projects(),
            Pane::Sessions => self.refilter_sessions(),
        }
    }

    fn action(&self, kind: Kind) -> Option<(std::path::PathBuf, String, launch::Action)> {
        let p = self.project()?;
        let chat = if self.pane == Pane::Sessions { self.chat() } else { None };
        let (dir, action) = p.launch_target(chat, kind);
        Some((dir, p.name(), action))
    }

    fn launch(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some((dir, title, action)) = self.action(kind) else { return };
        if !dir.is_dir() {
            self.status = Some((format!("{} no longer exists", dir.display()), true));
            cx.notify();
            return;
        }
        match launch::open_in_terminal(&dir, &title, &action) {
            Ok(()) => native::hide(self.hwnd),
            Err(e) => self.status = Some((format!("couldn't start Windows Terminal: {e}"), true)),
        }
        cx.notify();
    }

    /// Enter (or shift+enter, `flip`): a picked chat is always resumed; a project follows the toggle.
    fn enter(&mut self, flip: bool, cx: &mut Context<Self>) {
        let kind = match self.pane {
            Pane::Sessions => Kind::Resume,
            Pane::Projects if flip => self.enter_kind.flipped(),
            Pane::Projects => self.enter_kind,
        };
        self.launch(kind, cx);
    }

    fn toggle_enter_kind(&mut self) {
        self.enter_kind = self.enter_kind.flipped();
        launch::set_enter_kind(self.enter_kind);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some((dir, _, action)) = self.action(Kind::Resume) else { return };
        let line = launch::powershell_line(&dir, &action);
        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
        self.status = Some((format!("copied: {line}"), false));
        cx.notify();
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload();
        self.caret_on = true;
        self.last_input = Instant::now();
        native::show(self.hwnd, WIDTH, HEIGHT);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if native::is_visible(self.hwnd) && window.is_window_active() {
            native::hide(self.hwnd);
        } else {
            self.show(window, cx);
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let ctrl = m.control && !m.alt;
        if !matches!(k.key.as_str(), "c") || !ctrl {
            self.status = None;
        }
        let was_selected = std::mem::take(&mut self.selected);
        self.caret_on = true;
        self.last_input = Instant::now();
        match k.key.as_str() {
            "a" if ctrl => self.selected = !self.query_mut().is_empty(),
            "backspace" | "delete" if was_selected => {
                self.query_mut().clear();
                self.requery();
            }
            "backspace" if ctrl => {
                cc_core::delete_word(self.query_mut());
                self.requery();
            }
            "escape" => {
                if self.pane == Pane::Sessions {
                    if self.squery.is_empty() {
                        self.pane = Pane::Projects;
                    } else {
                        self.reset_sessions();
                    }
                } else if !self.pquery.is_empty() {
                    self.pquery.clear();
                    self.refilter_projects();
                } else {
                    native::hide(self.hwnd);
                }
            }
            "enter" => return self.enter(m.shift, cx),
            "t" if ctrl => self.toggle_enter_kind(),
            "n" if ctrl => return self.launch(Kind::New, cx),
            "g" if ctrl => return self.launch(Kind::Cd, cx),
            "c" if ctrl => return self.copy(cx),
            "r" if ctrl => self.reload(),
            "q" if ctrl => cx.quit(),
            "u" | "w" if ctrl => {
                self.query_mut().clear();
                self.requery();
            }
            "down" => self.step(1),
            "up" => self.step(-1),
            "j" if ctrl => self.step(1),
            "k" if ctrl => self.step(-1),
            "pagedown" => self.step(10),
            "pageup" => self.step(-10),
            "tab" if m.shift => self.pane = Pane::Projects,
            "tab" | "right" => {
                if self.pane == Pane::Projects && !self.sview.is_empty() {
                    self.pane = Pane::Sessions;
                }
            }
            "left" => self.pane = Pane::Projects,
            "backspace" => {
                if self.query_mut().pop().is_some() {
                    self.requery();
                } else if self.pane == Pane::Sessions {
                    self.pane = Pane::Projects;
                }
            }
            _ => {
                let typed = k.key_char.as_deref().filter(|s| !s.chars().any(char::is_control));
                match typed {
                    Some(s) if !m.control || ev.prefer_character_input => {
                        if was_selected {
                            self.query_mut().clear();
                        }
                        self.query_mut().push_str(s);
                        self.requery();
                    }
                    _ => {
                        // Bare modifier presses (e.g. releasing into shift) keep the selection.
                        self.selected = was_selected;
                        return;
                    }
                }
            }
        }
        cx.notify();
    }

    fn render_project_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let focused = self.pane == Pane::Projects;
        range
            .filter_map(|ix| {
                let p = self.projects.get(*self.pview.get(ix)?)?;
                let selected = ix == self.psel;
                let name_color = if !p.exists {
                    color::ERR
                } else if p.is_nested_only() {
                    color::DIM
                } else {
                    color::FG
                };
                let n = p.chats().len();
                let parent = p.parent_name().filter(|_| p.is_nested_only());
                Some(
                    div()
                        .id(("p", ix))
                        .h(px(30.))
                        .w_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(rgb(if focused { color::SEL } else { color::SEL_BLUR })))
                        .hover(|d| d.bg(rgb(color::SEL_BLUR)))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _w, cx| {
                            this.pane = Pane::Projects;
                            this.psel = ix;
                            this.reset_sessions();
                            if ev.click_count() >= 2 {
                                this.enter(false, cx);
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w(px(30.))
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(color::TIME))
                                .child(ago(p.last_active)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .text_color(rgb(name_color))
                                .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(p.name()),
                        )
                        .children(parent.map(|n| {
                            div().flex_shrink_0().text_xs().italic().text_color(rgb(color::FAINT)).child(format!("in {n}"))
                        }))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(color::FAINT))
                                .child(if n == 0 { String::new() } else { n.to_string() }),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_session_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let focused = self.pane == Pane::Sessions;
        let Some(p) = self.project() else { return Vec::new() };
        let chats = p.chats();
        range
            .filter_map(|ix| {
                let c = *chats.get(*self.sview.get(ix)?)?;
                let s = c.session;
                let selected = ix == self.ssel;
                Some(
                    div()
                        .id(("s", ix))
                        .h(px(30.))
                        .w_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(rgb(if focused { color::SEL } else { color::SEL_BLUR })))
                        .hover(|d| d.bg(rgb(color::SEL_BLUR)))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _w, cx| {
                            this.pane = Pane::Sessions;
                            this.ssel = ix;
                            if ev.click_count() >= 2 {
                                this.enter(false, cx);
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w(px(30.))
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(color::TIME))
                                .child(ago(s.last_active)),
                        )
                        .child(div().flex_1().min_w(px(0.)).truncate().child(one_line(s.title(), 200)))
                        .child(match c.via_name() {
                            Some(v) => div().flex_shrink_0().text_xs().text_color(rgb(color::VIA)).child(format!("via {v}")),
                            None => div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(color::BRANCH))
                                .child(s.git_branch.clone().unwrap_or_default()),
                        })
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_details(&self) -> impl IntoElement {
        let chat = self.current_chat();
        let mut d = div()
            .flex_shrink_0()
            .h(px(150.))
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .border_t_1()
            .border_color(rgb(color::BORDER))
            .overflow_hidden();
        let Some(c) = chat else {
            if self.project().is_some_and(|p| p.exists) {
                d = d.child(
                    div().text_xs().text_color(rgb(color::FAINT)).child("No chats here yet. ctrl+n starts one in this folder."),
                );
            }
            return d;
        };
        let s = c.session;
        let mut meta = vec![s.id.clone(), human_size(s.size)];
        if let Some(t) = s.started {
            meta.push(format!("started {}", t.with_timezone(&chrono::Local).format("%b %d %H:%M")));
        }
        d = d
            .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(s.title().to_string()))
            .child(div().text_xs().text_color(rgb(color::FAINT)).child(meta.join("  ·  ")));
        if let Some(v) = c.via {
            d = d.child(
                div().text_xs().text_color(rgb(color::VIA)).child(format!("started in {} — resumes there", v.display())),
            );
        }
        let prompt = |label: &'static str, text: &str| {
            div()
                .flex()
                .gap_2()
                .text_xs()
                .child(div().w(px(28.)).flex_shrink_0().text_color(rgb(color::ACCENT)).child(label))
                .child(div().flex_1().text_color(rgb(color::DIM)).line_clamp(2).child(text.to_string()))
        };
        if let Some(fp) = &s.first_prompt {
            d = d.child(prompt("first", fp));
        }
        if let Some(lp) = s.last_prompt.as_ref().filter(|lp| Some(*lp) != s.first_prompt.as_ref()) {
            d = d.child(prompt("last", lp));
        }
        d
    }
}

impl Launcher {
    /// Resume | New chat switch, clickable, ctrl+t.
    fn render_mode(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let opt = |kind: Kind, label: &'static str| {
            let on = self.enter_kind == kind;
            div()
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .when(on, |d| d.bg(rgb(color::SEL)).text_color(rgb(color::ACCENT)).font_weight(FontWeight::SEMIBOLD))
                .when(!on, |d| d.text_color(rgb(color::FAINT)))
                .child(label)
        };
        div()
            .id("mode")
            .flex_shrink_0()
            .flex()
            .items_center()
            .p(px(2.))
            .gap(px(2.))
            .text_xs()
            .rounded_md()
            .border_1()
            .border_color(rgb(color::BORDER))
            .cursor_pointer()
            .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                this.toggle_enter_kind();
                cx.notify();
            }))
            .child(opt(Kind::Resume, "resume"))
            .child(opt(Kind::New, "new chat"))
    }
}

fn hint(key: &'static str, what: &'static str) -> impl IntoElement {
    div()
        .flex()
        .gap_1()
        .child(div().text_color(rgb(color::ACCENT)).child(key))
        .child(div().text_color(rgb(color::FAINT)).child(what))
}

impl Render for Launcher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, query, count) = match self.pane {
            Pane::Projects => ("projects", self.pquery.clone(), format!("{}/{}", self.pview.len(), self.projects.len())),
            Pane::Sessions => (
                "chats",
                self.squery.clone(),
                format!("{}/{}", self.sview.len(), self.project().map(|p| p.chats().len()).unwrap_or(0)),
            ),
        };
        let path: SharedString = self
            .project()
            .map(|p| p.path.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into();

        let (caret_on, selected) = (self.caret_on, self.selected);
        let caret = move || {
            div().w(px(2.)).h(px(20.)).flex_shrink_0().when(caret_on, |d| d.bg(rgb(color::ACCENT)))
        };
        let search = div()
            .flex_shrink_0()
            .h(px(52.))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(rgb(color::BORDER))
            .child(div().text_color(rgb(color::ACCENT)).font_weight(FontWeight::BOLD).child("›"))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .text_lg()
                    .when(query.is_empty(), |d| {
                        d.child(caret()).child(
                            div().ml(px(1.)).text_color(rgb(color::FAINT)).child(format!("search {label}…")),
                        )
                    })
                    .when(!query.is_empty(), |d| {
                        d.child(
                            div()
                                .when(selected, |d| d.bg(rgb(color::SELECTION)).rounded_sm())
                                .child(query.clone()),
                        )
                        .when(!selected, |d| d.child(div().ml(px(1.)).child(caret())))
                    }),
            )
            .child(div().text_xs().text_color(rgb(color::FAINT)).child(count))
            .child(self.render_mode(cx));

        let projects = div()
            .w(px(300.))
            .flex_shrink_0()
            .h_full()
            .p_1()
            .border_r_1()
            .border_color(rgb(color::BORDER))
            .child(
                uniform_list("projects", self.pview.len(), cx.processor(|this, range, _w, cx| this.render_project_rows(range, cx)))
                    .track_scroll(&self.pscroll)
                    .size_full(),
            );

        let sessions = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px_4()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(rgb(color::FAINT))
                    .truncate()
                    .child(path),
            )
            .child(
                div().flex_1().min_h(px(0.)).px_1().child(
                    uniform_list("sessions", self.sview.len(), cx.processor(|this, range, _w, cx| this.render_session_rows(range, cx)))
                        .track_scroll(&self.sscroll)
                        .size_full(),
                ),
            )
            .child(self.render_details());

        let footer = div()
            .flex_shrink_0()
            .h(px(30.))
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .text_xs()
            .border_t_1()
            .border_color(rgb(color::BORDER))
            .bg(rgb(color::PANEL));
        let footer = match &self.status {
            Some((msg, err)) => footer.child(
                div().truncate().text_color(rgb(if *err { color::ERR } else { color::DIM })).child(msg.clone()),
            ),
            None => footer
                .child(hint(
                    "enter",
                    match (self.pane, self.enter_kind) {
                        (Pane::Projects, Kind::New) => "new chat in new tab",
                        _ => "resume in new tab",
                    },
                ))
                .child(match (self.pane, self.enter_kind) {
                    (Pane::Projects, Kind::New) => hint("shift+enter", "resume"),
                    _ => hint("ctrl+n", "new chat"),
                })
                .child(hint("ctrl+t", "switch"))
                .child(hint("ctrl+g", "open folder"))
                .child(hint("ctrl+c", "copy command"))
                .child(hint("tab", "chats"))
                .child(div().flex_1())
                .child(div().text_color(rgb(color::FAINT)).child(self.hotkey_label.clone())),
        };

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(color::BG))
            .text_color(rgb(color::FG))
            .text_sm()
            .font_family("Segoe UI")
            .border_1()
            .border_color(rgb(color::BORDER))
            .child(search)
            .child(div().flex_1().min_h(px(0.)).flex().child(projects).child(sessions))
            .child(footer)
    }
}

/// Append a line to %LOCALAPPDATA%\ccproj\gui.log (the window has no console).
fn log(msg: &str) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("ccproj")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("gui.log")) {
        let _ = writeln!(f, "{} {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let background = args.iter().any(|a| a == "--background");
    let initial_query = args.iter().position(|a| a == "--query").and_then(|i| args.get(i + 1).cloned());
    let hotkey_str = args
        .iter()
        .position(|a| a == "--hotkey")
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| std::env::var("CCPROJ_HOTKEY").ok())
        .unwrap_or_else(|| DEFAULT_HOTKEY.to_string());

    #[cfg(windows)]
    if hotkey::signal_existing_instance() {
        return;
    }

    let (tx, rx) = std::sync::mpsc::channel::<()>();
    #[cfg(windows)]
    let hotkey_status = match hotkey::Hotkey::parse(&hotkey_str) {
        Some(hk) => hotkey::spawn(hk, tx.clone()).recv().unwrap_or(Ok(())),
        None => Err(format!("can't parse hotkey {hotkey_str:?}")),
    };
    #[cfg(not(windows))]
    let hotkey_status: Result<(), String> = Err("global hotkey is Windows-only".into());
    log(&format!("start background={background} hotkey={hotkey_str} -> {hotkey_status:?}"));
    let _keep_tx = tx;

    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(WIDTH as f32), px(HEIGHT as f32)), cx);
        cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    kind: WindowKind::PopUp,
                    focus: !background,
                    show: !background,
                    is_resizable: false,
                    ..Default::default()
                },
                move |window, cx| {
                    let hwnd = native::hwnd_of(window);
                    cx.new(|cx| {
                        let mut label = format!("{hotkey_str} to toggle · ctrl+q quit");
                        let mut launcher = Launcher::new(cx, hwnd, String::new());
                        if let Err(e) = &hotkey_status {
                            label = "ctrl+q quit".into();
                            launcher.status = Some((format!("{hotkey_str}: {e}"), true));
                        }
                        launcher.hotkey_label = label;
                        if let Some(q) = &initial_query {
                            launcher.pquery = q.clone();
                            launcher.refilter_projects();
                        }
                        launcher.focus.focus(window, cx);
                        cx.observe_window_activation(window, |this, window, _cx| {
                            if !window.is_window_active() {
                                native::hide(this.hwnd);
                            }
                        })
                        .detach();
                        // Cursor blink; idles while the window is hidden.
                        cx.spawn_in(window, async move |this, cx| loop {
                            cx.background_executor().timer(BLINK).await;
                            let alive = this.update_in(cx, |this, _window, cx| {
                                if native::is_visible(this.hwnd) {
                                    this.caret_on = !this.caret_on || this.last_input.elapsed() < BLINK;
                                    cx.notify();
                                }
                            });
                            if alive.is_err() {
                                break;
                            }
                        })
                        .detach();
                        cx.spawn_in(window, async move |this, cx| loop {
                            cx.background_executor().timer(Duration::from_millis(40)).await;
                            let mut fired = false;
                            while rx.try_recv().is_ok() {
                                fired = true;
                            }
                            if fired {
                                log("toggle");
                            }
                            if fired && this.update_in(cx, |this, window, cx| this.toggle(window, cx)).is_err() {
                                break;
                            }
                        })
                        .detach();
                        launcher
                    })
                },
            )
            .detach_and_log_err(cx);
        if !background {
            cx.activate(true);
        }
    });
}

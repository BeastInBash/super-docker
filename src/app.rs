//! Application state and key handling for the interactive wizard.

use std::cell::Cell;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::compose;
use crate::connect::Attach;
use crate::docker::{self, Container, DockerInfo, Job};
use crate::input::Input;
use crate::inspect::{self, Detail};
use crate::services::{Answers, DefaultValue, Field, FieldKind, Service};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Services,
    Question,
    Review,
    /// Details of one container (`i` on the home screen).
    Inspect,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Insert,
    Normal,
}

pub struct Plan {
    pub service: Service,
    pub answers: Answers,
}

pub enum Outcome {
    Launch(Box<Plan>),
    /// Write a compose file; the second map holds the answers to the compose questions.
    Compose(Box<Plan>, Answers),
    /// Suspend the TUI to work inside a container, then come back.
    Attach(Attach),
    Quit,
}

pub struct App {
    pub services: Vec<Service>,
    pub docker: DockerInfo,
    pub dry_run: bool,
    pub screen: Screen,
    pub service_cursor: usize,
    pub selected: Option<usize>,
    pub fields: Vec<Field>,
    pub answers: Answers,
    pub q_idx: usize,
    pub input: Input,
    pub mode: Mode,
    pub option_cursor: usize,
    pub confirm: bool,
    pub error: Option<String>,
    pub reveal: bool,
    pub review_cursor: usize,
    pub quit_prompt: bool,
    pub outcome: Option<Outcome>,
    /// Every container docker knows about (refreshed while on the home screen).
    pub containers: Vec<Container>,
    /// Show stopped containers on the home screen, not just running ones.
    pub show_stopped: bool,
    /// On the home screen: is the cursor in the containers list?
    pub in_containers: bool,
    pub container_cursor: usize,
    /// Container waiting for `y` to be removed.
    pub remove_prompt: Option<String>,
    /// Result of the last container action: (message, is_error).
    pub status: Option<(String, bool)>,
    /// Container action to run after the next draw, so its message shows first.
    pub job: Option<(Job, String)>,
    /// Animation frame counter, set by the event loop.
    pub tick: u64,
    /// The container shown on the inspect screen.
    pub inspect: Option<Detail>,
    pub inspect_scroll: u16,
    /// Furthest the inspect screen can scroll, as of the last draw.
    pub inspect_max: Cell<u16>,
    /// Result of the last copy on the inspect screen: (message, is_error).
    pub inspect_note: Option<(String, bool)>,
    /// The keymap overlay (`?`) is open.
    pub help: bool,
    pub help_scroll: u16,
    pub help_max: Cell<u16>,
    /// Once the review screen has been reached, edits return straight to it.
    from_review: bool,
    /// Set while answering the compose-file questions: index of the first one in `fields`.
    export_from: Option<usize>,
    /// First key of a two-key vim command (`dd`, `cc`, `gg`, `dw`…).
    pending: Option<char>,
}

impl App {
    pub fn new(services: Vec<Service>, docker: DockerInfo, dry_run: bool, preselect: Option<usize>) -> Self {
        let mut app = Self {
            services,
            docker,
            dry_run,
            screen: Screen::Services,
            service_cursor: 0,
            selected: None,
            fields: vec![],
            answers: Answers::new(),
            q_idx: 0,
            input: Input::default(),
            mode: Mode::Insert,
            option_cursor: 0,
            confirm: true,
            error: None,
            reveal: false,
            review_cursor: 0,
            quit_prompt: false,
            outcome: None,
            containers: vec![],
            show_stopped: false,
            in_containers: false,
            container_cursor: 0,
            remove_prompt: None,
            status: None,
            job: None,
            tick: 0,
            inspect: None,
            inspect_scroll: 0,
            inspect_max: Cell::new(0),
            inspect_note: None,
            help: false,
            help_scroll: 0,
            help_max: Cell::new(0),
            from_review: false,
            export_from: None,
            pending: None,
        };
        app.refresh();
        if let Some(i) = preselect {
            app.service_cursor = i;
            app.choose_service(i);
        }
        app
    }

    pub fn service(&self) -> &Service {
        &self.services[self.selected.unwrap_or(self.service_cursor)]
    }

    pub fn current_field(&self) -> &Field {
        &self.fields[self.q_idx]
    }

    /// True while answering the compose-file questions.
    pub fn exporting(&self) -> bool {
        self.export_from.is_some()
    }

    /// Indices of the questions that apply given the answers so far (only the
    /// compose questions while exporting).
    pub fn visible(&self) -> Vec<usize> {
        (self.export_from.unwrap_or(0)..self.fields.len())
            .filter(|&i| self.fields[i].visible(&self.answers))
            .collect()
    }

    /// Answers for visible service questions only (drops answers to questions that no longer apply).
    pub fn effective_answers(&self) -> Answers {
        let end = self.export_from.unwrap_or(self.fields.len());
        self.fields[..end]
            .iter()
            .filter(|f| f.visible(&self.answers))
            .filter_map(|f| self.answers.get(f.key).map(|v| (f.key.to_string(), v.clone())))
            .collect()
    }

    /// Effective answers with secrets replaced by bullets (for on-screen previews).
    pub fn display_answers(&self) -> Answers {
        let mut a = self.effective_answers();
        if !self.reveal {
            for f in self.fields.iter().filter(|f| f.is_secret()) {
                if let Some(v) = a.get_mut(f.key) {
                    *v = "•".repeat(8);
                }
            }
        }
        a
    }

    pub fn options(&self) -> &[String] {
        match &self.current_field().kind {
            FieldKind::Select(o) => o,
            _ => &[],
        }
    }

    // ------------------------------------------------------------ containers

    /// Containers listed on the home screen.
    pub fn shown_containers(&self) -> Vec<&Container> {
        self.containers.iter().filter(|c| self.show_stopped || c.running).collect()
    }

    pub fn selected_container(&self) -> Option<&Container> {
        if !self.in_containers {
            return None;
        }
        self.shown_containers().get(self.container_cursor).copied()
    }

    /// Reload the container list, keeping the cursor on the same container.
    pub fn refresh(&mut self) {
        if self.docker.version.is_none() {
            return;
        }
        let Some(list) = docker::containers() else { return };
        let keep = self.selected_container().map(|c| c.name.clone());
        self.docker.containers = list.iter().map(|c| c.name.clone()).collect();
        self.containers = list;
        self.fix_container_cursor(keep);
    }

    fn fix_container_cursor(&mut self, keep: Option<String>) {
        let shown = self.shown_containers();
        let n = shown.len();
        if let Some(i) = keep.and_then(|name| shown.iter().position(|c| c.name == name)) {
            self.container_cursor = i;
        } else {
            self.container_cursor = self.container_cursor.min(n.saturating_sub(1));
        }
        if n == 0 {
            self.in_containers = false;
        }
    }

    /// Run after the next draw (see `main::run`).
    fn queue_job(&mut self, job: Job) {
        if let Some(name) = self.selected_container().map(|c| c.name.clone()) {
            self.status = Some((format!("{} {name}…", job.doing()), false));
            self.job = Some((job, name));
        }
    }

    pub fn run_job(&mut self, job: Job, name: &str) {
        self.status = Some(match job.run(name) {
            Ok(()) => (format!("{} {name}", job.done()), false),
            Err(e) => (e, true),
        });
        self.refresh();
    }

    // ------------------------------------------------------------ navigation

    fn choose_service(&mut self, idx: usize) {
        if self.selected != Some(idx) {
            self.selected = Some(idx);
            self.fields = self.services[idx].questions();
            // Default container name that doesn't collide with existing containers.
            let base = self.services[idx].id;
            let taken = |n: &str| self.docker.containers.iter().any(|c| c == n);
            let name = std::iter::once(base.to_string())
                .chain((2..).map(|i| format!("{base}-{i}")))
                .find(|n| !taken(n))
                .unwrap_or_else(|| base.to_string());
            if let Some(f) = self.fields.iter_mut().find(|f| f.key == "name") {
                f.default = DefaultValue::Static(name);
            }
            self.answers.clear();
            self.export_from = None;
            self.from_review = false;
            self.review_cursor = 0;
        }
        self.screen = Screen::Question;
        match self.visible().first() {
            Some(&i) => self.enter_question(i),
            None => self.go_review(),
        }
    }

    fn enter_question(&mut self, idx: usize) {
        self.screen = Screen::Question;
        self.q_idx = idx;
        self.error = None;
        self.reveal = false;
        self.pending = None;
        self.mode = Mode::Insert;
        let field = self.fields[idx].clone();
        let existing = self.answers.get(field.key).cloned();
        let current = existing.clone().unwrap_or_else(|| field.default_value(&self.answers));
        match &field.kind {
            FieldKind::Select(opts) => {
                self.option_cursor = opts.iter().position(|o| *o == current).unwrap_or(0);
            }
            FieldKind::Confirm => self.confirm = current == "yes",
            _ => self.input.set(existing.as_deref().unwrap_or("")),
        }
    }

    fn go_review(&mut self) {
        self.screen = Screen::Review;
        self.from_review = true;
        self.error = None;
        self.reveal = false;
        self.review_cursor = self.review_cursor.min(self.visible().len().saturating_sub(1));
    }

    fn advance(&mut self) {
        let vis = self.visible();
        if self.exporting() {
            match vis.iter().copied().find(|&i| i > self.q_idx) {
                Some(i) => self.enter_question(i),
                None => self.finish_export(),
            }
            return;
        }
        let next = if self.from_review {
            // Jump to any newly-relevant unanswered question, else back to review.
            vis.iter().copied().find(|&i| !self.answers.contains_key(self.fields[i].key))
        } else {
            vis.iter().copied().find(|&i| i > self.q_idx)
        };
        match next {
            Some(i) => self.enter_question(i),
            None => self.go_review(),
        }
    }

    fn back(&mut self) {
        let prev = self.visible().into_iter().rev().find(|&i| i < self.q_idx);
        match prev {
            Some(i) => self.enter_question(i),
            None if self.exporting() => self.cancel_export(),
            None => {
                self.screen = Screen::Services;
                self.error = None;
            }
        }
    }

    fn start_export(&mut self) {
        let has_secrets = self.effective_answers().keys().any(|k| {
            self.fields.iter().any(|f| f.key == k && f.is_secret())
        });
        let start = self.fields.len();
        self.fields.extend(compose::questions(has_secrets));
        self.export_from = Some(start);
        self.enter_question(start);
    }

    fn cancel_export(&mut self) {
        if let Some(start) = self.export_from.take() {
            self.fields.truncate(start);
        }
        self.go_review();
    }

    fn finish_export(&mut self) {
        let Some(start) = self.export_from else { return };
        let export: Answers = self.fields[start..]
            .iter()
            .filter(|f| f.visible(&self.answers))
            .filter_map(|f| self.answers.get(f.key).map(|v| (f.key.to_string(), v.clone())))
            .collect();
        let plan = Plan { service: self.service().clone(), answers: self.effective_answers() };
        self.outcome = Some(Outcome::Compose(Box::new(plan), export));
    }

    fn fill_default(&mut self) {
        if self.input.is_empty() {
            let d = self.current_field().default_value(&self.answers);
            self.input.set(&d);
        }
    }

    fn launch(&mut self) {
        self.outcome = Some(Outcome::Launch(Box::new(Plan {
            service: self.service().clone(),
            answers: self.effective_answers(),
        })));
    }

    // ------------------------------------------------------------ validation

    fn current_value(&self) -> String {
        let field = self.current_field();
        match &field.kind {
            FieldKind::Select(opts) => opts.get(self.option_cursor).cloned().unwrap_or_default(),
            FieldKind::Confirm => if self.confirm { "yes" } else { "no" }.into(),
            FieldKind::Password => {
                let raw = self.input.text();
                if raw.is_empty() { field.default_value(&self.answers) } else { raw }
            }
            _ => {
                let raw = self.input.text().trim().to_string();
                if raw.is_empty() { field.default_value(&self.answers) } else { raw }
            }
        }
    }

    fn check(&self, field: &Field, value: &str) -> Result<(), String> {
        if value.is_empty() {
            return if field.optional { Ok(()) } else { Err("This field is required".into()) };
        }
        match field.kind {
            FieldKind::Port => {
                let port: u16 = value
                    .parse()
                    .ok()
                    .filter(|p| *p > 0)
                    .ok_or("Port must be a number between 1 and 65535")?;
                let clash = self.visible().into_iter().map(|i| &self.fields[i]).any(|f| {
                    f.kind == FieldKind::Port && f.key != field.key && self.answers.get(f.key).is_some_and(|v| v == value)
                });
                if clash {
                    return Err(format!("Port {port} is already used by another port in this setup"));
                }
                if !docker::port_free(port) {
                    return Err(format!("Port {port} is already in use on this machine. Pick another one"));
                }
            }
            FieldKind::Number => {
                if value.parse::<u32>().ok().filter(|n| *n > 0).is_none() {
                    return Err("Enter a whole number greater than 0".into());
                }
            }
            _ => {}
        }
        if field.key == "name" && self.docker.containers.iter().any(|c| c == value) {
            return Err(format!("Container '{value}' already exists. Pick another name, or remove it: docker rm -f {value}"));
        }
        if let Some(v) = field.validate {
            v(value, &self.answers)?;
        }
        Ok(())
    }

    fn submit(&mut self) {
        let field = self.current_field().clone();
        let value = self.current_value();
        match self.check(&field, &value) {
            Ok(()) => {
                self.answers.insert(field.key.to_string(), value);
                self.advance();
            }
            Err(e) => self.error = Some(e),
        }
    }

    // ------------------------------------------------------------ key handling

    pub fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.outcome = Some(Outcome::Quit);
            return;
        }
        if let Some(name) = self.remove_prompt.take() {
            if matches!(k.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                self.status = Some((format!("Removing {name}…"), false));
                self.job = Some((Job::Remove, name));
            }
            return;
        }
        if self.help {
            self.key_help(k);
            return;
        }
        let typing = self.screen == Screen::Question
            && self.mode == Mode::Insert
            && self.current_field().is_text_like();
        if k.code == KeyCode::Char('?') && !typing && self.remove_prompt.is_none() && !self.quit_prompt {
            self.help = true;
            self.help_scroll = 0;
            self.pending = None;
            return;
        }
        if self.quit_prompt {
            match k.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => self.outcome = Some(Outcome::Quit),
                _ => self.quit_prompt = false,
            }
            return;
        }
        match self.screen {
            Screen::Services => self.key_services(k),
            Screen::Question => {
                if k.code == KeyCode::BackTab {
                    self.back();
                    return;
                }
                match self.current_field().kind {
                    FieldKind::Select(_) => self.key_select(k),
                    FieldKind::Confirm => self.key_confirm(k),
                    _ => self.key_text(k),
                }
            }
            Screen::Review => self.key_review(k),
            Screen::Inspect => self.key_inspect(k),
        }
    }

    fn key_help(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let s = self.help_scroll;
        self.help_scroll = match k.code {
            KeyCode::Char('j') | KeyCode::Down => s.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => s.saturating_sub(1),
            KeyCode::Char('d') if ctrl => s.saturating_add(10),
            KeyCode::Char('u') if ctrl => s.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => s.saturating_add(10),
            KeyCode::PageUp => s.saturating_sub(10),
            KeyCode::Char('G') | KeyCode::End => u16::MAX,
            KeyCode::Char('g') | KeyCode::Home => 0,
            _ => {
                self.help = false;
                0
            }
        }
        .min(self.help_max.get());
    }

    // ------------------------------------------------------------ inspect

    fn open_inspect(&mut self, c: &Container) {
        let svc = docker::service_of(c, &self.services);
        match inspect::load(c, svc) {
            Ok(d) => {
                self.inspect = Some(d);
                self.inspect_scroll = 0;
                self.reveal = false;
                self.screen = Screen::Inspect;
            }
            Err(e) => self.status = Some((e, true)),
        }
    }

    /// The home-screen container the inspect screen is showing.
    pub fn inspected(&self) -> Option<&Container> {
        let name = &self.inspect.as_ref()?.name;
        self.containers.iter().find(|c| &c.name == name)
    }

    /// Copy row `i` of the Access panel (its real value, even when hidden).
    fn copy_access(&mut self, i: Option<usize>) {
        let Some(item) = i.and_then(|i| self.inspect.as_ref()?.access.get(i)) else {
            let msg = match i {
                Some(n) => format!("There is no row {}", n + 1),
                None => "Nothing to copy: no port is published".into(),
            };
            self.inspect_note = Some((msg, true));
            return;
        };
        let label = item.label.clone();
        self.inspect_note = Some(match crate::clipboard::copy(&item.value) {
            Ok(how) => (format!("Copied {label}{}", via(how)), false),
            Err(e) => (e, true),
        });
    }

    /// `y` on the dashboard: copy the container's connection URL without opening inspect.
    fn copy_url(&mut self, c: &Container) {
        let svc = docker::service_of(c, &self.services);
        self.status = Some(match inspect::load(c, svc) {
            Ok(d) => match d.primary.map(|i| &d.access[i]) {
                Some(item) => match crate::clipboard::copy(&item.value) {
                    Ok(how) => (format!("Copied {} of {}{}", item.label, c.name, via(how)), false),
                    Err(e) => (e, true),
                },
                None => (format!("{} publishes no port to copy", c.name), true),
            },
            Err(e) => (e, true),
        });
    }

    fn key_inspect(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        self.inspect_note = None;
        match k.code {
            KeyCode::Char('y') => {
                let primary = self.inspect.as_ref().and_then(|d| d.primary);
                self.copy_access(primary);
                return;
            }
            KeyCode::Char(c @ '1'..='9') => {
                self.copy_access(Some(c as usize - '1' as usize));
                return;
            }
            _ => {}
        }
        let max = self.inspect_max.get();
        let page = 10;
        if self.pending.take() == Some('g') && k.code == KeyCode::Char('g') {
            self.inspect_scroll = 0;
            return;
        }
        let s = self.inspect_scroll;
        self.inspect_scroll = match k.code {
            KeyCode::Char('d') if ctrl => s.saturating_add(page),
            KeyCode::Char('u') if ctrl => s.saturating_sub(page),
            KeyCode::Char('j') | KeyCode::Down => s.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => s.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => s.saturating_add(page),
            KeyCode::PageUp => s.saturating_sub(page),
            KeyCode::Char('G') | KeyCode::End => max,
            KeyCode::Home => 0,
            KeyCode::Char('g') => {
                self.pending = Some('g');
                s
            }
            KeyCode::Tab | KeyCode::Char('p') => {
                self.reveal = !self.reveal;
                s
            }
            KeyCode::Char('r') => {
                self.refresh();
                if let Some(c) = self.inspected().cloned() {
                    let scroll = s;
                    let reveal = self.reveal;
                    self.open_inspect(&c);
                    self.reveal = reveal;
                    scroll
                } else {
                    s
                }
            }
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace | KeyCode::Char('i') => {
                self.screen = Screen::Services;
                self.reveal = false;
                self.inspect = None;
                s
            }
            KeyCode::Char('q') => {
                self.quit_prompt = true;
                s
            }
            _ => s,
        }
        .min(max);
    }

    /// Shared list navigation (j/k, arrows, gg/G, Home/End). Returns true if handled.
    fn list_nav(&mut self, code: KeyCode, cursor: usize, len: usize) -> Option<usize> {
        if len == 0 {
            return None;
        }
        if self.pending.take() == Some('g') && code == KeyCode::Char('g') {
            return Some(0);
        }
        match code {
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => Some((cursor + 1) % len),
            KeyCode::Char('k') | KeyCode::Up => Some((cursor + len - 1) % len),
            KeyCode::Home => Some(0),
            KeyCode::Char('G') | KeyCode::End => Some(len - 1),
            KeyCode::Char('g') => {
                self.pending = Some('g');
                Some(cursor)
            }
            _ => None,
        }
    }

    fn digit(code: KeyCode, len: usize) -> Option<usize> {
        match code {
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                (i < len).then_some(i)
            }
            _ => None,
        }
    }

    /// Home screen: services and containers form one list; `j`/`k` run
    /// through both, Tab jumps between them.
    fn key_services(&mut self, k: KeyEvent) {
        let ns = self.services.len();
        let nc = self.shown_containers().len();
        let code = k.code;

        if self.pending == Some('d') {
            self.pending = None;
            if code == KeyCode::Char('d')
                && let Some(c) = self.selected_container()
            {
                self.remove_prompt = Some(c.name.clone());
                return;
            }
        }
        if matches!(code, KeyCode::Tab | KeyCode::BackTab) {
            self.in_containers = !self.in_containers && nc > 0;
            return;
        }
        let at = if self.in_containers { ns + self.container_cursor } else { self.service_cursor };
        if let Some(c) = self.list_nav(code, at, ns + nc) {
            self.in_containers = c >= ns;
            if self.in_containers {
                self.container_cursor = c - ns;
            } else {
                self.service_cursor = c;
            }
            return;
        }
        if let Some(i) = Self::digit(code, ns) {
            self.in_containers = false;
            self.service_cursor = i;
            self.choose_service(i);
            return;
        }
        match code {
            KeyCode::Char('a') => {
                let keep = self.selected_container().map(|c| c.name.clone());
                self.show_stopped = !self.show_stopped;
                self.fix_container_cursor(keep);
                return;
            }
            KeyCode::Char('r') => {
                self.status = None;
                self.refresh();
                return;
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.outcome = Some(Outcome::Quit);
                return;
            }
            _ => {}
        }

        let Some(c) = self.selected_container().cloned() else {
            if matches!(code, KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right | KeyCode::Char(' ')) {
                self.choose_service(self.service_cursor);
            }
            return;
        };
        match code {
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => self.outcome = Some(Outcome::Attach(Attach::Connect(c))),
            KeyCode::Char('s') => self.outcome = Some(Outcome::Attach(Attach::Shell(c))),
            KeyCode::Char('i') => self.open_inspect(&c),
            KeyCode::Char('y') => self.copy_url(&c),
            KeyCode::Char('L') => self.outcome = Some(Outcome::Attach(Attach::Logs(c))),
            KeyCode::Char('S') => self.queue_job(if c.running { Job::Stop } else { Job::Start }),
            KeyCode::Char('R') => self.queue_job(Job::Restart),
            KeyCode::Char('d') => self.pending = Some('d'),
            _ => {}
        }
    }

    fn key_select(&mut self, k: KeyEvent) {
        let n = self.options().len();
        if let Some(c) = self.list_nav(k.code, self.option_cursor, n) {
            self.option_cursor = c;
            return;
        }
        if let Some(i) = Self::digit(k.code, n) {
            self.option_cursor = i;
            self.submit();
            return;
        }
        match k.code {
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right | KeyCode::Char(' ') => self.submit(),
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => self.back(),
            KeyCode::Char('q') => self.quit_prompt = true,
            _ => {}
        }
    }

    fn key_confirm(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.confirm = true;
                self.submit();
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.confirm = false;
                self.submit();
            }
            KeyCode::Char('h') | KeyCode::Left => self.confirm = true,
            KeyCode::Char('l') | KeyCode::Right => self.confirm = false,
            KeyCode::Tab | KeyCode::Char(' ') => self.confirm = !self.confirm,
            KeyCode::Enter | KeyCode::Char('j') | KeyCode::Down => self.submit(),
            KeyCode::Esc | KeyCode::Char('k') | KeyCode::Up | KeyCode::Backspace => self.back(),
            KeyCode::Char('q') => self.quit_prompt = true,
            _ => {}
        }
    }

    fn key_text(&mut self, k: KeyEvent) {
        let numeric = matches!(self.current_field().kind, FieldKind::Port | FieldKind::Number);
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            match k.code {
                KeyCode::Char('r') => self.reveal = !self.reveal,
                KeyCode::Char('w') => self.input.delete_word_back(),
                KeyCode::Char('u') => self.input.delete_to_start(),
                KeyCode::Char('a') => self.input.home(),
                KeyCode::Char('e') => self.input.end(self.mode == Mode::Insert),
                KeyCode::Char('h') => self.input.backspace(),
                _ => {}
            }
            if self.mode == Mode::Normal {
                self.input.clamp_normal();
            }
            return;
        }
        if k.modifiers.contains(KeyModifiers::ALT) {
            return;
        }
        match self.mode {
            Mode::Insert => match k.code {
                KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    self.input.left();
                    self.input.clamp_normal();
                }
                KeyCode::Enter | KeyCode::Down => self.submit(),
                KeyCode::Up => self.back(),
                KeyCode::Tab => self.fill_default(),
                KeyCode::Backspace => self.input.backspace(),
                KeyCode::Delete => self.input.delete(),
                KeyCode::Left => self.input.left(),
                KeyCode::Right => self.input.right(true),
                KeyCode::Home => self.input.home(),
                KeyCode::End => self.input.end(true),
                KeyCode::Char(c) => {
                    if numeric && !c.is_ascii_digit() {
                        self.error = Some("Only digits are allowed here".into());
                    } else {
                        self.error = None;
                        self.input.insert(c);
                    }
                }
                _ => {}
            },
            Mode::Normal => self.key_text_normal(k.code),
        }
    }

    fn key_text_normal(&mut self, code: KeyCode) {
        use KeyCode::Char;
        let insert = |app: &mut Self| app.mode = Mode::Insert;

        if let Some(p) = self.pending.take() {
            match (p, code) {
                ('d', Char('d')) => self.input.clear(),
                ('d', Char('w')) => self.input.delete_word_forward(),
                ('d', Char('$')) => self.input.delete_to_end(),
                ('d', Char('0')) => self.input.delete_to_start(),
                ('c', Char('c')) => {
                    self.input.clear();
                    insert(self);
                }
                ('c', Char('w')) => {
                    self.input.change_word();
                    insert(self);
                }
                ('c', Char('$')) => {
                    self.input.delete_to_end();
                    insert(self);
                }
                ('g', Char('g')) => self.input.home(),
                _ => {}
            }
            if self.mode == Mode::Normal {
                self.input.clamp_normal();
            }
            return;
        }

        match code {
            Char('h') | KeyCode::Left | KeyCode::Backspace => self.input.left(),
            Char('l') | KeyCode::Right | Char(' ') => self.input.right(false),
            Char('0') | Char('^') | KeyCode::Home => self.input.home(),
            Char('$') | KeyCode::End => self.input.end(false),
            Char('w') | Char('W') => self.input.word_forward(),
            Char('b') | Char('B') => self.input.word_back(),
            Char('e') | Char('E') => self.input.word_end(),
            Char('x') | KeyCode::Delete => self.input.delete(),
            Char('X') => self.input.backspace(),
            Char('D') => self.input.delete_to_end(),
            Char('C') => {
                self.input.delete_to_end();
                insert(self);
            }
            Char('S') => {
                self.input.clear();
                insert(self);
            }
            Char('s') => {
                self.input.delete();
                insert(self);
            }
            Char('i') => insert(self),
            Char('a') => {
                self.input.right(true);
                insert(self);
            }
            Char('I') => {
                self.input.home();
                insert(self);
            }
            Char('A') => {
                self.input.end(true);
                insert(self);
            }
            Char(c @ ('d' | 'c' | 'g')) => self.pending = Some(c),
            Char('k') | KeyCode::Up => self.back(),
            Char('j') | KeyCode::Down | KeyCode::Enter => self.submit(),
            KeyCode::Tab => self.fill_default(),
            Char('q') => self.quit_prompt = true,
            _ => {}
        }
        if self.mode == Mode::Normal && self.screen == Screen::Question {
            self.input.clamp_normal();
        }
    }

    fn key_review(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if k.code == KeyCode::Tab || (ctrl && k.code == KeyCode::Char('r')) {
            self.reveal = !self.reveal;
            return;
        }
        let vis = self.visible();
        if let Some(c) = self.list_nav(k.code, self.review_cursor, vis.len()) {
            self.review_cursor = c;
            return;
        }
        match k.code {
            KeyCode::Enter | KeyCode::Char('y') => self.launch(),
            KeyCode::Char('c') => self.start_export(),
            KeyCode::Char('e') | KeyCode::Char('i') | KeyCode::Char('l') | KeyCode::Right => {
                if let Some(&i) = vis.get(self.review_cursor) {
                    self.enter_question(i);
                }
            }
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
                if let Some(&i) = vis.last() {
                    self.enter_question(i);
                }
            }
            KeyCode::Char('q') => self.quit_prompt = true,
            _ => {}
        }
    }
}

/// Copies through the terminal can't be confirmed, so say how it was sent.
fn via(how: &str) -> &'static str {
    if how == "terminal" { " (via the terminal)" } else { "" }
}

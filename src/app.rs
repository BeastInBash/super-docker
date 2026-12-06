//! Application state and key handling for the interactive wizard.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::compose;
use crate::docker::{self, DockerInfo};
use crate::input::Input;
use crate::services::{Answers, DefaultValue, Field, FieldKind, Service};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Services,
    Question,
    Review,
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
            from_review: false,
            export_from: None,
            pending: None,
        };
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
        }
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

    fn key_services(&mut self, k: KeyEvent) {
        let n = self.services.len();
        if let Some(c) = self.list_nav(k.code, self.service_cursor, n) {
            self.service_cursor = c;
            return;
        }
        if let Some(i) = Self::digit(k.code, n) {
            self.service_cursor = i;
            self.choose_service(i);
            return;
        }
        match k.code {
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right | KeyCode::Char(' ') => {
                self.choose_service(self.service_cursor)
            }
            KeyCode::Char('q') | KeyCode::Esc => self.outcome = Some(Outcome::Quit),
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

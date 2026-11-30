use crate::{
    catalog::{Catalog, Wordlist},
    engine::{self, Action, Control},
    gpu_guide::GpuGuide,
    storage::{DeleteKind, Library, LocalState},
};
use anyhow::{Context, Result, ensure};
use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{
        Block, Borders, Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Table,
        TableState, Wrap,
    },
};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::atomic::Ordering,
    thread::{self, JoinHandle},
    time::Duration,
};

mod theme;
const APP_MENU: [&str; 9] = [
    "Back to wordlists",
    "Search catalog...",
    "Mark / unmark highlighted wordlist",
    "Mark all visible / clear marks",
    "Edit configuration",
    "Reload configuration",
    "Cancel active job and clear queue",
    "Help",
    "Quit",
];
const ACTION_MENU: [&str; 9] = [
    "Download / resume",
    "Unpack to ready/",
    "Verify downloaded file",
    "Import local file/archive",
    "Open local folder",
    "Open publisher page",
    "Delete local data...",
    "Use with wifi-gpu...",
    "Back to wordlists",
];
const DELETE_MENU: [&str; 4] = [
    "Archive + partial download (keep ready files)",
    "Unpacked ready files (keep archive)",
    "All local data for this entry",
    "Back to actions",
];

#[derive(Clone)]
struct Job {
    entry: Wordlist,
    action: Action,
}
struct Running {
    job: Job,
    control: Control,
    handle: JoinHandle<Result<String>>,
}
enum Modal {
    Main(usize),
    Actions(usize),
    Delete(usize),
    Confirm {
        kind: DeleteKind,
        accept: bool,
    },
    Search,
    Import(String),
    Help(u16),
    Gpu {
        guide: Box<GpuGuide>,
        file: usize,
        scroll: u16,
        max_scroll: u16,
    },
    Quit {
        accept: bool,
    },
}

pub struct App {
    pub catalog: Catalog,
    pub library: Library,
    pub config: PathBuf,
    storage_overridden: bool,
    states: Vec<LocalState>,
    state_errors: Vec<Option<String>>,
    pub selected: usize,
    filter: String,
    marked: HashSet<String>,
    queue: VecDeque<Job>,
    running: Option<Running>,
    modal: Option<Modal>,
    messages: VecDeque<String>,
    quitting: bool,
    terminal_too_small: bool,
    table: TableState,
}

pub fn bytes(n: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut i = 0;
    while value >= 1024.0 && i < units.len() - 1 {
        value /= 1024.0;
        i += 1;
    }
    format!("{value:.1} {}", units[i])
}

impl App {
    pub fn new(
        catalog: Catalog,
        library: Library,
        config: PathBuf,
        storage_overridden: bool,
    ) -> Self {
        let mut app = Self {
            catalog,
            library,
            config,
            storage_overridden,
            states: vec![],
            state_errors: vec![],
            selected: 0,
            filter: String::new(),
            marked: HashSet::new(),
            queue: VecDeque::new(),
            running: None,
            modal: None,
            messages: VecDeque::new(),
            quitting: false,
            terminal_too_small: false,
            table: TableState::default(),
        };
        app.refresh();
        app.message(
            "Up/Down: select. Enter/Right: actions. Left/Tab: app menu. No automatic downloads.",
        );
        app
    }
    fn message(&mut self, message: impl Into<String>) {
        self.messages.push_back(message.into());
        while self.messages.len() > 100 {
            self.messages.pop_front();
        }
    }
    fn refresh(&mut self) {
        (self.states, self.state_errors) = self
            .catalog
            .wordlists
            .iter()
            .map(|entry| match self.library.state(entry) {
                Ok(state) => (state, None),
                Err(error) => (LocalState::default(), Some(format!("{error:#}"))),
            })
            .unzip();
    }
    fn visible(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        self.catalog
            .wordlists
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                format!("{} {} {}", e.name, e.category, e.id)
                    .to_lowercase()
                    .contains(&needle)
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn current(&self) -> Option<usize> {
        let visible = self.visible();
        visible
            .get(self.selected.min(visible.len().saturating_sub(1)))
            .copied()
    }
    fn enqueue(&mut self, action: Action) {
        let indices: Vec<usize> = if self.marked.is_empty() {
            self.current().into_iter().collect()
        } else {
            self.catalog
                .wordlists
                .iter()
                .enumerate()
                .filter(|(_, e)| self.marked.contains(&e.id))
                .map(|(i, _)| i)
                .collect()
        };
        for i in indices {
            let entry = &self.catalog.wordlists[i];
            if matches!(action, Action::Download) && entry.url.is_none() {
                self.message("Manual source: press S to open the publisher, then I to import an individual archive.");
                continue;
            }
            if self
                .queue
                .iter()
                .any(|j| j.entry.id == entry.id && j.action.label() == action.label())
                || self.running.as_ref().is_some_and(|r| {
                    r.job.entry.id == entry.id && r.job.action.label() == action.label()
                })
            {
                continue;
            }
            self.queue.push_back(Job {
                entry: entry.clone(),
                action: action.clone(),
            });
        }
    }
    fn selected_action(&mut self, action: Action) {
        if let Some(i) = self.current() {
            self.queue.push_back(Job {
                entry: self.catalog.wordlists[i].clone(),
                action,
            });
        }
    }
    fn open_source(&mut self) -> Result<()> {
        if let Some(i) = self.current() {
            open_location(&self.catalog.wordlists[i].source_page, false)?;
        }
        Ok(())
    }
    fn open_folder(&mut self) -> Result<()> {
        if let Some(i) = self.current() {
            let p = self.library.paths(&self.catalog.wordlists[i])?;
            let folder = if p.ready.is_dir() { p.ready } else { p.dir };
            ensure!(folder.is_dir(), "No local files yet");
            open_location(&folder.to_string_lossy(), true)?;
        }
        Ok(())
    }
    fn open_gpu_guide(&mut self) -> Result<()> {
        if let Some(i) = self.current() {
            let guide = GpuGuide::load(
                &self.library,
                &self.catalog.wordlists[i],
                &self.config,
                None,
                None,
            )?;
            // Validate the paths before opening the view; no recovery process is started.
            guide.text(0)?;
            self.modal = Some(Modal::Gpu {
                guide: Box::new(guide),
                file: 0,
                scroll: 0,
                max_scroll: 0,
            });
        }
        Ok(())
    }
    fn reload(&mut self) -> Result<()> {
        ensure!(
            self.running.is_none() && self.queue.is_empty(),
            "Wait for jobs to finish before reloading the catalog"
        );
        let (mut catalog, _) = Catalog::load(&self.config)?;
        if self.storage_overridden {
            catalog.storage_dir = self.library.root.clone();
        }
        ensure!(
            catalog.storage_dir.canonicalize().ok().as_ref() == Some(&self.library.root),
            "Storage directory changed; restart the app to use it"
        );
        self.catalog = catalog;
        self.selected = 0;
        self.marked.clear();
        self.refresh();
        self.message("Catalog reloaded");
        Ok(())
    }
    pub fn tick(&mut self) {
        if self
            .running
            .as_ref()
            .is_some_and(|r| r.handle.is_finished())
        {
            let running = self.running.take().unwrap();
            match running.handle.join() {
                Ok(Ok(message)) => self.message(message),
                Ok(Err(error)) => self.message(format!("{}: {error:#}", running.job.entry.name)),
                Err(_) => self.message("Worker stopped unexpectedly; partial download retained"),
            }
            self.refresh();
        }
        if self.running.is_none()
            && !self.quitting
            && let Some(job) = self.queue.pop_front()
        {
            let library = self.library.clone();
            let work = job.clone();
            let control = Control::default();
            let thread_control = control.clone();
            let handle = thread::spawn(move || {
                engine::run(&library, &work.entry, &work.action, &thread_control)
            });
            self.running = Some(Running {
                job,
                control,
                handle,
            });
        }
    }
    fn quit(&mut self) {
        self.queue.clear();
        self.quitting = true;
        if let Some(running) = &self.running {
            running.control.cancel.store(true, Ordering::Relaxed);
        }
    }
    fn request_quit(&mut self) {
        if self.running.is_some() || !self.queue.is_empty() {
            self.modal = Some(Modal::Quit { accept: false });
        } else {
            self.quit();
        }
    }
    fn cancel_jobs(&mut self) {
        self.queue.clear();
        if let Some(r) = &self.running {
            r.control.cancel.store(true, Ordering::Relaxed);
        }
        self.message("Cancelling active job and clearing queue; waiting for cleanup.");
    }
    fn toggle_mark(&mut self) {
        if let Some(i) = self.current() {
            let id = self.catalog.wordlists[i].id.clone();
            if !self.marked.remove(&id) {
                self.marked.insert(id);
            }
        }
    }
    fn toggle_all(&mut self) {
        if self.marked.is_empty() {
            for i in self.visible() {
                self.marked.insert(self.catalog.wordlists[i].id.clone());
            }
        } else {
            self.marked.clear();
        }
    }
    fn paste(&mut self, text: &str) {
        if self.terminal_too_small || self.quitting {
            return;
        }
        match &mut self.modal {
            Some(Modal::Import(path)) => path.push_str(&text.replace(['\r', '\n'], "")),
            Some(Modal::Search) => {
                self.filter.push_str(&text.replace(['\r', '\n'], ""));
                self.selected = 0;
            }
            _ => (),
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind == KeyEventKind::Release
            || (key.kind == KeyEventKind::Repeat
                && matches!(key.code, KeyCode::Enter | KeyCode::Right))
        {
            return Ok(());
        }
        if self.quitting {
            return Ok(());
        }
        // A resize can hide a pending confirmation. Never dispatch unseen menu
        // actions; retain only the controls displayed in the small-screen view.
        if self.terminal_too_small {
            match key.code {
                KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.quit()
                }
                KeyCode::Char('q' | 'Q') => self.quit(),
                KeyCode::Char('c' | 'C') => self.cancel_jobs(),
                _ => (),
            }
            return Ok(());
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.request_quit();
            return Ok(());
        }
        if let Some(modal) = self.modal.take() {
            match modal {
                Modal::Gpu {
                    guide,
                    mut file,
                    mut scroll,
                    max_scroll,
                } => {
                    match key.code {
                        KeyCode::Esc | KeyCode::Left | KeyCode::Enter => {
                            self.modal = Some(Modal::Actions(7));
                            return Ok(());
                        }
                        KeyCode::Down => scroll = scroll.saturating_add(1).min(max_scroll),
                        KeyCode::Up => scroll = scroll.saturating_sub(1),
                        KeyCode::PageDown => scroll = scroll.saturating_add(10).min(max_scroll),
                        KeyCode::PageUp => scroll = scroll.saturating_sub(10),
                        KeyCode::Home => scroll = 0,
                        KeyCode::End => scroll = max_scroll,
                        KeyCode::Tab if !guide.files.is_empty() => {
                            file = (file + 1) % guide.files.len();
                            scroll = 0;
                        }
                        KeyCode::BackTab if !guide.files.is_empty() => {
                            file = (file + guide.files.len() - 1) % guide.files.len();
                            scroll = 0;
                        }
                        _ => (),
                    }
                    self.modal = Some(Modal::Gpu {
                        guide,
                        file,
                        scroll,
                        max_scroll,
                    });
                }
                Modal::Search => match key.code {
                    KeyCode::Esc => {
                        self.filter.clear();
                        self.selected = 0;
                    }
                    KeyCode::Enter => (),
                    KeyCode::Backspace => {
                        self.filter.pop();
                        self.selected = 0;
                        self.modal = Some(Modal::Search);
                    }
                    KeyCode::Char(c) => {
                        self.filter.push(c);
                        self.selected = 0;
                        self.modal = Some(Modal::Search);
                    }
                    _ => self.modal = Some(Modal::Search),
                },
                Modal::Import(mut path) => match key.code {
                    KeyCode::Esc => (),
                    KeyCode::Enter => {
                        ensure!(!path.trim().is_empty(), "Import path is empty");
                        self.selected_action(Action::Import(PathBuf::from(
                            path.trim().trim_matches('"'),
                        )));
                    }
                    KeyCode::Backspace => {
                        path.pop();
                        self.modal = Some(Modal::Import(path));
                    }
                    KeyCode::Char(c) => {
                        path.push(c);
                        self.modal = Some(Modal::Import(path));
                    }
                    _ => self.modal = Some(Modal::Import(path)),
                },
                Modal::Confirm { kind, mut accept } => match key.code {
                    KeyCode::Char('y' | 'Y') | KeyCode::Enter
                        if accept || key.code != KeyCode::Enter =>
                    {
                        ensure!(
                            self.running.is_none() && self.queue.is_empty(),
                            "Finish or cancel queued jobs before deleting"
                        );
                        self.selected_action(Action::Delete(kind));
                    }
                    KeyCode::Enter | KeyCode::Esc | KeyCode::Left | KeyCode::Char('n' | 'N') => (),
                    _ => {
                        match key.code {
                            KeyCode::Up | KeyCode::Home => accept = false,
                            KeyCode::Down | KeyCode::End => accept = true,
                            _ => (),
                        }
                        self.modal = Some(Modal::Confirm { kind, accept });
                    }
                },
                Modal::Quit { mut accept } => match key.code {
                    KeyCode::Char('y' | 'Y') | KeyCode::Enter
                        if accept || key.code != KeyCode::Enter =>
                    {
                        self.quit()
                    }
                    KeyCode::Enter | KeyCode::Esc | KeyCode::Left | KeyCode::Char('n' | 'N') => (),
                    _ => {
                        match key.code {
                            KeyCode::Up | KeyCode::Home => accept = false,
                            KeyCode::Down | KeyCode::End => accept = true,
                            _ => (),
                        }
                        self.modal = Some(Modal::Quit { accept });
                    }
                },
                Modal::Help(mut scroll) => {
                    if !matches!(
                        key.code,
                        KeyCode::Esc | KeyCode::Left | KeyCode::Enter | KeyCode::Char('?' | 'h')
                    ) {
                        match key.code {
                            KeyCode::Up => scroll = scroll.saturating_sub(1),
                            KeyCode::Down => scroll = (scroll + 1).min(20),
                            KeyCode::Home => scroll = 0,
                            _ => (),
                        }
                        self.modal = Some(Modal::Help(scroll));
                    }
                }
                Modal::Main(mut row) => {
                    match key.code {
                        KeyCode::Esc | KeyCode::Left | KeyCode::Tab => return Ok(()),
                        KeyCode::Enter | KeyCode::Right => {
                            match row {
                                0 => (),
                                1 => self.modal = Some(Modal::Search),
                                2 => self.toggle_mark(),
                                3 => self.toggle_all(),
                                4 => edit_config(&self.config)?,
                                5 => self.reload()?,
                                6 => self.cancel_jobs(),
                                7 => self.modal = Some(Modal::Help(0)),
                                _ => self.request_quit(),
                            }
                            return Ok(());
                        }
                        _ => menu_move(&mut row, APP_MENU.len(), key.code),
                    }
                    self.modal = Some(Modal::Main(row));
                }
                Modal::Actions(mut row) => {
                    match key.code {
                        KeyCode::Esc | KeyCode::Left => return Ok(()),
                        KeyCode::Enter | KeyCode::Right => {
                            match row {
                                0 => self.enqueue(Action::Download),
                                1 => self.enqueue(Action::Unpack),
                                2 => self.enqueue(Action::Verify),
                                3 => self.modal = Some(Modal::Import(String::new())),
                                4 => self.open_folder()?,
                                5 => self.open_source()?,
                                6 => self.modal = Some(Modal::Delete(0)),
                                7 => self.open_gpu_guide()?,
                                _ => (),
                            };
                            return Ok(());
                        }
                        _ => menu_move(&mut row, ACTION_MENU.len(), key.code),
                    }
                    self.modal = Some(Modal::Actions(row));
                }
                Modal::Delete(mut row) => {
                    match key.code {
                        KeyCode::Esc | KeyCode::Left => {
                            self.modal = Some(Modal::Actions(6));
                            return Ok(());
                        }
                        KeyCode::Enter | KeyCode::Right => {
                            self.modal = Some(if row == DELETE_MENU.len() - 1 {
                                Modal::Actions(6)
                            } else {
                                Modal::Confirm {
                                    kind: [DeleteKind::Archive, DeleteKind::Ready, DeleteKind::All]
                                        [row],
                                    accept: false,
                                }
                            });
                            return Ok(());
                        }
                        _ => menu_move(&mut row, DELETE_MENU.len(), key.code),
                    }
                    self.modal = Some(Modal::Delete(row));
                }
            }
            return Ok(());
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(self.visible().len().saturating_sub(1))
            }
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.visible().len().saturating_sub(1),
            KeyCode::Enter | KeyCode::Right if self.current().is_some() => {
                self.modal = Some(Modal::Actions(0))
            }
            KeyCode::Left | KeyCode::Tab | KeyCode::BackTab => self.modal = Some(Modal::Main(0)),
            KeyCode::Char(' ') => self.toggle_mark(),
            KeyCode::Char('a') => self.toggle_all(),
            KeyCode::Char('d') => self.enqueue(Action::Download),
            KeyCode::Char('u') => self.enqueue(Action::Unpack),
            KeyCode::Char('v') => self.enqueue(Action::Verify),
            KeyCode::Char('i') => self.modal = Some(Modal::Import(String::new())),
            KeyCode::Char('x') => self.modal = Some(Modal::Delete(0)),
            KeyCode::Char('s') => self.open_source()?,
            KeyCode::Char('o') => self.open_folder()?,
            KeyCode::Char('e') => edit_config(&self.config)?,
            KeyCode::Char('r') => self.reload()?,
            KeyCode::Char('/') => self.modal = Some(Modal::Search),
            KeyCode::Esc => {
                self.filter.clear();
                self.marked.clear();
                self.selected = 0;
            }
            KeyCode::Char('c') => self.cancel_jobs(),
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('?') => self.modal = Some(Modal::Help(0)),
            _ => (),
        }
        Ok(())
    }
    pub fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        frame.render_widget(Block::default().style(theme::panel()), area);
        self.terminal_too_small = area.width < 70 || area.height < 20;
        if self.terminal_too_small {
            frame.render_widget(Paragraph::new("WiFi Wordlists\nEnlarge terminal to at least 70 x 20.\nQ / Ctrl+C: cancel jobs and quit.\nC: cancel jobs. Other input is paused.").block(theme::block()), area);
            return;
        }
        if let Some(Modal::Gpu {
            guide,
            file,
            scroll,
            max_scroll,
        }) = &mut self.modal
        {
            let block = theme::block().title(" Use with wifi-gpu ");
            let inside = block.inner(area);
            frame.render_widget(block, area);
            let sections =
                Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(inside);
            let text = guide
                .text(*file)
                .unwrap_or_else(|error| format!("Cannot create commands: {error:#}"));
            let paragraph = Paragraph::new(text).wrap(Wrap { trim: false });
            *max_scroll = paragraph
                .line_count(sections[0].width)
                .saturating_sub(sections[0].height as usize)
                .min(u16::MAX as usize) as u16;
            *scroll = (*scroll).min(*max_scroll);
            frame.render_widget(paragraph.scroll((*scroll, 0)), sections[0]);
            frame.render_widget(Paragraph::new("Up/Down/PgUp/PgDn: scroll | Home/End: first/last\nTab/Shift+Tab: next/previous file | Left/Esc/Enter: back").style(theme::accent()), sections[1]);
            return;
        }
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(7),
                Constraint::Length(if self.running.is_some() { 5 } else { 4 }),
                Constraint::Length(4),
                Constraint::Length(2),
            ])
            .split(area);
        let title = Line::from(vec![
            Span::styled(" WiFi Wordlists ", theme::accent()),
            Span::raw(format!(
                "v{} | {} lists | {} marked | {} queued",
                env!("CARGO_PKG_VERSION"),
                self.catalog.wordlists.len(),
                self.marked.len(),
                self.queue.len()
            )),
        ]);
        frame.render_widget(
            Paragraph::new(vec![
                title,
                Line::from(format!(" Library: {}", self.library.root.display())),
            ])
            .block(theme::block().borders(Borders::BOTTOM)),
            layout[0],
        );
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
            .split(layout[1]);
        let visible = self.visible();
        self.selected = self.selected.min(visible.len().saturating_sub(1));
        self.table.select(if visible.is_empty() {
            None
        } else {
            Some(self.selected)
        });
        let compact = area.width < 110;
        let rows = visible.iter().map(|&i| {
            let e = &self.catalog.wordlists[i];
            let local = &self.states[i];
            let state = if self
                .running
                .as_ref()
                .is_some_and(|r| r.job.entry.id == e.id)
            {
                "Working"
            } else if self.queue.iter().any(|j| j.entry.id == e.id) {
                "Queued"
            } else if self.state_errors[i].is_some() {
                "Error"
            } else if e.url.is_none() && local.archive == 0 && !local.ready {
                "Manual source"
            } else {
                local.label()
            };
            let mut cells = vec![
                Cell::from(if self.marked.contains(&e.id) {
                    "[x]"
                } else {
                    "[ ]"
                }),
                Cell::from(e.name.clone()),
            ];
            if !compact {
                cells.push(Cell::from(
                    e.download_bytes
                        .map(bytes)
                        .unwrap_or_else(|| "Unknown".into()),
                ));
            }
            cells.push(Cell::from(state));
            Row::new(cells)
        });
        let widths = if compact {
            vec![
                Constraint::Length(3),
                Constraint::Fill(1),
                Constraint::Length(14),
            ]
        } else {
            vec![
                Constraint::Length(3),
                Constraint::Fill(1),
                Constraint::Length(10),
                Constraint::Length(14),
            ]
        };
        let headers = if compact {
            vec!["", "WORDLIST", "LOCAL STATE"]
        } else {
            vec!["", "WORDLIST", "DOWNLOAD", "LOCAL STATE"]
        };
        let table = Table::new(rows, widths)
            .header(Row::new(headers).style(theme::accent()))
            .block(theme::block().title(if self.filter.is_empty() {
                " Catalog ".into()
            } else {
                format!(" Search: {} ", self.filter)
            }))
            .row_highlight_style(theme::selection_style())
            .highlight_symbol("> ");
        frame.render_stateful_widget(table, columns[0], &mut self.table);
        let mut details = Vec::new();
        if let Some(i) = self.current() {
            let e = &self.catalog.wordlists[i];
            let s = &self.states[i];
            details.push(Line::styled(&e.name, theme::accent()));
            details.push(Line::from(format!("{} | {:?}", e.category, e.format)));
            if let Some(error) = &self.state_errors[i] {
                details.push(Line::styled(format!("Error: {error}"), theme::error()));
            }
            if !compact {
                details.push(Line::from(""));
                details.push(Line::from(e.description.as_str()));
                details.push(Line::from(""));
            }
            if compact {
                details.push(Line::from(format!(
                    "Download: {}",
                    e.download_bytes
                        .map(bytes)
                        .unwrap_or_else(|| "unknown".into())
                )));
            }
            details.push(Line::from(format!(
                "Archive: {} | Partial: {}",
                bytes(s.archive),
                bytes(s.partial)
            )));
            details.push(Line::from(format!(
                "Estimated unpacked: {}",
                e.unpacked_bytes
                    .map(bytes)
                    .unwrap_or_else(|| "unknown".into())
            )));
            details.push(Line::from(format!("Integrity: {}", e.checksum_label())));
            if let Some(r) = &s.receipt {
                details.push(Line::from(format!(
                    "Recorded SHA-256: {}...",
                    r.sha256.chars().take(16).collect::<String>()
                )));
            }
            details.push(Line::from(format!("License: {}", e.license)));
            details.push(Line::from(""));
            details.push(Line::from("Enter: actions   S: publisher   O: files"));
        }
        frame.render_widget(
            Paragraph::new(details)
                .wrap(Wrap { trim: false })
                .block(theme::block().title(" Details ")),
            columns[1],
        );
        if let Some(running) = &self.running {
            let p = running
                .control
                .progress
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let ratio = p
                .total
                .filter(|n| *n > 0)
                .map(|n| (p.done as f64 / n as f64).clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let sections =
                Layout::vertical([Constraint::Length(2), Constraint::Length(3)]).split(layout[2]);
            let label = format!(
                "{}: {} | {} | {}/{} | {}/s",
                running.job.action.label(),
                running.job.entry.name,
                p.phase,
                bytes(p.done),
                p.total.map(bytes).unwrap_or_else(|| "unknown".into()),
                bytes(p.rate() as u64)
            );
            frame.render_widget(
                Paragraph::new(label).wrap(Wrap { trim: false }),
                sections[0],
            );
            frame.render_widget(
                Gauge::default()
                    .block(theme::block().title(if self.quitting {
                        " Cancelling before exit "
                    } else {
                        " Progress "
                    }))
                    .gauge_style(theme::accent())
                    .ratio(ratio)
                    .label(if p.total.is_some() {
                        format!("{:.1}%", ratio * 100.0)
                    } else {
                        "Waiting for size / working".into()
                    }),
                sections[1],
            );
        } else {
            frame.render_widget(Paragraph::new("No active job. Select entries with Space, then D to download or U to unpack.\nDownloads and unpacking run sequentially; the menu stays responsive.").wrap(Wrap { trim: false }).block(theme::block().title(" Queue ")), layout[2]);
        }
        let log: Vec<Line> = self
            .messages
            .iter()
            .rev()
            .take(2)
            .rev()
            .map(|s| Line::from(s.as_str()))
            .collect();
        frame.render_widget(
            Paragraph::new(log)
                .wrap(Wrap { trim: false })
                .block(theme::block().title(" Activity ")),
            layout[3],
        );
        frame.render_widget(
            Paragraph::new(vec![
                theme::shortcuts(&[
                    ("←/Tab", "Menu"),
                    ("↑↓", "Select"),
                    ("Enter", "Actions"),
                    ("Esc", "Back"),
                    ("Space", "Mark"),
                ]),
                theme::shortcuts(&[
                    ("D", "Download"),
                    ("U", "Unpack"),
                    ("V", "Verify"),
                    ("X", "Delete"),
                    ("?", "Help"),
                    ("R", "Reload"),
                    ("Q", "Quit"),
                ]),
            ]),
            layout[4],
        );
        if let Some(modal) = &self.modal {
            let rect = popup(
                area,
                76,
                if matches!(modal, Modal::Help(_)) {
                    18
                } else {
                    15
                },
            );
            frame.render_widget(Clear, rect);
            frame.render_widget(Block::default().style(theme::panel()), rect);
            match modal {
                Modal::Confirm { kind, accept } => {
                    let entry = self
                        .current()
                        .map(|i| self.catalog.wordlists[i].name.as_str())
                        .unwrap_or("none");
                    let target = match kind {
                        DeleteKind::Archive => "archive and partial download (keep ready files)",
                        DeleteKind::Ready => "unpacked ready files (keep archive)",
                        DeleteKind::All => "all local data for this entry",
                    };
                    draw_confirmation(
                        frame,
                        rect,
                        " Confirm deletion ",
                        &format!(
                            "Entry: {entry}\nDelete: {target}\n\nSelected local files will be removed permanently.\nOriginal imported files stay unchanged.\n\nUp/Down: choose. Enter: confirm. Left/Esc: cancel."
                        ),
                        ["Keep files", "Delete selected local files"],
                        *accept,
                    );
                    return;
                }
                Modal::Quit { accept } => {
                    draw_confirmation(
                        frame,
                        rect,
                        " Quit with jobs pending? ",
                        "The active job will be cancelled and the queue cleared.\nPartial downloads are kept for a later resume.\nThe app waits for cleanup before exiting.\n\nUp/Down: choose. Enter: confirm. Left/Esc: cancel.",
                        ["Keep working", "Cancel jobs and quit"],
                        *accept,
                    );
                    return;
                }
                _ => (),
            }
            let (title, lines, selection): (&str, Vec<String>, Option<usize>) = match modal {
                Modal::Main(row) => (
                    " App menu (Up/Down, Enter / Left back) ",
                    APP_MENU.iter().map(|s| s.to_string()).collect(),
                    Some(*row),
                ),
                Modal::Actions(row) => (
                    " Actions (Up/Down, Enter / Left back) ",
                    ACTION_MENU.iter().map(|s| s.to_string()).collect(),
                    Some(*row),
                ),
                Modal::Delete(row) => (
                    " Delete highlighted entry (Up/Down, Enter / Left back) ",
                    DELETE_MENU.iter().map(|s| s.to_string()).collect(),
                    Some(*row),
                ),
                Modal::Confirm { .. } | Modal::Quit { .. } | Modal::Gpu { .. } => unreachable!(),
                Modal::Search => (
                    " Search (Enter keeps filter / Esc clears) ",
                    vec![self.filter.clone()],
                    None,
                ),
                Modal::Import(path) => (
                    " Import (Enter confirms / Esc cancels) ",
                    vec![
                        "Paste the path of an individual file matching this entry's format.".into(),
                        "It will be copied, checked and stored; original stays unchanged.".into(),
                        path.clone(),
                    ],
                    None,
                ),
                Modal::Help(_) => (
                    " Help (Up/Down scroll, Enter / Left / Esc closes) ",
                    vec![
                        "Up/Down: select | Enter/Right: open or run an action",
                        "Left/Tab from catalog: app menu | Left/Esc in menus: back",
                        "App menu: search, selection, config, cancel jobs, help, quit",
                        "Confirmations: Up/Down, then Enter; Keep is selected first",
                        "Space: mark entry | A: mark all visible / clear marks",
                        "D/U/V: queue download/unpack/verify for marked entries",
                        "I: import a local archive for the highlighted entry",
                        "X: delete highlighted entry; always asks for confirmation",
                        "S: publisher in browser | O: local folder",
                        "Actions > Use with wifi-gpu: commands for the highlighted list",
                        "E: edit TOML in system editor | R: reload when idle",
                        "C: cancel active job AND clear queue",
                        "Q: quit | /: search | Esc: clear filter/marks",
                        "Plain, .gz, .tar.gz and .7z supported; no torrent/MEGA client",
                        "Ready files are unchanged bytes; no filtering/deduplication",
                    ]
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
                    None,
                ),
            };
            if let Some(row) = selection {
                let items = lines.into_iter().map(ListItem::new).collect::<Vec<_>>();
                let mut state = ListState::default().with_selected(Some(row));
                frame.render_stateful_widget(
                    List::new(items)
                        .block(theme::block().title(title))
                        .highlight_style(theme::selection_style())
                        .highlight_symbol("> "),
                    rect,
                    &mut state,
                );
            } else {
                frame.render_widget(
                    Paragraph::new(lines.join(if matches!(modal, Modal::Help(_)) {
                        "\n"
                    } else {
                        "\n\n"
                    }))
                    .scroll((
                        if let Modal::Help(scroll) = modal {
                            *scroll
                        } else {
                            0
                        },
                        0,
                    ))
                    .wrap(Wrap { trim: false })
                    .block(theme::block().title(title)),
                    rect,
                );
            }
        }
    }
}

fn menu_move(row: &mut usize, length: usize, key: KeyCode) {
    match key {
        KeyCode::Up => *row = row.saturating_sub(1),
        KeyCode::Down => *row = (*row + 1).min(length.saturating_sub(1)),
        KeyCode::Home => *row = 0,
        KeyCode::End => *row = length.saturating_sub(1),
        _ => (),
    }
}

fn draw_confirmation(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    body: &str,
    choices: [&str; 2],
    accept: bool,
) {
    let block = theme::block().title(title);
    let inside = block.inner(area);
    frame.render_widget(block, area);
    let sections = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(inside);
    frame.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), sections[0]);
    let mut state = ListState::default().with_selected(Some(usize::from(accept)));
    frame.render_stateful_widget(
        List::new(choices)
            .highlight_style(theme::selection_style())
            .highlight_symbol("> "),
        sections[1],
        &mut state,
    );
}

fn popup(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width.saturating_sub(2));
    let height = height.min(area.height.saturating_sub(2));
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

pub fn open_location(value: &str, folder: bool) -> Result<()> {
    #[cfg(windows)]
    {
        use std::process::Command;
        if folder {
            Command::new("explorer.exe").arg(value).spawn()?;
        } else {
            crate::catalog::validate_url(value)?;
            Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler", value])
                .spawn()?;
        }
    }
    #[cfg(not(windows))]
    {
        let _ = folder;
        std::process::Command::new("xdg-open").arg(value).spawn()?;
    }
    Ok(())
}
pub fn edit_config(path: &std::path::Path) -> Result<()> {
    #[cfg(windows)]
    {
        std::process::Command::new("notepad.exe")
            .arg(path)
            .spawn()?;
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-open").arg(path).spawn()?;
    }
    Ok(())
}

pub fn ensure_terminal() -> Result<()> {
    use std::io::IsTerminal;
    ensure!(
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
        "Interactive menu needs a terminal; use --help for noninteractive commands"
    );
    Ok(())
}

pub fn run(mut app: App) -> Result<()> {
    ensure_terminal()?;
    let result = ratatui::run(|terminal| -> Result<()> {
        execute!(std::io::stdout(), EnableBracketedPaste)?;
        loop {
            app.tick();
            if app.quitting && app.running.is_none() {
                break;
            }
            terminal.draw(|frame| app.render(frame))?;
            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(key) => {
                        if let Err(e) = app.key(key) {
                            app.message(format!("{e:#}"));
                        }
                    }
                    Event::Paste(text) => app.paste(&text),
                    _ => (),
                }
            }
        }
        Ok(())
    });
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    // Terminal errors also cancel/join the worker before releasing the library lock.
    if let Some(running) = app.running.take() {
        running.control.cancel.store(true, Ordering::Relaxed);
        let _ = running.handle.join();
    }
    result.context("Terminal session")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, App, crate::storage::LibraryLock) {
        let tmp = tempfile::tempdir().unwrap();
        let catalog = Catalog::parse(include_str!("../catalog.toml")).unwrap();
        let (library, lock) = Library::open(tmp.path()).unwrap();
        let app = App::new(catalog, library, PathBuf::from("catalog.toml"), false);
        (tmp, app, lock)
    }
    #[test]
    fn render_sizes() {
        let (_tmp, mut app, _lock) = fixture();
        for size in [(120, 40), (80, 24), (50, 12)] {
            let backend = ratatui::backend::TestBackend::new(size.0, size.1);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("WiFi Wordlists"));
        }
    }

    #[test]
    fn corrupt_receipt_is_visible_in_the_catalog_and_details() {
        let (_tmp, mut app, _lock) = fixture();
        let entry = &app.catalog.wordlists[0];
        app.library.prepare(entry).unwrap();
        std::fs::write(app.library.paths(entry).unwrap().receipt, b"{broken").unwrap();
        app.refresh();
        let backend = ratatui::backend::TestBackend::new(120, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.matches("Error").count() >= 2);
        assert!(text.contains("Invalid saved receipt"));
    }

    #[test]
    fn reload_keeps_explicit_storage_override_and_applies_catalog_edits() {
        let (tmp, mut app, _lock) = fixture();
        app.config = tmp.path().join("catalog.toml");
        app.storage_overridden = true;
        let mut changed = app.catalog.clone();
        changed.storage_dir = "different-library".into();
        changed.wordlists[0].name = "Edited name".into();
        std::fs::write(&app.config, toml::to_string(&changed).unwrap()).unwrap();
        app.reload().unwrap();
        assert_eq!(app.catalog.wordlists[0].name, "Edited name");
        assert_eq!(app.catalog.storage_dir, app.library.root);
        assert!(!tmp.path().join("different-library").exists());
    }

    #[test]
    fn reload_rejects_storage_change_without_an_override() {
        let (tmp, mut app, _lock) = fixture();
        app.config = tmp.path().join("catalog.toml");
        let mut changed = app.catalog.clone();
        changed.storage_dir = "different-library".into();
        changed.wordlists[0].name = "Not applied".into();
        std::fs::write(&app.config, toml::to_string(&changed).unwrap()).unwrap();
        assert!(
            app.reload()
                .unwrap_err()
                .to_string()
                .contains("Storage directory changed")
        );
        assert_ne!(app.catalog.wordlists[0].name, "Not applied");
        assert!(!tmp.path().join("different-library").exists());
    }
    #[test]
    fn deletion_requires_explicit_confirmation() {
        let (_tmp, mut app, _lock) = fixture();
        for code in [KeyCode::Char('x'), KeyCode::Enter, KeyCode::Enter] {
            app.key(KeyEvent::new(code, KeyModifiers::NONE)).unwrap();
        }
        assert!(app.queue.is_empty());
        app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(app.queue.is_empty());
    }
    #[test]
    fn search_and_queue() {
        let (_tmp, mut app, _lock) = fixture();
        for code in [
            KeyCode::Char('/'),
            KeyCode::Char('2'),
            KeyCode::Char('0'),
            KeyCode::Char('2'),
            KeyCode::Char('4'),
            KeyCode::Enter,
            KeyCode::Char('d'),
            KeyCode::Char('d'),
        ] {
            app.key(KeyEvent::new(code, KeyModifiers::NONE)).unwrap();
        }
        assert_eq!(app.queue.len(), 1);
        assert_eq!(app.queue[0].entry.id, "rockyou2024");
    }

    #[test]
    fn pasted_search_selects_the_first_matching_entry() {
        let (_tmp, mut app, _lock) = fixture();
        keys(&mut app, &[KeyCode::End, KeyCode::Char('/')]);
        app.paste("rockyou\r\n");
        assert_eq!(app.filter, "rockyou");
        assert!(app.visible().len() >= 2);
        assert_eq!(app.selected, 0);
        assert_eq!(app.current(), app.visible().first().copied());
    }

    #[test]
    fn paste_is_ignored_when_the_dialog_is_hidden_or_quitting() {
        let (_tmp, mut app, _lock) = fixture();
        app.modal = Some(Modal::Import(String::new()));
        render_small(&mut app);
        app.paste("hidden");
        assert!(matches!(&app.modal, Some(Modal::Import(path)) if path.is_empty()));
        let backend = ratatui::backend::TestBackend::new(120, 40);
        ratatui::Terminal::new(backend)
            .unwrap()
            .draw(|f| app.render(f))
            .unwrap();
        app.paste("words\r\n.txt");
        assert!(matches!(&app.modal, Some(Modal::Import(path)) if path == "words.txt"));
        app.quitting = true;
        app.paste("ignored");
        assert!(matches!(&app.modal, Some(Modal::Import(path)) if path == "words.txt"));
    }

    fn keys(app: &mut App, codes: &[KeyCode]) {
        for code in codes {
            app.key(KeyEvent::new(*code, KeyModifiers::NONE)).unwrap();
        }
    }

    #[test]
    fn arrows_select_wordlist_and_queue_the_selected_action() {
        let (_tmp, mut app, _lock) = fixture();
        keys(
            &mut app,
            &[
                KeyCode::Down,
                KeyCode::Right,
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Enter,
            ],
        );
        assert_eq!(app.queue.len(), 1);
        assert_eq!(app.queue[0].entry.id, "rockyou-original");
        assert!(matches!(app.queue[0].action, Action::Verify));
    }

    #[test]
    fn gpu_guide_selects_the_highlighted_list_and_cycles_files_without_queueing_jobs() {
        let (_tmp, mut app, _lock) = fixture();
        let ready = app.library.paths(&app.catalog.wordlists[1]).unwrap().ready;
        std::fs::create_dir_all(&ready).unwrap();
        std::fs::write(ready.join("a.txt"), b"password-a\n").unwrap();
        std::fs::write(ready.join("b.txt"), b"password-b\n").unwrap();
        keys(
            &mut app,
            &[
                KeyCode::Char('a'),
                KeyCode::Down,
                KeyCode::Right,
                KeyCode::End,
                KeyCode::Up,
                KeyCode::Enter,
            ],
        );
        assert!(
            matches!(&app.modal, Some(Modal::Gpu { guide, file: 0, .. }) if guide.id == "rockyou-original")
        );
        assert!(app.queue.is_empty());
        for (width, height) in [(70, 20), (120, 40)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| app.render(frame)).unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(screen.contains("Use with wifi-gpu"));
            assert!(screen.contains("File 1 of 2"));
            assert!(screen.contains("Left/Esc/Enter: back"));
            keys(&mut app, &[KeyCode::End]);
            terminal.draw(|frame| app.render(frame)).unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(screen.contains("--wifi-gpu --id"));
            assert!(
                matches!(&app.modal, Some(Modal::Gpu { scroll, max_scroll, .. }) if scroll == max_scroll)
            );
            keys(&mut app, &[KeyCode::Tab]);
            assert!(matches!(
                &app.modal,
                Some(Modal::Gpu {
                    file: 1,
                    scroll: 0,
                    ..
                })
            ));
            keys(&mut app, &[KeyCode::BackTab]);
        }
        keys(&mut app, &[KeyCode::Esc]);
        assert!(matches!(app.modal, Some(Modal::Actions(7))));
        assert!(app.queue.is_empty());
        keys(&mut app, &[KeyCode::End, KeyCode::Enter]);
        assert!(app.modal.is_none());
    }

    #[test]
    fn gpu_guide_without_ready_files_explains_preparation_and_returns_to_actions() {
        let (_tmp, mut app, _lock) = fixture();
        keys(
            &mut app,
            &[KeyCode::Right, KeyCode::End, KeyCode::Up, KeyCode::Enter],
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("No unpacked files"));
        assert!(screen.contains("Unpack to ready/"));
        keys(&mut app, &[KeyCode::Tab, KeyCode::BackTab, KeyCode::Left]);
        assert!(matches!(app.modal, Some(Modal::Actions(7))));
        assert!(app.queue.is_empty());
    }

    #[test]
    fn app_menu_controls_selection_and_cancellation_without_letter_keys() {
        let (_tmp, mut app, _lock) = fixture();
        keys(
            &mut app,
            &[
                KeyCode::Left,
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Enter,
            ],
        );
        assert_eq!(app.marked.len(), app.catalog.wordlists.len());
        keys(
            &mut app,
            &[KeyCode::Right, KeyCode::Down, KeyCode::Down, KeyCode::Enter],
        );
        assert_eq!(app.queue.len(), app.catalog.wordlists.len());
        keys(
            &mut app,
            &[
                KeyCode::Tab,
                KeyCode::End,
                KeyCode::Up,
                KeyCode::Up,
                KeyCode::Enter,
            ],
        );
        assert!(app.queue.is_empty());
        assert!(!app.quitting);
    }

    #[test]
    fn import_uses_only_the_highlighted_entry_when_multiple_entries_are_marked() {
        let (_tmp, mut app, _lock) = fixture();
        keys(
            &mut app,
            &[KeyCode::Char('a'), KeyCode::Down, KeyCode::Char('i')],
        );
        assert_eq!(app.marked.len(), app.catalog.wordlists.len());
        app.paste("\"C:\\test files\\words.tar.gz\"\r\n");
        keys(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.queue.len(), 1);
        assert_eq!(app.queue[0].entry.id, "rockyou-original");
        assert!(
            matches!(&app.queue[0].action, Action::Import(path) if path == &PathBuf::from("C:\\test files\\words.tar.gz"))
        );
    }

    #[test]
    fn confirmed_deletion_uses_only_the_highlighted_entry_despite_marks() {
        let (_tmp, mut app, _lock) = fixture();
        keys(
            &mut app,
            &[
                KeyCode::Char('a'),
                KeyCode::Down,
                KeyCode::Char('x'),
                KeyCode::Down,
                KeyCode::Down,
                KeyCode::Enter,
                KeyCode::Down,
            ],
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("RockYou - original"));
        keys(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.queue.len(), 1);
        assert_eq!(app.queue[0].entry.id, "rockyou-original");
        assert!(matches!(
            app.queue[0].action,
            Action::Delete(DeleteKind::All)
        ));
    }

    #[test]
    fn deletion_can_be_confirmed_with_arrows_but_never_by_default_or_repeat() {
        let (_tmp, mut app, _lock) = fixture();
        let open = [
            KeyCode::Right,
            KeyCode::End,
            KeyCode::Up,
            KeyCode::Up,
            KeyCode::Enter,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Enter,
        ];
        keys(&mut app, &open);
        assert!(matches!(
            app.modal,
            Some(Modal::Confirm {
                kind: DeleteKind::All,
                accept: false
            })
        ));
        keys(&mut app, &[KeyCode::Enter]);
        assert!(app.queue.is_empty());
        keys(&mut app, &open);
        keys(&mut app, &[KeyCode::Down]);
        app.key(KeyEvent::new_with_kind(
            KeyCode::Enter,
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ))
        .unwrap();
        assert!(app.queue.is_empty());
        keys(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.queue.len(), 1);
        assert!(matches!(
            app.queue[0].action,
            Action::Delete(DeleteKind::All)
        ));
    }

    #[test]
    fn pending_jobs_require_an_explicit_arrow_quit_choice() {
        let (_tmp, mut app, _lock) = fixture();
        keys(&mut app, &[KeyCode::Right, KeyCode::Enter]);
        assert_eq!(app.queue.len(), 1);
        keys(
            &mut app,
            &[KeyCode::Left, KeyCode::End, KeyCode::Enter, KeyCode::Enter],
        );
        assert!(!app.quitting);
        assert_eq!(app.queue.len(), 1);
        keys(
            &mut app,
            &[
                KeyCode::Left,
                KeyCode::End,
                KeyCode::Enter,
                KeyCode::Down,
                KeyCode::Enter,
            ],
        );
        assert!(app.quitting);
        assert!(app.queue.is_empty());
    }

    #[test]
    fn left_back_and_idle_quit_work_without_shortcuts() {
        let (_tmp, mut app, _lock) = fixture();
        keys(
            &mut app,
            &[
                KeyCode::Right,
                KeyCode::End,
                KeyCode::Up,
                KeyCode::Up,
                KeyCode::Enter,
                KeyCode::Left,
            ],
        );
        assert!(matches!(app.modal, Some(Modal::Actions(6))));
        keys(&mut app, &[KeyCode::Left]);
        assert!(app.modal.is_none());
        keys(&mut app, &[KeyCode::Left, KeyCode::End, KeyCode::Enter]);
        assert!(app.quitting);
    }

    #[test]
    fn menus_and_confirmation_choices_are_visible_at_minimum_size() {
        let (_tmp, mut app, _lock) = fixture();
        for (modal, expected) in [
            (Modal::Main(8), "Quit"),
            (Modal::Actions(8), "Back to wordlists"),
            (Modal::Actions(7), "Use with wifi-gpu..."),
            (Modal::Delete(3), "Back to actions"),
            (
                Modal::Confirm {
                    kind: DeleteKind::All,
                    accept: false,
                },
                "Keep files",
            ),
            (
                Modal::Confirm {
                    kind: DeleteKind::Ready,
                    accept: true,
                },
                "Delete selected local files",
            ),
            (Modal::Quit { accept: false }, "Keep working"),
            (Modal::Quit { accept: true }, "Cancel jobs and quit"),
        ] {
            app.modal = Some(modal);
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 20)).unwrap();
            terminal.draw(|frame| app.render(frame)).unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains(expected), "Missing {expected}: {text}");
        }
    }

    fn render_small(app: &mut App) {
        let backend = ratatui::backend::TestBackend::new(50, 12);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
    }

    #[test]
    fn hidden_confirmation_cannot_delete_after_terminal_shrinks() {
        let (_tmp, mut app, _lock) = fixture();
        app.modal = Some(Modal::Confirm {
            kind: DeleteKind::All,
            accept: true,
        });
        render_small(&mut app);
        keys(&mut app, &[KeyCode::Enter, KeyCode::Char('y')]);
        assert!(app.queue.is_empty());
    }

    #[test]
    fn small_terminal_can_cancel_jobs_and_quit_without_hidden_menus() {
        let (_tmp, mut app, _lock) = fixture();
        app.enqueue(Action::Verify);
        app.modal = Some(Modal::Search);
        render_small(&mut app);
        keys(&mut app, &[KeyCode::Char('c')]);
        assert!(app.queue.is_empty());
        keys(&mut app, &[KeyCode::Char('q')]);
        assert!(app.quitting);
    }

    #[test]
    fn small_terminal_ctrl_c_quits_with_pending_jobs() {
        let (_tmp, mut app, _lock) = fixture();
        app.enqueue(Action::Verify);
        render_small(&mut app);
        app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
            .unwrap();
        assert!(app.quitting);
        assert!(app.queue.is_empty());
    }

    #[test]
    fn menu_navigation_resumes_after_enlarging_the_terminal() {
        let (_tmp, mut app, _lock) = fixture();
        app.modal = Some(Modal::Actions(2));
        render_small(&mut app);
        keys(&mut app, &[KeyCode::Enter]);
        assert!(app.queue.is_empty());
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        keys(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.queue.len(), 1);
        assert!(matches!(app.queue[0].action, Action::Verify));
    }
}

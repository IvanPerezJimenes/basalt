use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::config::{self, Config, ConnectionCfg};
use crate::db::{ColumnInfo, Db, QueryResult, Schema, TableInfo};
use crate::docker::{self, DockerDb};
use crate::editor::Editor;
use crate::sql;
use crate::store::{HistoryEntry, Store};
use crate::util::error_text;

#[derive(Clone)]
pub struct Active {
    pub name: String,
    pub url: String,
    pub engine: String,
    pub docker: bool,
    pub db: Db,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Connections,
    Workspace,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConnFocus {
    Saved,
    Docker,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WsFocus {
    Tables,
    Editor,
    Results,
    History,
}

pub enum SchemaView {
    Idle,
    Loading,
    Ready(Schema),
    Error(String),
}

pub struct Completion {
    pub items: Vec<String>,
    pub idx: usize,
    pub start: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Current,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PathAction {
    Open,
    Save,
}

pub struct PathState {
    pub title: String,
    pub value: String,
    pub action: PathAction,
}

pub enum DockerView {
    Idle,
    Loading,
    Ready(Vec<DockerDb>),
    Error(String),
}

pub struct FormState {
    pub fields: [String; 3],
    pub focus: usize,
    pub editing: Option<usize>,
}

impl FormState {
    pub fn new() -> Self {
        Self {
            fields: Default::default(),
            focus: 0,
            editing: None,
        }
    }

    pub fn from_cfg(cfg: &ConnectionCfg, idx: usize) -> Self {
        Self {
            fields: [
                cfg.name.clone(),
                cfg.url.clone(),
                cfg.password_env.clone().unwrap_or_default(),
            ],
            focus: 0,
            editing: Some(idx),
        }
    }

    pub const LABELS: [&'static str; 3] = ["Nombre", "URL", "Password env (opcional)"];
}

pub enum Modal {
    None,
    Form(FormState),
    Path(PathState),
    Confirm {
        sql: String,
        reason: String,
        all: bool,
    },
    Help,
}

pub struct ResultView {
    pub columns: Vec<String>,
    pub widths: Vec<usize>,
    pub cells: Vec<Vec<String>>,
    pub numeric: Vec<bool>,
    pub truncated: bool,
    pub elapsed_ms: u128,
    pub affected: Option<u64>,
}

impl ResultView {
    fn build(res: &QueryResult) -> Self {
        let mut widths: Vec<usize> = res
            .columns
            .iter()
            .map(|c| sanitize(c).chars().count())
            .collect();
        let mut cells = Vec::with_capacity(res.rows.len());
        let mut numeric = vec![true; res.columns.len()];
        for row in &res.rows {
            let mut row_cells = Vec::with_capacity(row.len());
            for (i, value) in row.iter().enumerate() {
                let text = sanitize(&value.display());
                if i < widths.len() {
                    widths[i] = widths[i].max(text.chars().count());
                    if !value.is_numeric() {
                        numeric[i] = false;
                    }
                }
                row_cells.push(text);
            }
            cells.push(row_cells);
        }
        let widths = widths.into_iter().map(|w| w.clamp(3, 56)).collect();
        Self {
            columns: res.columns.clone(),
            widths,
            cells,
            numeric,
            truncated: res.truncated,
            elapsed_ms: res.elapsed.as_millis(),
            affected: res.affected,
        }
    }
}

fn sanitize(s: &str) -> String {
    s.replace('\n', "\\n").replace('\r', "").replace('\t', "    ")
}

pub struct Running {
    pub handle: JoinHandle<()>,
    pub started: Instant,
}

pub enum Msg {
    Connected(Result<Active, String>),
    QueryDone {
        conn: String,
        sql: String,
        result: Result<QueryResult, String>,
        elapsed: Duration,
    },
    Docker(Result<Vec<DockerDb>, String>),
    History(Result<Vec<HistoryEntry>, String>),
    Schema(Result<Schema, String>),
    ScriptDone {
        conn: String,
        sql: String,
        outcome: Result<(QueryResult, usize), (String, usize)>,
        elapsed: Duration,
    },
}

pub enum AppEvent {
    Key(KeyEvent),
    Paste(String),
    Resize,
}

pub struct App {
    pub screen: Screen,
    pub conn_focus: ConnFocus,
    pub ws_focus: WsFocus,
    pub config: Config,
    pub saved_idx: usize,
    pub docker_idx: usize,
    pub docker: DockerView,
    pub active: Option<Active>,
    pub connecting: Option<String>,
    pub editor: Editor,
    pub result: Option<ResultView>,
    pub history: Vec<HistoryEntry>,
    pub history_idx: usize,
    pub schema: SchemaView,
    pub table_idx: usize,
    pub completion: Option<Completion>,
    pub completion_pool: Vec<String>,
    pub current_file: Option<PathBuf>,
    pub modal: Modal,
    pub running: Option<Running>,
    pub last_error: Option<String>,
    pub toast: Option<(String, Instant)>,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub results_height: usize,
    pub ticks: u64,
    pub quit: bool,
    store: Store,
    tx: UnboundedSender<Msg>,
}

impl App {
    pub fn new(
        config: Config,
        store: Store,
        tx: UnboundedSender<Msg>,
        opened: Option<(PathBuf, String)>,
        auto_connect: Option<(String, String)>,
    ) -> Self {
        let mut app = Self {
            screen: Screen::Connections,
            conn_focus: ConnFocus::Saved,
            ws_focus: WsFocus::Editor,
            config,
            saved_idx: 0,
            docker_idx: 0,
            docker: DockerView::Idle,
            active: None,
            connecting: None,
            editor: Editor::new(),
            result: None,
            history: Vec::new(),
            history_idx: 0,
            schema: SchemaView::Idle,
            table_idx: 0,
            completion: None,
            completion_pool: SQL_KEYWORDS.iter().map(|s| s.to_string()).collect(),
            current_file: None,
            modal: Modal::None,
            running: None,
            last_error: None,
            toast: None,
            scroll_y: 0,
            scroll_x: 0,
            results_height: 10,
            ticks: 0,
            quit: false,
            store,
            tx,
        };
        app.refresh_docker();
        app.reload_history();
        if let Some(name) = app.config.last_connection.clone() {
            if let Some(idx) = app.config.connections.iter().position(|c| c.name == name) {
                app.saved_idx = idx;
            }
        }
        if let Some((path, text)) = opened {
            app.editor.set_text(&text);
            app.current_file = Some(path.clone());
            app.toast(format!("archivo cargado: {}", display_path(&path)));
        }
        if let Some((name, url)) = auto_connect {
            app.begin_connect(name, url, false, String::new());
        } else if app.current_file.is_some() {
            app.ws_focus = WsFocus::Editor;
            // Al abrir un archivo, conecta directamente a la última conexión
            // para poder ejecutarlo sin pasos extra.
            if let Some(name) = app.config.last_connection.clone() {
                if let Some(conn) = app.config.find(&name) {
                    let url = config::resolve_url(conn);
                    app.begin_connect(name, url, false, String::new());
                }
            }
        }
        app
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    pub fn refresh_docker(&mut self) {
        if matches!(self.docker, DockerView::Loading) {
            return;
        }
        self.docker = DockerView::Loading;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = match tokio::task::spawn_blocking(docker::detect).await {
                Ok(r) => r,
                Err(err) => Err(format!("tarea de detección falló: {err}")),
            };
            let _ = tx.send(Msg::Docker(res));
        });
    }

    pub fn reload_history(&self) {
        let store = self.store.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = store.recent(100).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::History(res));
        });
    }

    fn save_history(&self, conn: &str, sql: &str, elapsed_ms: i64, rows: i64, ok: bool) {
        let store = self.store.clone();
        let tx = self.tx.clone();
        let conn = conn.to_string();
        let sql = sql.to_string();
        tokio::spawn(async move {
            let _ = store.add(&conn, &sql, elapsed_ms, rows, ok).await;
            match store.recent(100).await {
                Ok(list) => {
                    let _ = tx.send(Msg::History(Ok(list)));
                }
                Err(err) => {
                    let _ = tx.send(Msg::History(Err(error_text(&err))));
                }
            }
        });
    }

    pub fn on_event(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Key(key) => self.on_key(key),
            AppEvent::Paste(text) => match &mut self.modal {
                Modal::Form(form) => form.fields[form.focus].push_str(&text),
                Modal::None => {
                    if self.screen == Screen::Workspace && self.ws_focus == WsFocus::Editor {
                        self.editor.insert_str(&text);
                    }
                }
                _ => {}
            },
            AppEvent::Resize => {}
        }
    }

    pub fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Connected(Ok(active)) => {
                self.connecting = None;
                self.config.last_connection = Some(active.name.clone());
                let _ = self.config.save();
                self.toast(format!("conectado a {} ({})", active.name, active.engine));
                self.active = Some(active);
                self.screen = Screen::Workspace;
                self.ws_focus = WsFocus::Editor;
                self.last_error = None;
                self.scroll_y = 0;
                self.scroll_x = 0;
                self.reload_history();
                self.load_schema();
            }
            Msg::Connected(Err(err)) => {
                self.connecting = None;
                self.last_error = Some(err.clone());
                self.toast(format!("no se pudo conectar: {err}"));
            }
            Msg::QueryDone {
                conn,
                sql,
                result,
                elapsed,
            } => {
                self.running = None;
                match result {
                    Ok(res) => {
                        let rows = res.rows.len() as i64;
                        let elapsed_ms = res.elapsed.as_millis() as i64;
                        self.result = Some(ResultView::build(&res));
                        self.scroll_y = 0;
                        self.scroll_x = 0;
                        self.last_error = None;
                        if res.columns.is_empty() {
                            let affected = res.affected.unwrap_or(0);
                            self.toast(format!(
                                "consulta ejecutada · {affected} {} afectadas",
                                if affected == 1 { "fila" } else { "filas" }
                            ));
                        } else {
                            self.toast(format!(
                                "{} {} · {} ms",
                                rows,
                                if rows == 1 { "fila" } else { "filas" },
                                res.elapsed.as_millis()
                            ));
                        }
                        self.save_history(&conn, &sql, elapsed_ms, rows, true);
                    }
                    Err(err) => {
                        self.result = None;
                        self.last_error = Some(err.clone());
                        self.save_history(
                            &conn,
                            &sql,
                            elapsed.as_millis() as i64,
                            0,
                            false,
                        );
                    }
                }
            }
            Msg::Docker(Ok(list)) => {
                if self.docker_idx >= list.len() {
                    self.docker_idx = 0;
                }
                self.docker = DockerView::Ready(list);
            }
            Msg::Docker(Err(err)) => {
                self.docker = DockerView::Error(err);
            }
            Msg::History(Ok(list)) => {
                if self.history_idx >= list.len() {
                    self.history_idx = 0;
                }
                self.history = list;
            }
            Msg::History(Err(err)) => {
                self.toast(format!("historial: {err}"));
            }
            Msg::Schema(Ok(schema)) => {
                if self.table_idx >= schema.tables.len() {
                    self.table_idx = 0;
                }
                self.completion_pool = build_completion_pool(&schema);
                self.schema = SchemaView::Ready(schema);
            }
            Msg::Schema(Err(err)) => {
                self.schema = SchemaView::Error(err.clone());
                self.toast(format!("no se pudo leer el esquema: {err}"));
            }
            Msg::ScriptDone {
                conn,
                sql,
                outcome,
                elapsed,
            } => {
                self.running = None;
                match outcome {
                    Ok((res, executed)) => {
                        let rows = res.rows.len() as i64;
                        let elapsed_ms = res.elapsed.as_millis() as i64;
                        self.result = Some(ResultView::build(&res));
                        self.scroll_y = 0;
                        self.scroll_x = 0;
                        self.last_error = None;
                        self.toast(format!(
                            "{executed} {} ejecutada{} · {} ms",
                            if executed == 1 { "sentencia" } else { "sentencias" },
                            if executed == 1 { "" } else { "s" },
                            res.elapsed.as_millis()
                        ));
                        self.save_history(&conn, &sql, elapsed_ms, rows, true);
                    }
                    Err((err, done)) => {
                        self.last_error = Some(format!("sentencia {done}: {err}"));
                        self.save_history(&conn, &sql, elapsed.as_millis() as i64, 0, false);
                    }
                }
            }
        }
    }

    pub fn load_schema(&mut self) {
        let Some(active) = self.active.clone() else {
            return;
        };
        self.schema = SchemaView::Loading;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res = active
                .db
                .introspect()
                .await
                .map_err(|err| error_text(&err));
            let _ = tx.send(Msg::Schema(res));
        });
    }

    fn selected_table(&self) -> Option<&TableInfo> {
        match &self.schema {
            SchemaView::Ready(schema) => schema.tables.get(self.table_idx),
            _ => None,
        }
    }

    pub fn selected_columns(&self) -> Vec<ColumnInfo> {
        let Some(table) = self.selected_table() else {
            return Vec::new();
        };
        match &self.schema {
            SchemaView::Ready(schema) => schema.columns_of(&table.key()).cloned().collect(),
            _ => Vec::new(),
        }
    }

    fn preview_table(&mut self) {
        if self.running.is_some() {
            self.toast("espera a que termine la consulta en curso");
            return;
        }
        let Some(active) = self.active.clone() else {
            self.toast("no hay conexión activa");
            return;
        };
        let Some(table) = self.selected_table().cloned() else {
            self.toast("no hay ninguna tabla seleccionada");
            return;
        };
        let sql = active.db.preview_sql(&table, self.config.max_rows);
        self.start_query(sql);
        self.ws_focus = WsFocus::Results;
        self.toast(format!("mostrando «{}»", table.label()));
    }

    fn insert_table_name(&mut self) {
        let Some(table) = self.selected_table().cloned() else {
            return;
        };
        let Some(active) = &self.active else {
            return;
        };
        let name = active.db.qualified(&table);
        self.editor.insert_str(&name);
        self.ws_focus = WsFocus::Editor;
        self.update_completion(false);
    }

    fn update_completion(&mut self, force: bool) {
        let (start, prefix) = self.editor.word_prefix();
        if prefix.is_empty() || (prefix.chars().count() < 2 && !force) {
            self.completion = None;
            return;
        }
        let needle = prefix.to_lowercase();
        let mut items: Vec<String> = Vec::new();
        for candidate in &self.completion_pool {
            if candidate.to_lowercase().starts_with(&needle)
                && !candidate.eq_ignore_ascii_case(&prefix)
                && !items.iter().any(|i| i.eq_ignore_ascii_case(candidate))
            {
                items.push(candidate.clone());
                if items.len() >= 10 {
                    break;
                }
            }
        }
        if items.is_empty() {
            self.completion = None;
        } else {
            self.completion = Some(Completion { items, idx: 0, start });
        }
    }

    fn accept_completion(&mut self, idx: usize) -> bool {
        let Some(completion) = self.completion.take() else {
            return false;
        };
        let Some(item) = completion.items.get(idx).cloned() else {
            return false;
        };
        self.editor.replace_from(completion.start, &item);
        true
    }

    pub fn wants_cursor(&self) -> bool {
        matches!(self.modal, Modal::Form(_) | Modal::Path(_))
            || (self.screen == Screen::Workspace && self.ws_focus == WsFocus::Editor)
    }

    pub fn terminal_title(&self) -> String {
        let mut parts = vec!["Basalt".to_string()];
        if let Some(path) = &self.current_file {
            if let Some(name) = path.file_name() {
                parts.push(name.to_string_lossy().to_string());
            }
        }
        if let Some(active) = &self.active {
            parts.push(active.name.clone());
        }
        parts.join(" — ")
    }

    pub fn on_tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        if let Some((_, when)) = &self.toast {
            if when.elapsed() > Duration::from_secs(5) {
                self.toast = None;
            }
        }
    }

    fn form_active(&self) -> bool {
        matches!(self.modal, Modal::Form(_))
    }

    fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }

        match self.modal {
            Modal::Help => {
                self.modal = Modal::None;
                return;
            }
            Modal::Confirm { .. } => {
                match key.code {
                    KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                        if let Modal::Confirm { sql, all, .. } =
                            std::mem::replace(&mut self.modal, Modal::None)
                        {
                            if all {
                                let statements: Vec<String> = sql::split_statements(&sql)
                                    .into_iter()
                                    .map(|s| s.text)
                                    .collect();
                                self.start_script(sql, statements);
                            } else {
                                self.start_query(sql);
                            }
                        }
                    }
                    KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                        self.modal = Modal::None;
                        self.toast("consulta cancelada");
                    }
                    _ => {}
                }
                return;
            }
            Modal::Path(_) => {
                self.on_path_key(key);
                return;
            }
            Modal::Form(_) => {
                self.on_form_key(key, ctrl);
                return;
            }
            Modal::None => {}
        }

        if key.code == KeyCode::F(1) || (key.code == KeyCode::Char('?') && !self.text_input_active())
        {
            self.modal = Modal::Help;
            return;
        }

        if ctrl && key.code == KeyCode::Char('s') {
            self.save_file();
            return;
        }
        if key.code == KeyCode::F(4) {
            self.open_file_prompt();
            return;
        }

        match self.screen {
            Screen::Connections => self.on_connections_key(key, ctrl),
            Screen::Workspace => self.on_workspace_key(key, ctrl, alt),
        }
    }

    fn text_input_active(&self) -> bool {
        self.screen == Screen::Workspace
            && self.ws_focus == WsFocus::Editor
            && !self.form_active()
    }

    fn on_form_key(&mut self, key: KeyEvent, ctrl: bool) {
        let form = match &mut self.modal {
            Modal::Form(form) => form,
            _ => return,
        };
        let n = form.fields.len();
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
            }
            KeyCode::Enter => {
                let form = match std::mem::replace(&mut self.modal, Modal::None) {
                    Modal::Form(f) => f,
                    _ => unreachable!(),
                };
                self.submit_form(form);
            }
            KeyCode::Tab => form.focus = (form.focus + 1) % n,
            KeyCode::BackTab => form.focus = (form.focus + n - 1) % n,
            KeyCode::Down => form.focus = (form.focus + 1) % n,
            KeyCode::Up => form.focus = (form.focus + n - 1) % n,
            KeyCode::Backspace => {
                form.fields[form.focus].pop();
            }
            KeyCode::Char(c) if !ctrl => {
                form.fields[form.focus].push(c);
            }
            _ => {}
        }
    }

    fn submit_form(&mut self, form: FormState) {
        let name = form.fields[0].trim().to_string();
        let url = form.fields[1].trim().to_string();
        let env = form.fields[2].trim().to_string();

        if name.is_empty() {
            self.toast("el nombre es obligatorio");
            self.modal = Modal::Form(form);
            return;
        }
        if url.is_empty() {
            self.toast("la URL es obligatoria (ej. postgres://user@host:5432/db)");
            self.modal = Modal::Form(form);
            return;
        }
        if !url.contains(':') {
            self.toast("la URL debe incluir un esquema: sqlite:, postgres: o mysql:");
            self.modal = Modal::Form(form);
            return;
        }

        let cfg = ConnectionCfg {
            name,
            url,
            password_env: if env.is_empty() { None } else { Some(env) },
        };

        if let Some(idx) = form.editing {
            if let Some(existing) = self.config.connections.get(idx) {
                if existing.name != cfg.name {
                    let old = existing.name.clone();
                    self.config.remove(&old);
                }
            }
        }
        self.config.upsert(cfg.clone());
        match self.config.save() {
            Ok(()) => self.toast(format!("conexión «{}» guardada", cfg.name)),
            Err(err) => self.toast(format!("no se pudo guardar: {}", error_text(&err))),
        }
        if let Some(idx) = self
            .config
            .connections
            .iter()
            .position(|c| c.name == cfg.name)
        {
            self.saved_idx = idx;
        }
    }

    fn on_connections_key(&mut self, key: KeyEvent, ctrl: bool) {
        if ctrl {
            return;
        }
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.conn_focus = match self.conn_focus {
                    ConnFocus::Saved => ConnFocus::Docker,
                    ConnFocus::Docker => ConnFocus::Saved,
                };
            }
            KeyCode::Down | KeyCode::Char('j') => match self.conn_focus {
                ConnFocus::Saved => {
                    if !self.config.connections.is_empty() {
                        self.saved_idx =
                            (self.saved_idx + 1).min(self.config.connections.len() - 1);
                    }
                }
                ConnFocus::Docker => {
                    if let DockerView::Ready(list) = &self.docker {
                        if !list.is_empty() {
                            self.docker_idx = (self.docker_idx + 1).min(list.len() - 1);
                        }
                    }
                }
            },
            KeyCode::Up | KeyCode::Char('k') => match self.conn_focus {
                ConnFocus::Saved => {
                    self.saved_idx = self.saved_idx.saturating_sub(1);
                }
                ConnFocus::Docker => {
                    self.docker_idx = self.docker_idx.saturating_sub(1);
                }
            },
            KeyCode::Enter => match self.conn_focus {
                ConnFocus::Saved => self.connect_saved(),
                ConnFocus::Docker => self.connect_docker(),
            },
            KeyCode::Char('a') => {
                self.modal = Modal::Form(FormState::new());
            }
            KeyCode::Char('e') => {
                if let Some(cfg) = self.config.connections.get(self.saved_idx) {
                    self.modal = Modal::Form(FormState::from_cfg(cfg, self.saved_idx));
                }
            }
            KeyCode::Char('d') => self.delete_saved(),
            KeyCode::Char('s') => self.save_docker_connection(),
            KeyCode::Char('r') => self.refresh_docker(),
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn on_workspace_key(&mut self, key: KeyEvent, ctrl: bool, alt: bool) {
        // The completion popup takes over navigation keys while it is open.
        if self.completion.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.completion = None;
                    return;
                }
                KeyCode::Up => {
                    if let Some(c) = &mut self.completion {
                        c.idx = c.idx.saturating_sub(1);
                    }
                    return;
                }
                KeyCode::Down => {
                    if let Some(c) = &mut self.completion {
                        c.idx = (c.idx + 1).min(c.items.len() - 1);
                    }
                    return;
                }
                KeyCode::Tab | KeyCode::Enter => {
                    if let Some(c) = &self.completion {
                        let idx = c.idx;
                        if self.accept_completion(idx) {
                            return;
                        }
                    }
                    return;
                }
                _ => {
                    self.completion = None;
                }
            }
        }

        if key.code == KeyCode::Esc {
            if let Some(running) = self.running.take() {
                running.handle.abort();
                self.toast("consulta cancelada");
            } else {
                self.screen = Screen::Connections;
                self.conn_focus = ConnFocus::Saved;
                self.completion = None;
                self.schema = SchemaView::Idle;
                self.refresh_docker();
            }
            return;
        }

        if key.code == KeyCode::F(5) {
            self.request_run(RunMode::Current);
            return;
        }
        if (key.code == KeyCode::Enter && alt)
            || (ctrl && key.code == KeyCode::Char('r'))
            || (ctrl && key.code == KeyCode::Enter)
        {
            self.request_run(RunMode::All);
            return;
        }

        if ctrl && key.code == KeyCode::Char('o') || key.code == KeyCode::F(2) {
            self.screen = Screen::Connections;
            self.conn_focus = ConnFocus::Saved;
            self.completion = None;
            self.schema = SchemaView::Idle;
            self.refresh_docker();
            return;
        }

        let history_toggle = (ctrl && key.code == KeyCode::Char('h')) || key.code == KeyCode::F(3);
        if history_toggle {
            if self.ws_focus == WsFocus::History {
                self.ws_focus = WsFocus::Editor;
            } else {
                self.ws_focus = WsFocus::History;
            }
            return;
        }

        if key.code == KeyCode::Tab || key.code == KeyCode::BackTab {
            let back = key.code == KeyCode::BackTab
                || key.modifiers.contains(KeyModifiers::SHIFT);
            self.ws_focus = if back {
                match self.ws_focus {
                    WsFocus::Tables => WsFocus::History,
                    WsFocus::Editor => WsFocus::Tables,
                    WsFocus::Results => WsFocus::Editor,
                    WsFocus::History => WsFocus::Results,
                }
            } else {
                match self.ws_focus {
                    WsFocus::Tables => WsFocus::Editor,
                    WsFocus::Editor => WsFocus::Results,
                    WsFocus::Results => WsFocus::History,
                    WsFocus::History => WsFocus::Tables,
                }
            };
            return;
        }

        match self.ws_focus {
            WsFocus::Tables => self.on_tables_key(key),
            WsFocus::Editor => self.on_editor_key(key, ctrl),
            WsFocus::Results => self.on_results_key(key),
            WsFocus::History => self.on_history_key(key),
        }
    }

    fn on_tables_key(&mut self, key: KeyEvent) {
        let max = match &self.schema {
            SchemaView::Ready(schema) => schema.tables.len().saturating_sub(1),
            _ => 0,
        };
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.table_idx = (self.table_idx + 1).min(max);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.table_idx = self.table_idx.saturating_sub(1);
            }
            KeyCode::PageDown => self.table_idx = (self.table_idx + 10).min(max),
            KeyCode::PageUp => self.table_idx = self.table_idx.saturating_sub(10),
            KeyCode::Home => self.table_idx = 0,
            KeyCode::End => self.table_idx = max,
            KeyCode::Enter => self.preview_table(),
            KeyCode::Char('i') => self.insert_table_name(),
            KeyCode::Char('r') => {
                self.load_schema();
                self.toast("actualizando esquema…");
            }
            _ => {}
        }
    }

    fn on_editor_key(&mut self, key: KeyEvent, ctrl: bool) {
        if ctrl {
            match key.code {
                KeyCode::Left => self.editor.word_left(),
                KeyCode::Right => self.editor.word_right(),
                KeyCode::Home => self.editor.home(),
                KeyCode::End => self.editor.end(),
                KeyCode::Char('l') => self.editor.set_text(""),
                KeyCode::Char(' ') => {
                    self.update_completion(true);
                    return;
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char(c) => {
                self.editor.insert_char(c);
                self.update_completion(false);
            }
            KeyCode::Enter => self.editor.newline(),
            KeyCode::Tab => self.editor.insert_str("  "),
            KeyCode::Backspace => {
                self.editor.backspace();
                self.update_completion(false);
            }
            KeyCode::Delete => {
                self.editor.delete();
                self.update_completion(false);
            }
            KeyCode::Left => self.editor.move_left(),
            KeyCode::Right => self.editor.move_right(),
            KeyCode::Up => self.editor.move_up(),
            KeyCode::Down => self.editor.move_down(),
            KeyCode::Home => self.editor.home(),
            KeyCode::End => self.editor.end(),
            KeyCode::PageUp => {
                for _ in 0..10 {
                    self.editor.move_up();
                }
            }
            KeyCode::PageDown => {
                for _ in 0..10 {
                    self.editor.move_down();
                }
            }
            _ => {}
        }
    }

    fn on_results_key(&mut self, key: KeyEvent) {
        let max_y = self
            .result
            .as_ref()
            .map(|r| r.cells.len().saturating_sub(1))
            .unwrap_or(0);
        let page = self.results_height.saturating_sub(1).max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_y = (self.scroll_y + 1).min(max_y);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_y = self.scroll_y.saturating_sub(1);
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.scroll_y = (self.scroll_y + page).min(max_y);
            }
            KeyCode::PageUp => {
                self.scroll_y = self.scroll_y.saturating_sub(page);
            }
            KeyCode::Home => self.scroll_y = 0,
            KeyCode::End => self.scroll_y = max_y,
            KeyCode::Right | KeyCode::Char('l') => self.scroll_x += 4,
            KeyCode::Left | KeyCode::Char('h') => {
                self.scroll_x = self.scroll_x.saturating_sub(4)
            }
            _ => {}
        }
    }

    fn on_history_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.history.is_empty() {
                    self.history_idx = (self.history_idx + 1).min(self.history.len() - 1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history_idx = self.history_idx.saturating_sub(1);
            }
            KeyCode::Enter => {
                if let Some(entry) = self.history.get(self.history_idx).cloned() {
                    self.editor.set_text(&entry.sql);
                    self.ws_focus = WsFocus::Editor;
                }
            }
            _ => {}
        }
    }

    fn delete_saved(&mut self) {
        if let Some(cfg) = self.config.connections.get(self.saved_idx).cloned() {
            self.config.remove(&cfg.name);
            match self.config.save() {
                Ok(()) => self.toast(format!("conexión «{}» eliminada", cfg.name)),
                Err(err) => self.toast(format!("no se pudo guardar: {}", error_text(&err))),
            }
            if self.saved_idx > 0 && self.saved_idx >= self.config.connections.len() {
                self.saved_idx = self.config.connections.len().saturating_sub(1);
            }
        } else {
            self.toast("no hay ninguna conexión seleccionada");
        }
    }

    fn save_docker_connection(&mut self) {
        let item = match &self.docker {
            DockerView::Ready(list) => list.get(self.docker_idx).cloned(),
            _ => None,
        };
        let Some(item) = item else {
            self.toast("no hay ningún contenedor seleccionado");
            return;
        };
        let Some(url) = item.url else {
            self.toast(format!("«{}» no tiene URL conectable", item.container));
            return;
        };
        let base = item.container.clone();
        let name = if self
            .config
            .find(&base)
            .map(|c| c.url == url)
            .unwrap_or(false)
        {
            self.toast(format!("«{base}» ya está guardada"));
            return;
        } else if self.config.find(&base).is_some() {
            let mut candidate = format!("{base} (docker)");
            let mut n = 2;
            while self.config.find(&candidate).is_some() {
                candidate = format!("{base} (docker {n})");
                n += 1;
            }
            candidate
        } else {
            base
        };
        let cfg = ConnectionCfg {
            name: name.clone(),
            url,
            password_env: None,
        };
        self.config.upsert(cfg.clone());
        match self.config.save() {
            Ok(()) => {
                if let Some(idx) = self.config.connections.iter().position(|c| c.name == name) {
                    self.saved_idx = idx;
                }
                self.toast(format!(
                    "conexión «{}» guardada (credenciales detectadas incluidas)",
                    cfg.name
                ))
            }
            Err(err) => self.toast(format!("no se pudo guardar: {}", error_text(&err))),
        }
    }

    fn connect_saved(&mut self) {
        let Some(cfg) = self.config.connections.get(self.saved_idx).cloned() else {
            self.toast("no hay ninguna conexión guardada");
            return;
        };
        let url = config::resolve_url(&cfg);
        self.begin_connect(cfg.name, url, false, String::new());
    }

    fn connect_docker(&mut self) {
        let item = match &self.docker {
            DockerView::Ready(list) => list.get(self.docker_idx).cloned(),
            DockerView::Loading => {
                self.toast("detectando contenedores…");
                return;
            }
            DockerView::Error(err) => {
                self.toast(err.clone());
                return;
            }
            DockerView::Idle => {
                self.refresh_docker();
                return;
            }
        };
        let Some(item) = item else {
            self.toast("no hay ningún contenedor seleccionado");
            return;
        };
        let Some(url) = item.url.clone() else {
            self.toast(format!("«{}»: {}", item.container, item.note));
            return;
        };
        self.begin_connect(item.container.clone(), url, true, item.engine.clone());
    }

    fn begin_connect(&mut self, name: String, url: String, docker: bool, engine: String) {
        if self.connecting.is_some() {
            return;
        }
        self.connecting = Some(name.clone());
        self.last_error = None;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            match Db::connect(&url).await {
                Ok(db) => {
                    let active = Active {
                        name,
                        url,
                        engine: if engine.is_empty() {
                            db.engine().to_string()
                        } else {
                            engine
                        },
                        docker,
                        db,
                    };
                    let _ = tx.send(Msg::Connected(Ok(active)));
                }
                Err(err) => {
                    let _ = tx.send(Msg::Connected(Err(error_text(&err))));
                }
            }
        });
    }

    fn request_run(&mut self, mode: RunMode) {
        if self.running.is_some() {
            self.toast("ya hay una consulta en curso (Esc para cancelar)");
            return;
        }
        if self.active.is_none() {
            self.toast("no hay conexión activa");
            return;
        }
        let script = self.editor.text();
        if script.trim().is_empty() {
            self.toast("el editor está vacío");
            return;
        }
        let sql = match mode {
            RunMode::Current => {
                let cursor = self.editor.cursor_byte_offset();
                match sql::statement_at(&script, cursor) {
                    Some(stmt) => stmt,
                    None => {
                        self.toast("no hay ninguna sentencia bajo el cursor");
                        return;
                    }
                }
            }
            RunMode::All => script.clone(),
        };

        if self.config.safe_mode {
            let statements: Vec<String> = if mode == RunMode::All {
                sql::split_statements(&sql)
                    .into_iter()
                    .map(|s| s.text)
                    .collect()
            } else {
                vec![sql.clone()]
            };
            if let Some(reason) = statements.iter().find_map(|s| destructive_statement(s)) {
                self.modal = Modal::Confirm {
                    sql,
                    reason,
                    all: mode == RunMode::All,
                };
                return;
            }
        }

        match mode {
            RunMode::Current => self.start_query(sql),
            RunMode::All => {
                let statements: Vec<String> = sql::split_statements(&sql)
                    .into_iter()
                    .map(|s| s.text)
                    .collect();
                if statements.is_empty() {
                    self.toast("no hay sentencias que ejecutar");
                    return;
                }
                self.start_script(sql, statements);
            }
        }
    }

    fn start_query(&mut self, sql: String) {
        let Some(active) = self.active.clone() else {
            self.toast("no hay conexión activa");
            return;
        };
        let tx = self.tx.clone();
        let max_rows = self.config.max_rows;
        let conn = active.name.clone();
        let sql_for_task = sql;
        let started = Instant::now();
        let handle = tokio::spawn(async move {
            let result = active
                .db
                .run(&sql_for_task, max_rows)
                .await
                .map_err(|err| error_text(&err));
            let _ = tx.send(Msg::QueryDone {
                conn,
                sql: sql_for_task,
                result,
                elapsed: started.elapsed(),
            });
        });
        self.running = Some(Running { handle, started });
        self.last_error = None;
    }

    fn start_script(&mut self, script: String, statements: Vec<String>) {
        let Some(active) = self.active.clone() else {
            self.toast("no hay conexión activa");
            return;
        };
        let tx = self.tx.clone();
        let max_rows = self.config.max_rows;
        let conn = active.name.clone();
        let started = Instant::now();
        let handle = tokio::spawn(async move {
            let mut last: Option<QueryResult> = None;
            let mut done = 0usize;
            for stmt in statements {
                match active.db.run(&stmt, max_rows).await {
                    Ok(res) => {
                        last = Some(res);
                        done += 1;
                    }
                    Err(err) => {
                        let _ = tx.send(Msg::ScriptDone {
                            conn,
                            sql: script,
                            outcome: Err((error_text(&err), done + 1)),
                            elapsed: started.elapsed(),
                        });
                        return;
                    }
                }
            }
            if let Some(res) = last {
                let _ = tx.send(Msg::ScriptDone {
                    conn,
                    sql: script,
                    outcome: Ok((res, done)),
                    elapsed: started.elapsed(),
                });
            }
        });
        self.running = Some(Running { handle, started });
        self.last_error = None;
    }

    fn open_file_prompt(&mut self) {
        if self.running.is_some() {
            self.toast("espera a que termine la consulta en curso");
            return;
        }
        let value = self
            .current_file
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.modal = Modal::Path(PathState {
            title: "Abrir archivo SQL".to_string(),
            value,
            action: PathAction::Open,
        });
    }

    fn save_file(&mut self) {
        if let Some(path) = self.current_file.clone() {
            self.write_file(path);
            return;
        }
        self.modal = Modal::Path(PathState {
            title: "Guardar archivo SQL como".to_string(),
            value: "consulta.sql".to_string(),
            action: PathAction::Save,
        });
    }

    fn on_path_key(&mut self, key: KeyEvent) {
        if !matches!(self.modal, Modal::Path(_)) {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U'))
        {
            if let Modal::Path(state) = &mut self.modal {
                state.value.clear();
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.modal = Modal::None,
            KeyCode::Enter => {
                let Modal::Path(state) = std::mem::replace(&mut self.modal, Modal::None) else {
                    return;
                };
                let value = state.value.trim();
                if value.is_empty() {
                    self.toast("escribe una ruta de archivo");
                    return;
                }
                let path = expand_path(value);
                match state.action {
                    PathAction::Open => self.open_path(path),
                    PathAction::Save => self.write_file(path),
                }
            }
            KeyCode::Backspace => {
                if let Modal::Path(state) = &mut self.modal {
                    state.value.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Modal::Path(state) = &mut self.modal {
                    state.value.push(c);
                }
            }
            _ => {}
        }
    }

    fn open_path(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                self.editor.set_text(&text);
                self.current_file = Some(path.clone());
                self.completion = None;
                self.ws_focus = WsFocus::Editor;
                self.toast(format!("abierto: {}", display_path(&path)));
            }
            Err(err) => self.toast(format!(
                "no se pudo abrir {}: {err}",
                display_path(&path)
            )),
        }
    }

    fn write_file(&mut self, path: PathBuf) {
        let text = self.editor.text();
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.current_file = Some(path.clone());
                self.toast(format!("guardado: {}", display_path(&path)));
            }
            Err(err) => self.toast(format!(
                "no se pudo guardar {}: {err}",
                display_path(&path)
            )),
        }
    }
}

fn expand_path(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

fn display_path(path: &std::path::Path) -> String {
    if let Ok(home) = std::env::var("HOME") {
        if let Ok(rest) = path.strip_prefix(&home) {
            return format!("~/{}", rest.display());
        }
    }
    path.display().to_string()
}

pub const SQL_KEYWORDS: &[&str] = &[
    "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create",
    "table", "drop", "alter", "join", "left", "right", "inner", "outer", "full", "on", "group",
    "by", "order", "having", "limit", "offset", "as", "and", "or", "not", "null", "is", "in",
    "like", "ilike", "between", "case", "when", "then", "else", "end", "distinct", "union", "all",
    "exists", "returning", "primary", "key", "foreign", "references", "default", "index", "view",
    "with", "desc", "asc", "using", "begin", "commit", "rollback", "explain", "analyze", "vacuum",
    "pragma", "show", "describe", "count", "sum", "avg", "min", "max", "coalesce", "cast",
    "current_date", "current_timestamp", "now", "nullif", "upper", "lower", "length", "substring",
    "round", "true", "false",
];

fn build_completion_pool(schema: &Schema) -> Vec<String> {
    let mut pool: Vec<String> = Vec::new();
    let push = |text: String, pool: &mut Vec<String>| {
        if !text.is_empty() && !pool.iter().any(|p| p.eq_ignore_ascii_case(&text)) {
            pool.push(text);
        }
    };
    // Tables and columns first: when the prefix is ambiguous they are usually
    // what the user wants (`us` → `users`, not `using`).
    for table in &schema.tables {
        push(table.name.clone(), &mut pool);
        push(table.label(), &mut pool);
    }
    for column in &schema.columns {
        push(column.name.clone(), &mut pool);
        push(format!("{}.{}", column.table, column.name), &mut pool);
    }
    for keyword in SQL_KEYWORDS {
        push((*keyword).to_string(), &mut pool);
    }
    pool
}

fn destructive_statement(sql: &str) -> Option<String> {
    let lower = sql.trim().to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    let first = words.next()?;
    let has_where = lower.split_whitespace().any(|w| w == "where");
    match first {
        "drop" => Some("DROP".to_string()),
        "truncate" => Some("TRUNCATE".to_string()),
        "alter" => Some("ALTER".to_string()),
        "delete" if !has_where => Some("DELETE sin WHERE".to_string()),
        "update" if !has_where => Some("UPDATE sin WHERE".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{build_completion_pool, destructive_statement};
    use crate::db::{ColumnInfo, Schema, TableInfo};

    #[test]
    fn flags_unsafe_statements() {
        assert!(destructive_statement("DROP TABLE users").is_some());
        assert!(destructive_statement("  truncate users").is_some());
        assert!(destructive_statement("DELETE FROM users").is_some());
        assert!(destructive_statement("UPDATE users SET admin = true").is_some());
    }

    #[test]
    fn completion_prefers_tables_over_keywords() {
        let schema = Schema {
            tables: vec![TableInfo {
                schema: Some("public".into()),
                name: "users".into(),
                view: false,
            }],
            columns: vec![ColumnInfo {
                table: "users".into(),
                name: "id".into(),
                type_name: "integer".into(),
                nullable: false,
                primary_key: true,
            }],
        };
        let pool = build_completion_pool(&schema);
        let table = pool.iter().position(|p| p == "users").unwrap();
        let keyword = pool.iter().position(|p| p == "select").unwrap();
        assert!(table < keyword);
        assert!(pool.iter().any(|p| p == "users.id"));
    }

    #[test]
    fn allows_scoped_statements() {
        assert!(destructive_statement("DELETE FROM users WHERE id = 1").is_none());
        assert!(destructive_statement("UPDATE users SET admin = true WHERE id = 1").is_none());
        assert!(destructive_statement("SELECT * FROM users").is_none());
        assert!(destructive_statement("INSERT INTO users VALUES (1)").is_none());
    }
}

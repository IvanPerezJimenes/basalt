mod app;
mod config;
mod db;
mod docker;
mod editor;
mod sql;
mod store;
mod ui;
mod util;

use std::io::{self, Write};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, Event};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen, SetTitle,
};
use crossterm::{cursor::Show, execute};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc;

use app::{App, AppEvent, Msg};
use config::Config;
use db::{Db, QueryResult};
use store::Store;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Table,
    Csv,
    Json,
}

struct Args {
    sql: Option<String>,
    url: Option<String>,
    conn: Option<String>,
    file: Option<String>,
    format: Format,
    max_rows: Option<usize>,
    docker: bool,
    help: bool,
    version: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            sql: None,
            url: None,
            conn: None,
            file: None,
            format: Format::Table,
            max_rows: None,
            docker: false,
            help: false,
            version: false,
        }
    }
}

fn parse_args() -> Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-c" | "--command" | "--sql" => {
                args.sql = Some(it.next().ok_or_else(|| anyhow!("falta el SQL tras {arg}"))?)
            }
            "--url" => args.url = Some(it.next().ok_or_else(|| anyhow!("falta la URL"))?),
            "--conn" | "--connection" => {
                args.conn = Some(it.next().ok_or_else(|| anyhow!("falta el nombre"))?)
            }
            "--file" | "-f" => {
                args.file = Some(it.next().ok_or_else(|| anyhow!("falta la ruta del archivo"))?)
            }
            "--format" => {
                let value = it.next().ok_or_else(|| anyhow!("falta el formato"))?;
                args.format = match value.as_str() {
                    "table" | "tabla" => Format::Table,
                    "csv" => Format::Csv,
                    "json" => Format::Json,
                    other => bail!("formato desconocido: {other} (table, csv, json)"),
                };
            }
            "--max-rows" => {
                let value = it.next().ok_or_else(|| anyhow!("falta el número"))?;
                args.max_rows = Some(value.parse().context("--max-rows debe ser un número")?);
            }
            "--docker" => args.docker = true,
            "-h" | "--help" => args.help = true,
            "-V" | "--version" => args.version = true,
            other if other.starts_with("--url=") => {
                args.url = Some(other["--url=".len()..].to_string())
            }
            other if other.starts_with("--conn=") => {
                args.conn = Some(other["--conn=".len()..].to_string())
            }
            other if other.starts_with("--file=") => {
                args.file = Some(other["--file=".len()..].to_string())
            }
            other if other.starts_with("--format=") => {
                args.format = match &other["--format=".len()..] {
                    "table" | "tabla" => Format::Table,
                    "csv" => Format::Csv,
                    "json" => Format::Json,
                    v => bail!("formato desconocido: {v}"),
                }
            }
            other if !other.starts_with('-') => args.file = Some(other.to_string()),
            other => bail!("argumento desconocido: {other} (usa --help)"),
        }
    }
    Ok(args)
}

fn help_text() -> String {
    format!(
        r#"BASALT {version} — gestor de bases de datos TUI para terminal

USO
  basalt                         abre la interfaz interactiva
  basalt archivo.sql             abre la interfaz con un archivo SQL cargado
  basalt -c "<SQL>" --conn NOM   ejecuta una consulta y sale
  basalt -c "<SQL>" --url URL    igual, con una URL directa
  basalt --docker                lista contenedores de BD en marcha

OPCIONES
  -c, --command, --sql <SQL>     consulta a ejecutar (modo no interactivo)
  -f, --file <RUTA>              archivo SQL a cargar en el editor
      --conn <NOMBRE>            usa una conexión guardada
      --url <URL>                sqlite:///ruta.db | postgres://u:p@host/db | mysql://...
      --format <table|csv|json>  formato de salida (por defecto table)
      --max-rows <N>             filas máximas a traer (por defecto 5000)
      --docker                   lista las bases de datos en contenedores Docker
  -h, --help                     esta ayuda
  -V, --version                  versión

TUI
  pantalla de conexiones: Tab cambia de panel · Enter conecta · a/e/d gestiona
                          s guarda un contenedor Docker · r redetecta · q sale
  editor:                 F5 ejecuta la sentencia del cursor · Ctrl+Enter ejecuta todo
                          F4 abrir archivo · Ctrl+S guardar · Esc cancela/vuelve
                          F3 historial · Ctrl+O conexiones · F1 ayuda

CONFIGURACIÓN
  {}  (conexiones guardadas, URL y nombre de variable de entorno del password)
  {}  (historial de consultas)
"#,
        Config::path().display(),
        config::data_dir().join("basalt.db").display(),
        version = env!("CARGO_PKG_VERSION"),
    )
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("basalt: {}", util::error_text(&err));
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args = parse_args()?;
    if args.help {
        print!("{}", help_text());
        return Ok(());
    }
    if args.version {
        println!("basalt {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let cfg = Config::load();

    if args.docker {
        list_docker()?;
        return Ok(());
    }

    let store = Store::open(&config::data_dir().join("basalt.db"))
        .await
        .context("no se pudo abrir el historial local")?;

    if let Some(sql) = args.sql.clone() {
        return run_cli(&args, &cfg, &sql).await;
    }

    let opened = match &args.file {
        Some(path) => {
            let path = std::path::PathBuf::from(path);
            match std::fs::read_to_string(&path) {
                Ok(text) => Some((path, text)),
                Err(err) => {
                    eprintln!(
                        "basalt: no se pudo abrir {}: {err}",
                        path.display()
                    );
                    None
                }
            }
        }
        None => None,
    };

    let auto_connect = if let Some(url) = args.url.clone() {
        Some(("url".to_string(), url))
    } else if let Some(name) = args.conn.clone() {
        cfg.find(&name).map(|conn| {
            let url = config::resolve_url(conn);
            (name, url)
        })
    } else {
        None
    };

    run_tui(cfg, store, opened, auto_connect).await
}

async fn run_cli(args: &Args, cfg: &Config, sql: &str) -> Result<()> {
    let url = if let Some(url) = &args.url {
        url.clone()
    } else if let Some(name) = &args.conn {
        let conn = cfg
            .find(name)
            .ok_or_else(|| anyhow!("no existe la conexión «{name}»"))?;
        config::resolve_url(conn)
    } else {
        bail!("indica --url o --conn para ejecutar una consulta")
    };

    let db = Db::connect(&url).await?;
    let max_rows = args.max_rows.unwrap_or(cfg.max_rows);
    let result = db.run(sql, max_rows).await?;

    match args.format {
        Format::Table => print_table(&result, max_rows),
        Format::Csv => print_csv(&result),
        Format::Json => println!("{}", serde_json::to_string_pretty(&rows_json(&result))?),
    }
    Ok(())
}

fn rows_json(result: &QueryResult) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = result
        .rows
        .iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for (i, value) in row.iter().enumerate() {
                let key = result
                    .columns
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("col{i}"));
                map.insert(key, value.to_json());
            }
            serde_json::Value::Object(map)
        })
        .collect();
    serde_json::Value::Array(rows)
}

fn display_width(text: &str) -> usize {
    text.chars().count()
}

fn print_table(result: &QueryResult, max_rows: usize) {
    if result.columns.is_empty() {
        println!(
            "OK · {} filas afectadas · {} ms",
            result.affected.unwrap_or(0),
            result.elapsed.as_millis()
        );
        return;
    }
    if result.rows.is_empty() {
        println!("(0 filas)");
        return;
    }

    let mut widths: Vec<usize> = result
        .columns
        .iter()
        .map(|c| display_width(c).min(48))
        .collect();
    let cells = result.cells();
    for row in &cells {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(display_width(cell).min(48));
            }
        }
    }

    let render_row = |cells: &[String], out: &mut dyn Write| {
        let mut line = String::new();
        for (i, w) in widths.iter().enumerate() {
            if i > 0 {
                line.push_str(" │ ");
            }
            let text = cells.get(i).map(String::as_str).unwrap_or("");
            line.push_str(&pad(text, *w));
        }
        let _ = writeln!(out, "{}", line.trim_end());
    };

    let mut out = io::stdout().lock();
    render_row(&result.columns, &mut out);
    let sep: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
    render_row(&sep, &mut out);
    for row in &cells {
        render_row(row, &mut out);
    }
    let _ = writeln!(
        out,
        "\n{} filas · {} ms{}",
        result.rows.len(),
        result.elapsed.as_millis(),
        if result.truncated {
            format!(" · limitado a {max_rows}")
        } else {
            String::new()
        }
    );
}

fn pad(text: &str, width: usize) -> String {
    let text = text.replace('\n', "\\n");
    let count = display_width(&text);
    if count > width {
        let mut s: String = text.chars().take(width.saturating_sub(1)).collect();
        s.push('…');
        s
    } else {
        format!("{text:<width$}")
    }
}

fn csv_field(text: &str) -> String {
    if text.contains(',') || text.contains('"') || text.contains('\n') || text.contains('\r') {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn print_csv(result: &QueryResult) {
    let mut out = io::stdout().lock();
    let header: Vec<String> = result.columns.iter().map(|c| csv_field(c)).collect();
    let _ = writeln!(out, "{}", header.join(","));
    for row in &result.rows {
        let fields: Vec<String> = row
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    csv_field(&v.display())
                }
            })
            .collect();
        let _ = writeln!(out, "{}", fields.join(","));
    }
}

fn list_docker() -> Result<()> {
    match docker::detect() {
        Ok(list) => {
            if list.is_empty() {
                println!("No hay contenedores de base de datos en marcha.");
                return Ok(());
            }
            println!("{:<24} {:<16} {:<15} ESTADO", "CONTENEDOR", "MOTOR", "PUERTO");
            for db in list {
                let port = db
                    .host_port
                    .map(|p| format!("127.0.0.1:{p}"))
                    .unwrap_or_else(|| "—".to_string());
                let status = if db.supported {
                    "listo".to_string()
                } else {
                    db.note.clone()
                };
                println!(
                    "{:<24} {:<16} {:<15} {}",
                    db.container, db.engine, port, status
                );
            }
            Ok(())
        }
        Err(err) => Err(anyhow!(err)),
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous(info);
    }));
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, EnableBracketedPaste)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(out))?;
    terminal.clear()?;
    Ok(terminal)
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );
}

fn spawn_input_thread(tx: mpsc::UnboundedSender<AppEvent>) {
    std::thread::spawn(move || loop {
        match crossterm::event::read() {
            Ok(Event::Key(key)) => {
                if tx.send(AppEvent::Key(key)).is_err() {
                    break;
                }
            }
            Ok(Event::Paste(text)) => {
                if tx.send(AppEvent::Paste(text)).is_err() {
                    break;
                }
            }
            Ok(Event::Resize(_, _)) => {
                if tx.send(AppEvent::Resize).is_err() {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    });
}

async fn run_tui(
    cfg: Config,
    store: Store,
    opened: Option<(std::path::PathBuf, String)>,
    auto_connect: Option<(String, String)>,
) -> Result<()> {
    install_panic_hook();
    let mut terminal = setup_terminal()?;

    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel::<Msg>();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<AppEvent>();
    spawn_input_thread(ev_tx);

    let mut app = App::new(cfg, store, msg_tx, opened, auto_connect);
    let mut ticker = tokio::time::interval(Duration::from_millis(150));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_title = String::new();

    let outcome: Result<()> = async {
        loop {
            let title = app.terminal_title();
            if title != last_title {
                let _ = execute!(io::stdout(), SetTitle(title.clone()));
                last_title = title;
            }
            terminal.draw(|frame| ui::draw(frame, &mut app))?;
            if app.wants_cursor() {
                terminal.show_cursor()?;
            } else {
                terminal.hide_cursor()?;
            }
            tokio::select! {
                Some(event) = ev_rx.recv() => app.on_event(event),
                Some(msg) = msg_rx.recv() => app.on_msg(msg),
                _ = ticker.tick() => app.on_tick(),
            }
            if app.quit {
                break;
            }
        }
        Ok(())
    }
    .await;

    drop(terminal);
    restore_terminal();
    outcome
}

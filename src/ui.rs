use chrono::{Local, TimeZone};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, ConnFocus, DockerView, Modal, SchemaView, Screen, WsFocus};
use crate::config;

const ACCENT: Color = Color::Rgb(226, 160, 96);
const GREEN: Color = Color::Rgb(126, 190, 142);
const RED: Color = Color::Rgb(230, 112, 112);
const YELLOW: Color = Color::Rgb(214, 190, 124);
const BLUE: Color = Color::Rgb(122, 172, 218);
const DIM: Color = Color::DarkGray;
const MUTED: Color = Color::Gray;
const SELECT_BG: Color = Color::Rgb(52, 48, 44);

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    f.render_widget(Block::default().style(Style::default()), area);
    match app.screen {
        Screen::Connections => draw_connections(f, app, area),
        Screen::Workspace => draw_workspace(f, app, area),
    }
    draw_modal(f, app, area);
}

fn focused_border(focused: bool) -> Style {
    if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(DIM)
    }
}

fn block(title: &str, focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(focused_border(focused))
        .title(Span::styled(
            format!(" {title} "),
            if focused {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(MUTED)
            },
        ))
}

fn render_bar(f: &mut Frame, area: Rect, left: Vec<Span<'static>>, right: Vec<Span<'static>>) {
    let bg = Style::default().bg(Color::Rgb(38, 36, 34));
    let width: usize = right.iter().map(|s| s.content.chars().count()).sum();
    if (width as u16) < area.width {
        let right_w = width as u16;
        let left_rect = Rect {
            x: area.x,
            y: area.y,
            width: area.width - right_w,
            height: area.height,
        };
        f.render_widget(Paragraph::new(Line::from(left)).style(bg), left_rect);
        let rect = Rect {
            x: area.x + area.width - right_w,
            y: area.y,
            width: right_w,
            height: area.height,
        };
        f.render_widget(
            Paragraph::new(Line::from(right))
                .alignment(Alignment::Right)
                .style(bg),
            rect,
        );
    } else {
        f.render_widget(Paragraph::new(Line::from(left)).style(bg), area);
    }
}

fn draw_connections(f: &mut Frame, app: &mut App, area: Rect) {
    let saved_height = (app.config.connections.len() as u16 + 2).clamp(5, 16);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(saved_height),
            Constraint::Min(7),
            Constraint::Length(2),
        ])
        .split(area);

    draw_connections_header(f, chunks[0]);
    draw_saved(f, app, chunks[1]);
    draw_docker(f, app, chunks[2]);
    draw_connections_footer(f, app, chunks[3]);
}

fn draw_connections_header(f: &mut Frame, area: Rect) {
    let lines = vec![
        Line::from(vec![
            Span::styled("  ⬢ BASALT", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(
                "  gestor de bases de datos para terminal",
                Style::default().fg(MUTED),
            ),
        ]),
        Line::from(Span::styled(
            "  elige una conexión guardada o un contenedor Docker en marcha",
            Style::default().fg(DIM),
        )),
    ];
    f.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(Color::Rgb(70, 64, 58))),
        ),
        area,
    );
}

fn draw_saved(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.conn_focus == ConnFocus::Saved;
    let title = format!("Conexiones guardadas ({})", app.config.connections.len());
    let mut items: Vec<ListItem> = Vec::new();

    if app.config.connections.is_empty() {
        items.push(ListItem::new(Line::from(Span::styled(
            "  sin conexiones todavía · pulsa «a» para añadir una",
            Style::default().fg(DIM),
        ))));
    } else {
        for (idx, cfg) in app.config.connections.iter().enumerate() {
            let selected = focused && idx == app.saved_idx;
            let marker = if selected { "▸ " } else { "  " };
            let mut spans = vec![
                Span::styled(
                    marker,
                    Style::default().fg(if selected { ACCENT } else { DIM }),
                ),
                Span::styled(
                    cfg.name.clone(),
                    if selected {
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(MUTED)
                    },
                ),
                Span::styled("   ", Style::default()),
                Span::styled(
                    config::redact_url(&cfg.url),
                    Style::default().fg(DIM),
                ),
            ];
            if let Some(env) = &cfg.password_env {
                spans.push(Span::styled(
                    format!("  · pass: {env}"),
                    Style::default().fg(DIM),
                ));
            }
            let mut item = ListItem::new(Line::from(spans));
            if selected {
                item = item.style(Style::default().bg(SELECT_BG));
            }
            items.push(item);
        }
    }

    let mut state = ListState::default();
    if !app.config.connections.is_empty() {
        state.select(Some(app.saved_idx.min(app.config.connections.len() - 1)));
    }
    f.render_stateful_widget(
        List::new(items).block(block(&title, focused)),
        area,
        &mut state,
    );
}

fn draw_docker(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.conn_focus == ConnFocus::Docker;
    let title = match &app.docker {
        DockerView::Loading => "Docker en vivo · detectando…".to_string(),
        DockerView::Error(_) => "Docker en vivo · error".to_string(),
        DockerView::Ready(list) => format!("Docker en vivo ({}) · r refrescar", list.len()),
        DockerView::Idle => "Docker en vivo".to_string(),
    };
    let inner = block(&title, focused).inner(area);
    f.render_widget(block(&title, focused), area);

    match &app.docker {
        DockerView::Idle => {
            f.render_widget(
                Paragraph::new(Span::styled(
                    "  esperando detección…",
                    Style::default().fg(DIM),
                )),
                inner,
            );
        }
        DockerView::Loading => {
            f.render_widget(
                Paragraph::new(Span::styled(
                    "  hablando con el daemon de Docker…",
                    Style::default().fg(DIM),
                )),
                inner,
            );
        }
        DockerView::Error(err) => {
            let mut text = vec![
                Line::from(Span::styled(
                    "  no se pudo leer Docker",
                    Style::default().fg(RED).add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            text.extend(prefixed_lines(err, "  ", Style::default().fg(MUTED)));
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
        }
        DockerView::Ready(list) => {
            if list.is_empty() {
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(Span::styled(
                            "  no hay contenedores de base de datos en marcha",
                            Style::default().fg(DIM),
                        )),
                        Line::from(""),
                        Line::from(Span::styled(
                            "  arranca uno con:  docker run -d -p 5432:5432 -e POSTGRES_PASSWORD=x postgres",
                            Style::default().fg(DIM),
                        )),
                    ]),
                    inner,
                );
                return;
            }

            let mut items = Vec::new();
            for (idx, db) in list.iter().enumerate() {
                let selected = focused && idx == app.docker_idx;
                let marker = if selected { "▸ " } else { "  " };
                let mut spans = vec![
                    Span::styled(
                        marker,
                        Style::default().fg(if selected { ACCENT } else { DIM }),
                    ),
                    Span::styled(
                        format!("{:<20}", truncate(&db.container, 20)),
                        if selected {
                            Style::default()
                                .fg(Color::White)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(MUTED)
                        },
                    ),
                    Span::styled(" ", Style::default()),
                    Span::styled(
                        format!("{:<16}", truncate(&db.engine, 16)),
                        Style::default().fg(BLUE),
                    ),
                    Span::styled(" ", Style::default()),
                ];
                if let Some(port) = db.host_port {
                    spans.push(Span::styled(
                        format!("{:<17}", format!("127.0.0.1:{port}")),
                        Style::default().fg(YELLOW),
                    ));
                } else {
                    spans.push(Span::styled(
                        format!("{:<17}", "—"),
                        Style::default().fg(DIM),
                    ));
                }
                if db.supported {
                    spans.push(Span::styled("● listo", Style::default().fg(GREEN)));
                    spans.push(Span::styled(
                        format!("   {}", db.note),
                        Style::default().fg(DIM),
                    ));
                } else {
                    spans.push(Span::styled("○ ", Style::default().fg(DIM)));
                    spans.push(Span::styled(db.note.clone(), Style::default().fg(DIM)));
                }
                let mut item = ListItem::new(Line::from(spans));
                if selected {
                    item = item.style(Style::default().bg(SELECT_BG));
                }
                items.push(item);
            }
            let mut state = ListState::default();
            if !list.is_empty() {
                state.select(Some(app.docker_idx.min(list.len() - 1)));
            }
            f.render_stateful_widget(List::new(items), inner, &mut state);
        }
    }
}

fn draw_connections_footer(f: &mut Frame, app: &App, area: Rect) {
    let mut keys: Vec<Span> = vec![
        Span::styled("  Tab", Style::default().fg(ACCENT)),
        Span::styled(" panel  ", Style::default().fg(DIM)),
        Span::styled("Enter", Style::default().fg(ACCENT)),
        Span::styled(" conectar  ", Style::default().fg(DIM)),
        Span::styled("a", Style::default().fg(ACCENT)),
        Span::styled(" añadir  ", Style::default().fg(DIM)),
        Span::styled("e", Style::default().fg(ACCENT)),
        Span::styled(" editar  ", Style::default().fg(DIM)),
        Span::styled("d", Style::default().fg(ACCENT)),
        Span::styled(" borrar  ", Style::default().fg(DIM)),
        Span::styled("s", Style::default().fg(ACCENT)),
        Span::styled(" guardar docker  ", Style::default().fg(DIM)),
        Span::styled("r", Style::default().fg(ACCENT)),
        Span::styled(" refrescar  ", Style::default().fg(DIM)),
        Span::styled("q", Style::default().fg(ACCENT)),
        Span::styled(" salir", Style::default().fg(DIM)),
    ];
    if let Some(name) = &app.connecting {
        keys.insert(
            0,
            Span::styled(
                format!("  conectando a {name}…  "),
                Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
            ),
        );
    }
    let mut lines = vec![Line::from(keys)];
    if let Some(err) = &app.last_error {
        lines.push(Line::from(Span::styled(
            format!("  ✗ {}", first_line(err)),
            Style::default().fg(RED),
        )));
    } else if let Some((toast, _)) = &app.toast {
        lines.push(Line::from(Span::styled(
            format!("  {toast}"),
            Style::default().fg(GREEN),
        )));
    }
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_workspace(f: &mut Frame, app: &mut App, area: Rect) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(2),
        ])
        .split(area);

    draw_workspace_top(f, app, outer[0]);

    let narrow = area.width < 90;
    let show_tables =
        app.ws_focus == WsFocus::Tables || (!narrow && area.width >= 104);
    let show_history =
        app.ws_focus == WsFocus::History || (!narrow && area.width >= 124);
    let table_w = (area.width / 4).clamp(22, 34);
    let history_w = (area.width / 3).clamp(24, 36);

    let mut constraints = Vec::new();
    if show_tables {
        constraints.push(Constraint::Length(table_w));
    }
    constraints.push(Constraint::Min(20));
    if show_history {
        constraints.push(Constraint::Length(history_w));
    }
    let main = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(constraints)
        .split(outer[1]);

    let mut idx = 0;
    if show_tables {
        draw_schema(f, app, main[idx]);
        idx += 1;
    }
    let work = main[idx];
    idx += 1;

    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(42), Constraint::Min(7)])
        .split(work);

    draw_editor(f, app, parts[0]);
    draw_results(f, app, parts[1]);
    if show_history {
        draw_history(f, app, main[idx]);
    }
    draw_status(f, app, outer[2]);
}

fn draw_workspace_top(f: &mut Frame, app: &App, area: Rect) {
    let mut left = vec![
        Span::styled(
            " ⬢ BASALT",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  ", Style::default()),
    ];
    if let Some(active) = &app.active {
        left.push(Span::styled(
            active.name.clone(),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
        left.push(Span::styled(
            format!("  {}", active.engine),
            Style::default().fg(BLUE),
        ));
        if active.docker {
            left.push(Span::styled("  · docker", Style::default().fg(DIM)));
        }
    }
    let right = if area.width < 92 {
        vec![
            Span::styled("F5", Style::default().fg(ACCENT)),
            Span::styled(" sentencia  ", Style::default().fg(DIM)),
            Span::styled("F1", Style::default().fg(ACCENT)),
            Span::styled(" ayuda ", Style::default().fg(DIM)),
        ]
    } else if area.width < 118 {
        vec![
            Span::styled("F5", Style::default().fg(ACCENT)),
            Span::styled(" sentencia  ", Style::default().fg(DIM)),
            Span::styled("F4", Style::default().fg(ACCENT)),
            Span::styled(" abrir  ", Style::default().fg(DIM)),
            Span::styled("F1", Style::default().fg(ACCENT)),
            Span::styled(" ayuda ", Style::default().fg(DIM)),
        ]
    } else {
        vec![
            Span::styled("F5", Style::default().fg(ACCENT)),
            Span::styled(" sentencia  ", Style::default().fg(DIM)),
            Span::styled("Ctrl+Enter", Style::default().fg(ACCENT)),
            Span::styled(" todo  ", Style::default().fg(DIM)),
            Span::styled("F4", Style::default().fg(ACCENT)),
            Span::styled(" abrir  ", Style::default().fg(DIM)),
            Span::styled("F1", Style::default().fg(ACCENT)),
            Span::styled(" ayuda ", Style::default().fg(DIM)),
        ]
    };
    render_bar(f, area, left, right);
}

fn draw_schema(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.ws_focus == WsFocus::Tables;
    let title = match &app.schema {
        SchemaView::Loading => "Tablas · cargando…".to_string(),
        SchemaView::Error(_) => "Tablas · error".to_string(),
        SchemaView::Ready(schema) => format!("Tablas ({})", schema.tables.len()),
        SchemaView::Idle => "Tablas".to_string(),
    };
    let outer = block(&title, focused);
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(inner);

    match &app.schema {
        SchemaView::Idle => {
            f.render_widget(
                Paragraph::new(Span::styled(
                    "  sin esquema cargado",
                    Style::default().fg(DIM),
                )),
                chunks[0],
            );
        }
        SchemaView::Loading => {
            f.render_widget(
                Paragraph::new(Span::styled(
                    "  leyendo tablas…",
                    Style::default().fg(DIM),
                )),
                chunks[0],
            );
        }
        SchemaView::Error(err) => {
            let mut lines = vec![Line::from(Span::styled(
                "  no se pudo leer el esquema",
                Style::default().fg(RED).add_modifier(Modifier::BOLD),
            ))];
            lines.extend(prefixed_lines(err, "  ", Style::default().fg(MUTED)));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[0]);
        }
        SchemaView::Ready(schema) => {
            if schema.tables.is_empty() {
                f.render_widget(
                    Paragraph::new(Span::styled(
                        "  sin tablas",
                        Style::default().fg(DIM),
                    )),
                    chunks[0],
                );
            } else {
                let mut items = Vec::new();
                for (idx, table) in schema.tables.iter().enumerate() {
                    let selected = focused && idx == app.table_idx;
                    let icon = if table.view { "◇" } else { "▦" };
                    let mut item = ListItem::new(Line::from(vec![
                        Span::styled(
                            if selected { "▸" } else { " " },
                            Style::default().fg(if selected { ACCENT } else { DIM }),
                        ),
                        Span::styled(
                            format!(" {icon} "),
                            Style::default().fg(if table.view { BLUE } else { GREEN }),
                        ),
                        Span::styled(
                            table.label(),
                            if selected {
                                Style::default()
                                    .fg(Color::White)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(MUTED)
                            },
                        ),
                    ]));
                    if selected {
                        item = item.style(Style::default().bg(SELECT_BG));
                    }
                    items.push(item);
                }
                let mut state = ListState::default();
                state.select(Some(app.table_idx.min(schema.tables.len() - 1)));
                f.render_stateful_widget(List::new(items), chunks[0], &mut state);
            }

            let columns = app.selected_columns();
            let col_title = match schema.tables.get(app.table_idx) {
                Some(_) if !columns.is_empty() => format!("Columnas ({})", columns.len()),
                Some(_) => "Columnas".to_string(),
                None => "Columnas".to_string(),
            };
            let col_block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(Color::Rgb(58, 53, 48)))
                .title(Span::styled(
                    format!(" {col_title} "),
                    Style::default().fg(MUTED),
                ));
            let col_inner = col_block.inner(chunks[1]);
            f.render_widget(col_block, chunks[1]);
            if columns.is_empty() {
                f.render_widget(
                    Paragraph::new(Span::styled(
                        "  sin columnas",
                        Style::default().fg(DIM),
                    )),
                    col_inner,
                );
            } else {
                let items: Vec<ListItem> = columns
                    .iter()
                    .map(|col| {
                        let mut name = vec![Span::styled(
                            if col.primary_key { " ◆ " } else { "   " },
                            Style::default().fg(if col.primary_key { YELLOW } else { DIM }),
                        )];
                        name.push(Span::styled(
                            col.name.clone(),
                            if col.primary_key {
                                Style::default().fg(Color::White)
                            } else {
                                Style::default().fg(MUTED)
                            },
                        ));
                        name.push(Span::styled(
                            format!("  {}", truncate(&col.type_name, 18)),
                            Style::default().fg(DIM),
                        ));
                        if !col.nullable {
                            name.push(Span::styled("  not null", Style::default().fg(BLUE)));
                        }
                        ListItem::new(Line::from(name))
                    })
                    .collect();
                f.render_widget(List::new(items), col_inner);
            }
        }
    }
}

fn draw_editor(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.ws_focus == WsFocus::Editor;
    let file = app
        .current_file
        .as_ref()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string())
        })
        .unwrap_or_else(|| "sin título".to_string());
    let title = if focused {
        let mut t = format!(" {file} · F5 sentencia · Ctrl+Enter todo");
        if app.editor.scroll_x > 0 {
            t.push_str(&format!(" · ⟵ col {}", app.editor.scroll_x));
        }
        t
    } else {
        format!(" {file} ")
    };
    let b = block(&title, focused);
    let inner = b.inner(area);
    f.render_widget(b, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let gutter = app
        .editor
        .line_count()
        .to_string()
        .len()
        .max(2) as u16
        + 1;
    let text_width = inner.width.saturating_sub(gutter);
    app.editor.ensure_visible(inner.height as usize, text_width as usize);

    let mut lines: Vec<Line> = Vec::new();
    for (offset, idx) in app.editor.visible_lines(inner.height as usize).enumerate() {
        let line_chars = &app.editor.lines[idx];
        let start = char_index_at_col(line_chars, app.editor.scroll_x);
        let visible: Vec<char> = line_chars[start..].to_vec();

        let mut spans = vec![Span::styled(
            format!(
                "{:>width$} ",
                idx + 1,
                width = (gutter as usize).saturating_sub(1)
            ),
            Style::default().fg(DIM),
        )];
        spans.extend(highlight(&visible));
        lines.push(Line::from(spans));
        let _ = offset;
    }
    f.render_widget(Paragraph::new(lines), inner);

    if focused {
        let cursor_x = inner.x as usize
            + gutter as usize
            + app.editor.cursor_display_col().saturating_sub(app.editor.scroll_x);
        let cursor_y = inner.y as usize + app.editor.row.saturating_sub(app.editor.scroll_y);
        let max_x = (inner.x + inner.width).saturating_sub(1) as usize;
        let max_y = (inner.y + inner.height).saturating_sub(1) as usize;
        f.set_cursor_position(Position::new(
            cursor_x.min(max_x) as u16,
            cursor_y.min(max_y) as u16,
        ));
    }

    if focused {
        draw_completion(f, app, inner, gutter, cursor_y_screen(app, inner, gutter));
    }
}

fn cursor_y_screen(app: &App, inner: Rect, _gutter: u16) -> u16 {
    (inner.y as usize + app.editor.row.saturating_sub(app.editor.scroll_y)) as u16
}

fn draw_completion(
    f: &mut Frame,
    app: &App,
    inner: Rect,
    gutter: u16,
    cursor_y: u16,
) {
    let Some(completion) = &app.completion else {
        return;
    };
    if completion.items.is_empty() {
        return;
    }
    let widest = completion
        .items
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(8);
    let width = ((widest + 4) as u16).clamp(17, inner.width.max(17));
    let height = ((completion.items.len() + 2) as u16).min(10).min(inner.height);
    if height < 3 {
        return;
    }
    let cursor_x = (inner.x as usize
        + gutter as usize
        + app
            .editor
            .cursor_display_col()
            .saturating_sub(app.editor.scroll_x)) as u16;
    let max_x = (inner.x + inner.width).saturating_sub(width);
    let x = cursor_x.min(max_x);
    let below = cursor_y + 1;
    let y = if below + height <= inner.y + inner.height {
        below
    } else {
        cursor_y.saturating_sub(height).max(inner.y)
    };
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    let items: Vec<ListItem> = completion
        .items
        .iter()
        .map(|item| {
            ListItem::new(Line::from(Span::styled(
                item.clone(),
                Style::default().fg(MUTED),
            )))
        })
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT))
                .title(Span::styled(
                    " sugerencias ",
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                )),
        )
        .highlight_style(
            Style::default()
                .bg(SELECT_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );
    let mut state = ListState::default();
    state.select(Some(completion.idx.min(completion.items.len() - 1)));
    f.render_stateful_widget(list, rect, &mut state);
}

fn char_index_at_col(line: &[char], scroll_x: usize) -> usize {
    use unicode_width::UnicodeWidthChar;
    let mut width = 0;
    for (i, c) in line.iter().enumerate() {
        if width >= scroll_x {
            return i;
        }
        width += c.width().unwrap_or(0);
    }
    line.len()
}

fn highlight(chars: &[char]) -> Vec<Span<'static>> {
    let keywords = crate::app::SQL_KEYWORDS;

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '-' && i + 1 < chars.len() && chars[i + 1] == '-' {
            let rest: String = chars[i..].iter().collect();
            spans.push(Span::styled(
                rest,
                Style::default().fg(DIM).add_modifier(Modifier::ITALIC),
            ));
            break;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            let mut j = i + 1;
            while j < chars.len() {
                if chars[j] == quote {
                    j += 1;
                    break;
                }
                j += 1;
            }
            let text: String = chars[i..j].iter().collect();
            spans.push(Span::styled(text, Style::default().fg(GREEN)));
            i = j;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let text: String = chars[i..j].iter().collect();
            let lower = text.to_ascii_lowercase();
            let style = if keywords.contains(&lower.as_str()) {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else if text.chars().all(|c| c.is_ascii_digit()) {
                Style::default().fg(YELLOW)
            } else {
                Style::default().fg(MUTED)
            };
            spans.push(Span::styled(text, style));
            i = j;
            continue;
        }
        if c.is_whitespace() {
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            spans.push(Span::raw(chars[i..j].iter().collect::<String>()));
            i = j;
            continue;
        }
        spans.push(Span::styled(
            c.to_string(),
            Style::default().fg(MUTED),
        ));
        i += 1;
    }
    spans
}

fn total_width(widths: &[usize]) -> usize {
    widths.iter().sum::<usize>() + 3 * widths.len().saturating_sub(1)
}

fn table_line(cells: &[String], widths: &[usize], numeric: &[bool]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        let w = *widths.get(i).unwrap_or(&cell.chars().count());
        if i > 0 {
            spans.push(Span::styled("   ", Style::default().fg(DIM)));
        }
        let is_num = numeric.get(i).copied().unwrap_or(false);
        let text = if is_num { fit_right(cell, w) } else { fit(cell, w) };
        let style = if cell == "NULL" {
            Style::default().fg(DIM).add_modifier(Modifier::ITALIC)
        } else if is_num {
            Style::default().fg(YELLOW)
        } else {
            Style::default().fg(MUTED)
        };
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

fn fit_right(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count >= width {
        fit(text, width)
    } else {
        format!("{text:>width$}")
    }
}

fn fit(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count == width {
        text.to_string()
    } else if count < width {
        format!("{text:<width$}")
    } else if width <= 1 {
        "…".to_string()
    } else {
        let mut s: String = text.chars().take(width - 1).collect();
        s.push('…');
        s
    }
}

fn draw_results(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.ws_focus == WsFocus::Results;
    let mut title = "Resultados".to_string();
    if let Some(res) = &app.result {
        if res.columns.is_empty() {
            title = format!(
                "Resultados · {} filas afectadas · {} ms",
                res.affected.unwrap_or(0),
                res.elapsed_ms
            );
        } else {
            title = format!(
                "Resultados · {} {} · {} ms{}",
                res.cells.len(),
                plural(res.cells.len(), "fila", "filas"),
                res.elapsed_ms,
                if res.truncated {
                    format!(" · limitado a {}", app.config.max_rows)
                } else {
                    String::new()
                }
            );
        }
    }
    let b = block(&title, focused);
    let inner = b.inner(area);
    f.render_widget(b, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if app.result.is_none() {
        if let Some(err) = &app.last_error {
            let mut text = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "  ✗ error al ejecutar la consulta",
                    Style::default().fg(RED).add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            text.extend(prefixed_lines(err, "  ", Style::default().fg(MUTED)));
            f.render_widget(
                Paragraph::new(text).wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "Sin resultados todavía",
                    Style::default().fg(MUTED),
                )),
                Line::from(Span::styled(
                    "escribe una consulta y pulsa F5",
                    Style::default().fg(DIM),
                )),
            ])
            .alignment(Alignment::Center),
            inner,
        );
        return;
    }
    let res = app.result.as_ref().expect("result checked above");

    if res.columns.is_empty() {
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "Consulta ejecutada correctamente",
                    Style::default().fg(GREEN),
                )),
                Line::from(Span::styled(
                    format!("{} filas afectadas", res.affected.unwrap_or(0)),
                    Style::default().fg(MUTED),
                )),
            ])
            .alignment(Alignment::Center),
            inner,
        );
        return;
    }

    if inner.height < 3 {
        return;
    }

    let max_scroll_x = total_width(&res.widths).saturating_sub(inner.width as usize);
    app.scroll_x = app.scroll_x.min(max_scroll_x);
    let visible_rows = inner.height as usize - 2;
    app.results_height = visible_rows;
    let max_scroll_y = res.cells.len().saturating_sub(visible_rows);
    app.scroll_y = app.scroll_y.min(max_scroll_y);

    let header_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: 1,
    };
    let sep_area = Rect {
        x: inner.x,
        y: inner.y + 1,
        width: inner.width,
        height: 1,
    };
    let rows_area = Rect {
        x: inner.x,
        y: inner.y + 2,
        width: inner.width,
        height: inner.height - 2,
    };

    let header = table_line(&res.columns, &res.widths, &vec![false; res.columns.len()]);
    let mut header = Line::from(
        header
            .spans
            .into_iter()
            .map(|s| {
                Span::styled(
                    s.content,
                    s.style.add_modifier(Modifier::BOLD).fg(ACCENT),
                )
            })
            .collect::<Vec<_>>(),
    );
    header.style = Style::default().bg(Color::Rgb(44, 41, 38));

    f.render_widget(
        Paragraph::new(header).scroll((0, app.scroll_x as u16)),
        header_area,
    );

    let sep_text = res
        .widths
        .iter()
        .map(|w| "─".repeat(*w))
        .collect::<Vec<_>>()
        .join("─┼─");
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            sep_text,
            Style::default().fg(Color::Rgb(70, 64, 58)),
        )))
        .scroll((0, app.scroll_x as u16)),
        sep_area,
    );

    let lines: Vec<Line> = res
        .cells
        .iter()
        .map(|row| table_line(row, &res.widths, &res.numeric))
        .collect();
    f.render_widget(
        Paragraph::new(lines)
            .scroll((app.scroll_y as u16, app.scroll_x as u16)),
        rows_area,
    );

    // Scrollbar-ish indicator.
    if res.cells.len() > visible_rows {
        let ratio = app.scroll_y as f64 / max_scroll_y.max(1) as f64;
        let bar_len = (rows_area.height as f64 * 0.25).max(1.0) as u16;
        let bar_y = rows_area.y
            + ((rows_area.height.saturating_sub(bar_len)) as f64 * ratio) as u16;
        let bar_x = rows_area.x + rows_area.width.saturating_sub(1);
        for y in bar_y..bar_y.saturating_add(bar_len).min(rows_area.y + rows_area.height) {
            f.buffer_mut()[(bar_x, y)]
                .set_symbol("▐")
                .set_style(Style::default().fg(ACCENT));
        }
    }
}

fn draw_history(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.ws_focus == WsFocus::History;
    let title = format!("Historial ({})", app.history.len());
    let mut items: Vec<ListItem> = Vec::new();

    if app.history.is_empty() {
        items.push(ListItem::new(Line::from(Span::styled(
            "  aún no hay consultas",
            Style::default().fg(DIM),
        ))));
    } else {
        for (idx, entry) in app.history.iter().enumerate() {
            let selected = focused && idx == app.history_idx;
            let time = Local
                .timestamp_opt(entry.ts, 0)
                .single()
                .map(|dt| dt.format("%H:%M:%S").to_string())
                .unwrap_or_else(|| "--:--:--".to_string());
            let mut spans = vec![
                Span::styled(
                    if selected { "▸ " } else { "  " },
                    Style::default().fg(if selected { ACCENT } else { DIM }),
                ),
                Span::styled(time, Style::default().fg(DIM)),
                Span::styled(
                    if entry.ok { " ✓ " } else { " ✗ " },
                    Style::default().fg(if entry.ok { GREEN } else { RED }),
                ),
                Span::styled(
                    truncate(&one_line(&entry.sql), 26),
                    if selected {
                        Style::default().fg(Color::White)
                    } else {
                        Style::default().fg(MUTED)
                    },
                ),
            ];
            if selected {
                spans.push(Span::styled(
                    format!("  {} filas · {} ms", entry.rows, entry.elapsed_ms),
                    Style::default().fg(DIM),
                ));
                spans.push(Span::styled(
                    format!("  ({})", truncate(&entry.conn, 10)),
                    Style::default().fg(DIM),
                ));
            }
            let mut item = ListItem::new(Line::from(spans));
            if selected {
                item = item.style(Style::default().bg(SELECT_BG));
            }
            items.push(item);
        }
    }

    let hint = Line::from(Span::styled(
        "  Enter carga la consulta",
        Style::default().fg(DIM),
    ));
    let inner = block(&title, focused).inner(area);
    f.render_widget(block(&title, focused), area);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(2), Constraint::Length(1)])
        .split(inner);
    let mut state = ListState::default();
    if !app.history.is_empty() {
        state.select(Some(app.history_idx.min(app.history.len() - 1)));
    }
    f.render_stateful_widget(List::new(items), chunks[0], &mut state);
    f.render_widget(Paragraph::new(hint), chunks[1]);
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let mut left: Vec<Span> = vec![Span::styled("  ", Style::default())];
    if let Some(active) = &app.active {
        left.push(Span::styled("● ", Style::default().fg(GREEN)));
        left.push(Span::styled(
            active.name.clone(),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
        left.push(Span::styled(
            format!("  {}", config::redact_url(&active.url)),
            Style::default().fg(DIM),
        ));
    } else {
        left.push(Span::styled("sin conexión", Style::default().fg(DIM)));
    }
    if let Some(res) = &app.result {
        left.push(Span::styled(
            format!(
                "   {} {} · {} ms",
                res.cells.len(),
                plural(res.cells.len(), "fila", "filas"),
                res.elapsed_ms
            ),
            Style::default().fg(MUTED),
        ));
    }

    let right: Vec<Span> = if let Some(running) = &app.running {
        const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
        let ch = SPINNER[(app.ticks as usize) % SPINNER.len()];
        vec![Span::styled(
            format!("{ch} ejecutando… {:.1}s  Esc cancela ", running.started.elapsed().as_secs_f64()),
            Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        )]
    } else {
        vec![Span::styled(
            format!(
                "ln {}:{}   listo ",
                app.editor.row + 1,
                app.editor.col + 1
            ),
            Style::default().fg(DIM),
        )]
    };
    render_bar(f, chunks[0], left, right);

    let mut line: Vec<Span> = Vec::new();
    if let Some(err) = &app.last_error {
        line.push(Span::styled(
            format!("  ✗ {}", first_line(err)),
            Style::default().fg(RED).add_modifier(Modifier::BOLD),
        ));
    } else if let Some((toast, _)) = &app.toast {
        line.push(Span::styled(
            format!("  {toast}"),
            Style::default().fg(GREEN),
        ));
    } else {
        line.push(Span::styled("  ", Style::default()));
    }
    let hint = if app.completion.is_some() {
        "   ↑↓ elegir · Tab/Enter aceptar · Esc cerrar"
    } else {
        match app.ws_focus {
            WsFocus::Tables => "   Enter ver datos · i insertar nombre · r recargar · Tab siguiente",
            WsFocus::Editor => "   F5 sentencia · Ctrl+Enter todo · F4 abrir · Ctrl+S guardar · Tab paneles",
            WsFocus::Results => "   ↑↓←→ mover · PgUp/PgDn · Tab siguiente",
            WsFocus::History => "   ↑↓ elegir · Enter cargar · Tab tablas",
        }
    };
    line.push(Span::styled(hint, Style::default().fg(DIM)));
    f.render_widget(Paragraph::new(Line::from(line)), chunks[1]);
}

fn draw_modal(f: &mut Frame, app: &App, area: Rect) {
    match &app.modal {
        Modal::None => {}
        Modal::Help => draw_help(f, area),
        Modal::Confirm { sql, reason, all } => draw_confirm(f, area, sql, reason, *all),
        Modal::Path(state) => draw_path(f, area, state),
        Modal::Form(form) => draw_form(f, area, form),
    }
}

fn centered(area: Rect, width_pct: u16, height: u16) -> Rect {
    let computed = ((area.width as u32 * width_pct as u32) / 100) as u16;
    let max_w = area.width.saturating_sub(2).max(10);
    let w = computed.clamp(10, 200).min(max_w);
    let max_h = area.height.saturating_sub(2).max(4);
    let h = height.min(max_h);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

fn draw_help(f: &mut Frame, area: Rect) {
    let rect = centered(area, 72, 35);
    f.render_widget(Clear, rect);
    f.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT))
            .title(Span::styled(
                " Ayuda · atajos ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )),
        rect,
    );
    let inner = Rect {
        x: rect.x + 2,
        y: rect.y + 1,
        width: rect.width.saturating_sub(3),
        height: rect.height.saturating_sub(2),
    };
    let rows: &[(&str, &str)] = &[
        ("Pantalla de conexiones", ""),
        ("  Tab", "cambiar entre conexiones guardadas y Docker"),
        ("  Enter", "conectar a la selección"),
        ("  a / e / d", "añadir / editar / borrar conexión"),
        ("  s", "guardar un contenedor Docker como conexión"),
        ("  r", "redetectar contenedores en marcha"),
        ("Explorador de tablas", ""),
        ("  Tab / Shift+Tab", "tablas → editor → resultados → historial"),
        ("  Enter", "ver los datos de la tabla sin escribir SQL"),
        ("  i", "insertar el nombre de la tabla en el editor"),
        ("  r", "recargar tablas, columnas y autocompletado"),
        ("Editor y autocompletado", ""),
        ("  Ctrl+Espacio", "sugerencias de tablas, columnas y SQL"),
        ("  ↑ / ↓", "elegir una sugerencia"),
        ("  Tab / Enter", "aceptar la sugerencia"),
        ("  Esc", "cerrar las sugerencias"),
        ("SQL básico", ""),
        ("  SELECT", "SELECT columnas FROM tabla WHERE condición"),
        ("  ORDER BY / LIMIT", "ordenar y limitar filas"),
        ("  JOIN", "combinar tablas por una clave común"),
        ("  INSERT / UPDATE / DELETE", "al modificar, usa siempre WHERE"),
        ("Espacio de trabajo", ""),
        ("  F5", "ejecutar la sentencia bajo el cursor"),
        ("  Ctrl+Enter / Alt+Enter", "ejecutar todo el script en orden"),
        ("  F4", "abrir un archivo .sql"),
        ("  Ctrl+S", "guardar el archivo actual"),
        ("  Esc", "cancelar consulta o volver a conexiones"),
        ("  Ctrl+O / F2", "volver a la pantalla de conexiones"),
        ("  F3 / Ctrl+H", "enfocar el historial"),
        ("  Ctrl+← / →", "palabra anterior / siguiente en el editor"),
        ("  Ctrl+L", "vaciar el editor"),
        ("  F1 / ?", "esta ayuda · Ctrl+C salir"),
    ];
    let mut lines = Vec::new();
    for (key, desc) in rows {
        if key.is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        if desc.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("  {key}"),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        lines.push(Line::from(vec![
            Span::styled(
                format!("{key:<24}"),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(desc.to_string(), Style::default().fg(MUTED)),
        ]));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_confirm(f: &mut Frame, area: Rect, sql: &str, reason: &str, all: bool) {
    let rect = centered(area, 70, 10);
    f.render_widget(Clear, rect);
    f.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(RED))
            .title(Span::styled(
                " Confirmar consulta ",
                Style::default().fg(RED).add_modifier(Modifier::BOLD),
            )),
        rect,
    );
    let inner = Rect {
        x: rect.x + 2,
        y: rect.y + 1,
        width: rect.width.saturating_sub(4),
        height: rect.height.saturating_sub(2),
    };
    let text = Text::from(vec![
        Line::from(Span::styled(
            if all {
                format!("El script contiene una sentencia «{reason}».")
            } else {
                format!("La consulta es «{reason}».")
            },
            Style::default().fg(YELLOW).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            truncate(&one_line(sql), inner.width as usize),
            Style::default().fg(MUTED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "Enter / y ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("ejecutar   ", Style::default().fg(DIM)),
            Span::styled("Esc / n ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled("cancelar", Style::default().fg(DIM)),
        ]),
    ]);
    f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
}

fn draw_path(f: &mut Frame, area: Rect, state: &crate::app::PathState) {
    let rect = centered(area, 74, 8);
    f.render_widget(Clear, rect);
    f.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT))
            .title(Span::styled(
                format!(" {} ", state.title),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )),
        rect,
    );
    let inner = Rect {
        x: rect.x + 2,
        y: rect.y + 1,
        width: rect.width.saturating_sub(4),
        height: rect.height.saturating_sub(2),
    };
    let prompt = match state.action {
        crate::app::PathAction::Open => "Ruta del archivo a abrir:",
        crate::app::PathAction::Save => "Ruta donde guardar:",
    };
    let text = Text::from(vec![
        Line::from(Span::styled(prompt, Style::default().fg(MUTED))),
        Line::from(""),
        Line::from(vec![
            Span::styled("› ", Style::default().fg(ACCENT)),
            Span::styled(state.value.clone(), Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(ACCENT)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "Enter ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("aceptar   ", Style::default().fg(DIM)),
            Span::styled(
                "Esc ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("cancelar   ·   admite ~/ruta.sql · Ctrl+U borrar", Style::default().fg(DIM)),
        ]),
    ]);
    f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
}

fn draw_form(f: &mut Frame, area: Rect, form: &crate::app::FormState) {
    let rect = centered(area, 78, 11);
    f.render_widget(Clear, rect);
    let title = if form.editing.is_some() {
        " Editar conexión "
    } else {
        " Nueva conexión "
    };
    f.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ACCENT))
            .title(Span::styled(
                title,
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )),
        rect,
    );
    let inner = Rect {
        x: rect.x + 2,
        y: rect.y + 1,
        width: rect.width.saturating_sub(4),
        height: rect.height.saturating_sub(2),
    };

    let labels = crate::app::FormState::LABELS;
    let label_width = labels.iter().map(|l| l.chars().count()).max().unwrap_or(10) + 2;
    let mut lines: Vec<Line> = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        let focused = i == form.focus;
        let value = &form.fields[i];
        let shown = if i == 2 {
            value.clone()
        } else {
            value.clone()
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}{:<label_width$}", if focused { "▸ " } else { "  " }, label),
                if focused {
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(MUTED)
                },
            ),
            Span::styled(
                shown,
                if focused {
                    Style::default().fg(Color::White)
                } else {
                    Style::default().fg(MUTED)
                },
            ),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  ejemplos:  postgres://user@127.0.0.1:5432/midb   ·   sqlite:///ruta/fichero.db",
        Style::default().fg(DIM),
    )));
    lines.push(Line::from(vec![
        Span::styled("  Tab", Style::default().fg(ACCENT)),
        Span::styled(" siguiente campo   ", Style::default().fg(DIM)),
        Span::styled("Enter", Style::default().fg(ACCENT)),
        Span::styled(" guardar   ", Style::default().fg(DIM)),
        Span::styled("Esc", Style::default().fg(ACCENT)),
        Span::styled(" cancelar", Style::default().fg(DIM)),
    ]));
    f.render_widget(Paragraph::new(lines), inner);

    let label_str = labels[form.focus];
    let x = inner.x as usize + 2 + label_width + form.fields[form.focus].chars().count();
    let y = inner.y as usize + form.focus;
    let max_x = (inner.x + inner.width).saturating_sub(1) as usize;
    f.set_cursor_position(Position::new(
        x.min(max_x) as u16,
        y.min((inner.y + inner.height).saturating_sub(1) as usize) as u16,
    ));
    let _ = label_str;
}

fn prefixed_lines(text: &str, prefix: &str, style: Style) -> Vec<Line<'static>> {
    text.lines()
        .map(|line| Line::from(Span::styled(format!("{prefix}{line}"), style)))
        .collect()
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    if width <= 1 {
        return "…".to_string();
    }
    let mut s: String = text.chars().take(width - 1).collect();
    s.push('…');
    s
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 {
        one
    } else {
        many
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(text)
        .trim()
        .to_string()
}

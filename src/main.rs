use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
    Terminal,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::stdout, process::Command};

#[derive(Serialize, Deserialize, Clone, Debug)]
struct CommandItem {
    name: String,
    r#type: String, // "url" or "exec"
    target: Option<String>,
    command: Option<String>,
    args: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Debug)]
struct Config {
    commands: Vec<CommandItem>,
}

struct App {
    config: Config,
    filter_text: String,
    selected_index: usize,
    status_message: Option<String>,
}

impl App {
    fn new() -> Self {
        let config = match fs::read_to_string("config.json") {
            Ok(content) => {
                serde_json::from_str(&content).unwrap_or_else(|_| Self::default_config())
            }
            Err(_) => Self::default_config(),
        };

        Self {
            config,
            filter_text: String::new(),
            selected_index: 0,
            status_message: None,
        }
    }

    fn default_config() -> Config {
        Config {
            commands: vec![
                CommandItem {
                    name: String::from("Open Google"),
                    r#type: String::from("url"),
                    target: Some(String::from("https://www.google.com")),
                    command: None,
                    args: None,
                },
                CommandItem {
                    name: String::from("Git Status"),
                    r#type: String::from("exec"),
                    target: None,
                    command: Some(String::from("git")),
                    args: Some(vec![String::from("status")]),
                },
            ],
        }
    }

    fn filtered_commands(&self) -> Vec<(usize, &CommandItem)> {
        self.config
            .commands
            .iter()
            .enumerate()
            .filter(|(_, cmd)| {
                self.filter_text.is_empty()
                    || cmd
                        .name
                        .to_lowercase()
                        .contains(&self.filter_text.to_lowercase())
            })
            .collect()
    }
}

fn execute_item(item: &CommandItem) -> Result<(), String> {
    match item.r#type.as_str() {
        "url" => {
            let target = item
                .target
                .as_deref()
                .ok_or_else(|| "URL action is missing its target".to_string())?;
            Command::new("rundll32.dll")
                .args(["url.dll,FileProtocolHandler", target])
                .spawn()
                .map_err(|error| error.to_string())?;
        }
        "exec" => {
            let command_name = item
                .command
                .as_deref()
                .ok_or_else(|| "Exec action is missing its command".to_string())?;
            let mut command = Command::new("cmd.exe");
            command
                .arg("/c")
                .arg("start")
                .arg("cmd.exe")
                .arg("/k")
                .arg(command_name);
            if let Some(args) = &item.args {
                command.args(args);
            }
            command.spawn().map_err(|error| error.to_string())?;
        }
        action_type => {
            return Err(format!("Unsupported action type: {action_type}"));
        }
    }

    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Setup terminal
    enable_raw_mode()?;
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();

    while event::poll(std::time::Duration::ZERO)? {
        event::read()?;
    }

    // Main event loop
    loop {
        terminal.draw(|f| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3), // Search box
                    Constraint::Min(5),    // List view
                    Constraint::Length(2), // Status/Help
                ])
                .split(f.area());

            // 1. Search Box
            let search_text = format!("Search: {}", app.filter_text);
            let search_widget = Paragraph::new(search_text)
                .block(Block::default().borders(Borders::ALL).title("shunskay"));
            f.render_widget(search_widget, chunks[0]);

            // 2. Filtered Command List
            let filtered = app.filtered_commands();
            let items: Vec<ListItem> = filtered
                .iter()
                .enumerate()
                .map(|(display_idx, (_, cmd))| {
                    let content = if display_idx == app.selected_index {
                        format!("> {}", cmd.name)
                    } else {
                        format!("  {}", cmd.name)
                    };
                    let style = if display_idx == app.selected_index {
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    ListItem::new(Line::from(Span::styled(content, style)))
                })
                .collect();

            let list_widget =
                List::new(items).block(Block::default().borders(Borders::ALL).title("Commands"));
            f.render_widget(list_widget, chunks[1]);

            // 3. Help Footer
            let help_text = app
                .status_message
                .as_deref()
                .unwrap_or("Type to filter | Up/Down: Navigate | Enter: Run | Esc: Quit");
            let help_widget = Paragraph::new(help_text).style(Style::default().fg(Color::DarkGray));
            f.render_widget(help_widget, chunks[2]);
        })?;

        // Handle input events
        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != event::KeyEventKind::Press {
                    continue;
                }

                let filtered = app.filtered_commands();
                match key.code {
                    KeyCode::Esc => {
                        break;
                    }
                    KeyCode::Down => {
                        if !filtered.is_empty() {
                            app.selected_index = (app.selected_index + 1) % filtered.len();
                        }
                    }
                    KeyCode::Up => {
                        if !filtered.is_empty() {
                            app.selected_index =
                                (app.selected_index + filtered.len() - 1) % filtered.len();
                        }
                    }
                    KeyCode::Enter => {
                        if let Some(item) = filtered
                            .get(app.selected_index)
                            .map(|(_, command)| (**command).clone())
                        {
                            let name = item.name.clone();
                            app.status_message = Some(match execute_item(&item) {
                                Ok(()) => format!("Started: {name}"),
                                Err(error) => format!("Could not start {name}: {error}"),
                            });
                        }
                    }
                    KeyCode::Backspace => {
                        app.filter_text.pop();
                        app.selected_index = 0;
                        app.status_message = None;
                    }
                    KeyCode::Char(c) => {
                        app.filter_text.push(c);
                        app.selected_index = 0;
                        app.status_message = None;
                    }
                    _ => {}
                }
            }
        }
    }

    // Restore terminal
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    Ok(())
}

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
use serde::Deserialize;
use serde_json::Value;
use std::{
    env, fs,
    io::{self, Stdout},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct CommandItem {
    name: String,
    action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Url { target: String },
    Exec { command: String, args: Vec<String> },
    Shell { command: String, args: Vec<String> },
}

#[derive(Debug)]
struct Config {
    commands: Vec<CommandItem>,
}

#[derive(Deserialize)]
struct RawConfig {
    commands: Vec<Value>,
}

#[derive(Deserialize)]
struct RawCommand {
    name: String,
    #[serde(rename = "type")]
    action_type: String,
    target: Option<String>,
    command: Option<String>,
    args: Option<Vec<String>>,
}

struct ConfigLoad {
    config: Config,
    warnings: Vec<String>,
}

impl ConfigLoad {
    fn status_message(&self) -> Option<String> {
        let first = self.warnings.first()?;
        let remaining = self.warnings.len() - 1;
        let suffix = if remaining == 0 {
            String::new()
        } else {
            format!(" (+{remaining} more)")
        };
        Some(format!("Config warning: {first}{suffix}"))
    }
}

impl Config {
    fn default_config() -> Self {
        Self {
            commands: vec![
                CommandItem {
                    name: String::from("Open Google"),
                    action: Action::Url {
                        target: String::from("https://www.google.com"),
                    },
                },
                CommandItem {
                    name: String::from("Git Status"),
                    action: Action::Shell {
                        command: String::from("git"),
                        args: vec![String::from("status")],
                    },
                },
            ],
        }
    }
}

fn parse_config(content: &str) -> Result<(Config, Vec<String>), String> {
    let raw_config: RawConfig =
        serde_json::from_str(content).map_err(|error| format!("invalid JSON: {error}"))?;
    let mut commands = Vec::new();
    let mut warnings = Vec::new();

    for (index, value) in raw_config.commands.into_iter().enumerate() {
        let command = match serde_json::from_value::<RawCommand>(value) {
            Ok(command) => command,
            Err(error) => {
                warnings.push(format!("command {} skipped: {error}", index + 1));
                continue;
            }
        };

        let name = command.name.trim();
        if name.is_empty() {
            warnings.push(format!("command {} skipped: name is empty", index + 1));
            continue;
        }

        let action = match command.action_type.as_str() {
            "url" => match command.target.filter(|target| !target.trim().is_empty()) {
                Some(target) => Action::Url { target },
                None => {
                    warnings.push(format!(
                        "command {} skipped: URL action requires a target",
                        index + 1
                    ));
                    continue;
                }
            },
            "exec" => match command.command.filter(|value| !value.trim().is_empty()) {
                Some(command_name) => Action::Exec {
                    command: command_name,
                    args: command.args.unwrap_or_default(),
                },
                None => {
                    warnings.push(format!(
                        "command {} skipped: exec action requires a command",
                        index + 1
                    ));
                    continue;
                }
            },
            "shell" => match command.command.filter(|value| !value.trim().is_empty()) {
                Some(command_name) => Action::Shell {
                    command: command_name,
                    args: command.args.unwrap_or_default(),
                },
                None => {
                    warnings.push(format!(
                        "command {} skipped: shell action requires a command",
                        index + 1
                    ));
                    continue;
                }
            },
            action_type => {
                warnings.push(format!(
                    "command {} skipped: unsupported type '{action_type}'",
                    index + 1
                ));
                continue;
            }
        };

        commands.push(CommandItem {
            name: name.to_string(),
            action,
        });
    }

    if commands.is_empty() {
        let reason = if warnings.is_empty() {
            "configuration contains no commands".to_string()
        } else {
            format!("no valid commands ({})", warnings.join("; "))
        };
        return Err(reason);
    }

    Ok((Config { commands }, warnings))
}

fn config_candidates(
    executable: Option<&Path>,
    current_dir: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let paths = [
        executable
            .and_then(Path::parent)
            .map(|directory| directory.join("config.json")),
        current_dir.map(|directory| directory.join("config.json")),
        home_dir.map(|directory| directory.join(".shunskay").join("config.json")),
    ];

    for path in paths.into_iter().flatten() {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }

    candidates
}

fn load_config(paths: impl IntoIterator<Item = PathBuf>) -> ConfigLoad {
    let mut warnings = Vec::new();

    for path in paths {
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                warnings.push(format!("{} could not be read: {error}", path.display()));
                continue;
            }
        };

        match parse_config(&content) {
            Ok((config, mut parse_warnings)) => {
                warnings.append(&mut parse_warnings);
                return ConfigLoad { config, warnings };
            }
            Err(error) => warnings.push(format!("{}: {error}", path.display())),
        }
    }

    ConfigLoad {
        config: Config::default_config(),
        warnings,
    }
}

fn load_config_from_environment() -> ConfigLoad {
    let executable = env::current_exe().ok();
    let current_dir = env::current_dir().ok();
    let home_dir = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from);
    let candidates = config_candidates(
        executable.as_deref(),
        current_dir.as_deref(),
        home_dir.as_deref(),
    );
    load_config(candidates)
}

struct App {
    config: Config,
    filter_text: String,
    selected_index: usize,
    status_message: Option<String>,
}

enum AppEvent {
    Continue,
    Quit,
    Run(CommandItem),
}

impl App {
    fn new() -> Self {
        let loaded = load_config_from_environment();
        let status_message = loaded.status_message();

        Self {
            config: loaded.config,
            filter_text: String::new(),
            selected_index: 0,
            status_message,
        }
    }

    fn filtered_commands(&self) -> Vec<(usize, &CommandItem)> {
        let query = self.filter_text.to_lowercase();
        self.config
            .commands
            .iter()
            .enumerate()
            .filter(|(_, cmd)| query.is_empty() || cmd.name.to_lowercase().contains(&query))
            .collect()
    }

    fn move_selection(&mut self, down: bool) {
        let command_count = self.filtered_commands().len();
        if command_count == 0 {
            self.selected_index = 0;
            return;
        }

        let selected_index = self.selected_index.min(command_count - 1);
        self.selected_index = if down {
            if selected_index == command_count - 1 {
                0
            } else {
                selected_index + 1
            }
        } else if selected_index == 0 {
            command_count - 1
        } else {
            selected_index - 1
        };
    }

    fn handle_key(&mut self, key: KeyCode) -> AppEvent {
        match key {
            KeyCode::Esc => AppEvent::Quit,
            KeyCode::Down => {
                self.move_selection(true);
                AppEvent::Continue
            }
            KeyCode::Up => {
                self.move_selection(false);
                AppEvent::Continue
            }
            KeyCode::Enter => self
                .filtered_commands()
                .get(self.selected_index)
                .map(|(_, command)| AppEvent::Run((*command).clone()))
                .unwrap_or(AppEvent::Continue),
            KeyCode::Backspace => {
                self.filter_text.pop();
                self.selected_index = 0;
                self.status_message = None;
                AppEvent::Continue
            }
            KeyCode::Char(character) => {
                self.filter_text.push(character);
                self.selected_index = 0;
                self.status_message = None;
                AppEvent::Continue
            }
            _ => AppEvent::Continue,
        }
    }
}

struct CommandSpec {
    program: String,
    args: Vec<String>,
}

fn command_spec(action: &Action) -> CommandSpec {
    match action {
        Action::Url { target } => CommandSpec {
            program: String::from("rundll32.dll"),
            args: vec![String::from("url.dll,FileProtocolHandler"), target.clone()],
        },
        Action::Exec { command, args } => CommandSpec {
            program: command.clone(),
            args: args.clone(),
        },
        Action::Shell { command, args } => {
            let mut command_args = vec![
                String::from("/c"),
                String::from("start"),
                String::new(),
                String::from("cmd.exe"),
                String::from("/k"),
                command.clone(),
            ];
            command_args.extend(args.iter().cloned());
            CommandSpec {
                program: String::from("cmd.exe"),
                args: command_args,
            }
        }
    }
}

fn execute_item(item: &CommandItem) -> Result<(), String> {
    let spec = command_spec(&item.action);
    Command::new(spec.program)
        .args(spec.args)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

struct TerminalSession {
    terminal: TuiTerminal,
    raw_mode_enabled: bool,
    alternate_screen_enabled: bool,
    restored: bool,
}

impl TerminalSession {
    fn new() -> io::Result<Self> {
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        let mut session = Self {
            terminal,
            raw_mode_enabled: false,
            alternate_screen_enabled: false,
            restored: false,
        };

        session.raw_mode_enabled = true;
        enable_raw_mode()?;
        session.alternate_screen_enabled = true;
        execute!(session.terminal.backend_mut(), EnterAlternateScreen)?;
        Ok(session)
    }

    fn terminal_mut(&mut self) -> &mut TuiTerminal {
        &mut self.terminal
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }

        let mut errors = Vec::new();
        if self.raw_mode_enabled {
            match disable_raw_mode() {
                Ok(()) => self.raw_mode_enabled = false,
                Err(error) => errors.push(format!("could not disable raw mode: {error}")),
            }
        }
        if self.alternate_screen_enabled {
            match execute!(self.terminal.backend_mut(), LeaveAlternateScreen) {
                Ok(()) => self.alternate_screen_enabled = false,
                Err(error) => errors.push(format!("could not leave alternate screen: {error}")),
            }
        }
        if let Err(error) = self.terminal.show_cursor() {
            errors.push(format!("could not show cursor: {error}"));
        }

        if errors.is_empty() {
            self.restored = true;
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::Other, errors.join("; ")))
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            eprintln!("Warning: terminal cleanup failed: {error}");
        }
    }
}

fn run_tui(terminal: &mut TuiTerminal, app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }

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
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != event::KeyEventKind::Press {
                    continue;
                }

                match app.handle_key(key.code) {
                    AppEvent::Quit => return Ok(()),
                    AppEvent::Run(item) => {
                        let name = item.name.clone();
                        app.status_message = Some(match execute_item(&item) {
                            Ok(()) => format!("Started: {name}"),
                            Err(error) => format!("Could not start {name}: {error}"),
                        });
                    }
                    AppEvent::Continue => {}
                }
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = App::new();
    let mut session = TerminalSession::new()?;
    let run_result = run_tui(session.terminal_mut(), &mut app);
    let restore_result = session.restore();

    match (run_result, restore_result) {
        (Err(run_error), Err(restore_error)) => Err(io::Error::new(
            io::ErrorKind::Other,
            format!("{run_error}; terminal restoration also failed: {restore_error}"),
        )
        .into()),
        (Err(run_error), _) => Err(run_error),
        (Ok(()), Err(restore_error)) => Err(restore_error.into()),
        (Ok(()), Ok(())) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            for _ in 0..100 {
                let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path =
                    env::temp_dir().join(format!("shunskay-test-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create test directory: {error}"),
                }
            }
            panic!("could not create a unique test directory");
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!(
                    "could not remove test directory {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    fn write_named_config(path: &Path, name: &str) {
        fs::write(
            path,
            format!(
                r#"{{"commands":[{{"name":"{name}","type":"url","target":"https://example.com"}}]}}"#
            ),
        )
        .unwrap();
    }

    #[test]
    fn config_paths_are_ordered_and_deduplicated() {
        let root = PathBuf::from(r"C:\test");
        let exe = root.join("bin").join("shunskay.exe");
        let cwd = root.join("bin");
        let home = root.join("home");

        assert_eq!(
            config_candidates(Some(&exe), Some(&cwd), Some(&home)),
            vec![
                root.join("bin").join("config.json"),
                root.join("home").join(".shunskay").join("config.json"),
            ]
        );
    }

    #[test]
    fn config_parser_skips_invalid_entries_and_defaults_action_args() {
        let content = r#"
        {
            "commands": [
                {"name":"Site","type":"url","target":"https://example.com"},
                {"name":"Notepad","type":"exec","command":"notepad"},
                {"name":"Git","type":"shell","command":"git"},
                {"name":"Bad type","type":"other"},
                {"name":"Missing URL","type":"url"},
                {"type":"exec","command":"git"}
            ]
        }"#;

        let (config, warnings) = parse_config(content).unwrap();
        assert_eq!(config.commands.len(), 3);
        assert_eq!(
            config.commands[1].action,
            Action::Exec {
                command: "notepad".to_string(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            config.commands[2].action,
            Action::Shell {
                command: "git".to_string(),
                args: Vec::new(),
            }
        );
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn malformed_preferred_config_falls_through_to_next_path() {
        let root = TestDirectory::new();
        let exe_dir = root.0.join("exe");
        let current_dir = root.0.join("work");
        let home_dir = root.0.join("home");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&current_dir).unwrap();
        fs::create_dir_all(&home_dir).unwrap();
        fs::write(exe_dir.join("config.json"), "{bad json").unwrap();
        write_named_config(&current_dir.join("config.json"), "Working directory");
        fs::create_dir_all(home_dir.join(".shunskay")).unwrap();
        write_named_config(
            &home_dir.join(".shunskay").join("config.json"),
            "Home config",
        );

        let executable = exe_dir.join("shunskay.exe");
        let paths = config_candidates(Some(&executable), Some(&current_dir), Some(&home_dir));
        let loaded = load_config(paths);

        assert_eq!(loaded.config.commands[0].name, "Working directory");
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.status_message().unwrap().contains("invalid JSON"));
    }

    #[test]
    fn missing_or_invalid_configs_fall_back_to_defaults() {
        let root = TestDirectory::new();
        let invalid_path = root.0.join("config.json");
        fs::write(&invalid_path, r#"{"commands":[]}"#).unwrap();

        let loaded = load_config([invalid_path]);
        assert_eq!(loaded.config.commands.len(), 2);
        assert!(loaded.status_message().is_some());

        let missing = load_config([root.0.join("missing.json")]);
        assert_eq!(missing.config.commands.len(), 2);
        assert!(missing.warnings.is_empty());
    }

    #[test]
    fn filtering_and_navigation_handle_case_and_empty_results() {
        let mut app = App {
            config: Config::default_config(),
            filter_text: "gIt".to_string(),
            selected_index: 0,
            status_message: None,
        };
        assert_eq!(app.filtered_commands()[0].1.name, "Git Status");

        app.filter_text = "no match".to_string();
        app.selected_index = 7;
        app.move_selection(true);
        assert_eq!(app.selected_index, 0);
        assert!(app.filtered_commands().is_empty());
    }

    #[test]
    fn selection_wraps_in_both_directions() {
        let mut app = App {
            config: Config::default_config(),
            filter_text: String::new(),
            selected_index: 0,
            status_message: None,
        };

        app.move_selection(false);
        assert_eq!(app.selected_index, 1);
        app.move_selection(true);
        assert_eq!(app.selected_index, 0);
    }

    #[test]
    fn keyboard_events_filter_run_quit_and_handle_empty_results() {
        let mut app = App {
            config: Config::default_config(),
            filter_text: String::new(),
            selected_index: 0,
            status_message: None,
        };

        assert!(matches!(app.handle_key(KeyCode::Up), AppEvent::Continue));
        assert_eq!(app.selected_index, 1);
        assert!(matches!(app.handle_key(KeyCode::Down), AppEvent::Continue));
        assert_eq!(app.selected_index, 0);

        assert!(matches!(
            app.handle_key(KeyCode::Char('g')),
            AppEvent::Continue
        ));
        assert!(matches!(
            app.handle_key(KeyCode::Char('i')),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "gi");
        assert_eq!(app.selected_index, 0);
        assert!(matches!(
            app.handle_key(KeyCode::Enter),
            AppEvent::Run(CommandItem { name, .. }) if name == "Git Status"
        ));
        assert!(matches!(
            app.handle_key(KeyCode::Backspace),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "g");
        assert_eq!(app.selected_index, 0);

        assert!(matches!(
            app.handle_key(KeyCode::Char('z')),
            AppEvent::Continue
        ));
        assert!(matches!(app.handle_key(KeyCode::Enter), AppEvent::Continue));
        assert!(matches!(app.handle_key(KeyCode::Esc), AppEvent::Quit));
    }

    #[test]
    fn action_types_build_distinct_process_specs() {
        let direct = command_spec(&Action::Exec {
            command: String::from("C:\\Program Files\\Editor\\editor.exe"),
            args: vec![String::from("project folder")],
        });
        assert_eq!(direct.program, r"C:\Program Files\Editor\editor.exe");
        assert_eq!(direct.args, vec!["project folder"]);

        let shell = command_spec(&Action::Shell {
            command: String::from("git"),
            args: vec![String::from("status")],
        });
        assert_eq!(shell.program, "cmd.exe");
        assert_eq!(
            shell.args,
            vec!["/c", "start", "", "cmd.exe", "/k", "git", "status"]
        );

        let url = command_spec(&Action::Url {
            target: String::from("https://example.com"),
        });
        assert_eq!(url.program, "rundll32.dll");
        assert_eq!(
            url.args,
            vec!["url.dll,FileProtocolHandler", "https://example.com"]
        );
    }
}

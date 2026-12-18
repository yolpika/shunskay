use crate::{
    action,
    config::{load_from_environment, CommandItem, Config},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;

pub(crate) struct App {
    config: Config,
    filter_text: String,
    selected_index: usize,
    status_message: Option<String>,
}

pub(crate) enum AppEvent {
    Continue,
    Hide,
    Quit,
    InvalidInvocation(String),
    Run(CommandItem, HashMap<String, String>),
}

impl App {
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Self {
            config: load_from_environment()?,
            filter_text: String::new(),
            selected_index: 0,
            status_message: None,
        })
    }

    pub(crate) fn filtered_commands(&self) -> Vec<&CommandItem> {
        let query = command_query(&self.filter_text).to_lowercase();
        self.config
            .commands
            .iter()
            .filter(|command| query.is_empty() || command.name.to_lowercase().contains(&query))
            .collect()
    }

    pub(crate) fn filter_text(&self) -> &str {
        &self.filter_text
    }

    pub(crate) fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub(crate) fn status_message(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    pub(crate) fn set_status_message(&mut self, message: String) {
        self.status_message = Some(message);
    }

    pub(crate) fn clear_search(&mut self) {
        self.filter_text.clear();
        self.selected_index = 0;
    }

    pub(crate) fn input_suggestion(&self) -> Option<String> {
        self.command_completion_suggestion()
            .or_else(|| self.parameter_suggestion())
    }

    fn command_completion_suggestion(&self) -> Option<String> {
        let (query, parameter_text) = invocation_parts(&self.filter_text);
        if query.is_empty() || !parameter_text.is_empty() {
            return None;
        }

        let commands = self.filtered_commands();
        let [command] = commands.as_slice() else {
            return None;
        };
        if self.selected_index != 0 {
            return None;
        }

        let suffix = command_name_suffix(&command.name, query)?;
        (!suffix.is_empty()).then_some(suffix)
    }

    pub(crate) fn parameter_suggestion(&self) -> Option<String> {
        let (query, parameter_text) = invocation_parts(&self.filter_text);
        let commands = self.filtered_commands();
        let command = commands.get(self.selected_index)?;
        if !command.name.eq_ignore_ascii_case(query) {
            return None;
        }

        let names = action::parameter_names(&command.action).ok()?;
        if names.is_empty() {
            return None;
        }

        let parameters = parse_parameters(parameter_text).ok()?;
        if parameters
            .keys()
            .any(|parameter| !names.iter().any(|name| name == parameter))
        {
            return None;
        }

        names
            .iter()
            .find(|name| !parameters.contains_key(name.as_str()))
            .map(|name| format!(" --{name}="))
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

    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> AppEvent {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('q' | 'Q'))
        {
            return AppEvent::Quit;
        }

        match key.code {
            KeyCode::Esc => AppEvent::Hide,
            KeyCode::Tab => {
                if let Some(suggestion) = self.input_suggestion() {
                    self.filter_text.push_str(&suggestion);
                    self.status_message = None;
                }
                AppEvent::Continue
            }
            KeyCode::Down => {
                self.move_selection(true);
                AppEvent::Continue
            }
            KeyCode::Up => {
                self.move_selection(false);
                AppEvent::Continue
            }
            KeyCode::Enter => {
                let (query, parameter_text) = invocation_parts(&self.filter_text);
                let parameters = match parse_parameters(parameter_text) {
                    Ok(parameters) => parameters,
                    Err(error) => return AppEvent::InvalidInvocation(error),
                };
                if !parameters.is_empty() && query.trim().is_empty() {
                    return AppEvent::InvalidInvocation(
                        "enter a command name before its parameters".to_string(),
                    );
                }
                self.filtered_commands()
                    .get(self.selected_index)
                    .map(|command| AppEvent::Run((*command).clone(), parameters))
                    .unwrap_or(AppEvent::Continue)
            }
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

fn command_name_suffix<'a>(command_name: &'a str, query: &str) -> Option<String> {
    let mut command_chars = command_name.char_indices();
    let mut suffix_start = 0;

    for query_character in query.chars() {
        let (index, command_character) = command_chars.next()?;
        if !command_character.eq_ignore_ascii_case(&query_character) {
            return None;
        }
        suffix_start = index + command_character.len_utf8();
    }

    Some(command_name[suffix_start..].to_string())
}

fn command_query(input: &str) -> &str {
    invocation_parts(input).0
}

fn invocation_parts(input: &str) -> (&str, &str) {
    let separator = if input.starts_with("--") {
        Some(0)
    } else {
        input.find(" --").map(|index| index + 1)
    };

    match separator {
        Some(index) => (input[..index].trim_end(), &input[index..]),
        None => (input, ""),
    }
}

fn parse_parameters(input: &str) -> Result<HashMap<String, String>, String> {
    let mut parameters = HashMap::new();
    for argument in parameter_tokens(input)? {
        let Some(argument) = argument.strip_prefix("--") else {
            return Err(format!("expected --name=value, got '{argument}'"));
        };
        let Some((name, value)) = argument.split_once('=') else {
            return Err(format!("expected --name=value, got '--{argument}'"));
        };
        if !valid_parameter_name(name) {
            return Err(format!("invalid parameter name '{name}'"));
        }
        if value.is_empty() {
            return Err(format!("parameter '{name}' has an empty value"));
        }
        if parameters
            .insert(name.to_string(), value.to_string())
            .is_some()
        {
            return Err(format!("parameter '{name}' was specified more than once"));
        }
    }
    Ok(parameters)
}

fn parameter_tokens(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut in_quotes = false;
    let mut token_started = false;

    for character in input.chars() {
        match character {
            '"' => {
                in_quotes = !in_quotes;
                token_started = true;
            }
            character if character.is_whitespace() && !in_quotes => {
                if token_started {
                    tokens.push(std::mem::take(&mut token));
                    token_started = false;
                }
            }
            character => {
                token.push(character);
                token_started = true;
            }
        }
    }

    if in_quotes {
        return Err("parameter value has an unclosed quote".to_string());
    }
    if token_started {
        tokens.push(token);
    }
    Ok(tokens)
}

fn valid_parameter_name(name: &str) -> bool {
    let mut characters = name.chars();
    matches!(characters.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Action;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn test_app() -> App {
        App {
            config: Config {
                commands: vec![
                    CommandItem {
                        name: "Open Google".to_string(),
                        action: Action::Url {
                            target: "https://www.google.com".to_string(),
                        },
                    },
                    CommandItem {
                        name: "Git Status".to_string(),
                        action: Action::Shell {
                            command: "git".to_string(),
                            args: vec!["status".to_string()],
                        },
                    },
                ],
            },
            filter_text: String::new(),
            selected_index: 0,
            status_message: None,
        }
    }

    fn parameter_test_app() -> App {
        App {
            config: Config {
                commands: vec![
                    CommandItem {
                        name: "Open chapters".to_string(),
                        action: Action::Url {
                            target: "https://example.com/{workId}/{episodeId}".to_string(),
                        },
                    },
                    CommandItem {
                        name: "Open chapters archive".to_string(),
                        action: Action::Exec {
                            command: "python".to_string(),
                            args: vec!["{path}".to_string(), "--format={format}".to_string()],
                        },
                    },
                    CommandItem {
                        name: "Git Status".to_string(),
                        action: Action::Shell {
                            command: "git".to_string(),
                            args: vec!["status".to_string()],
                        },
                    },
                ],
            },
            filter_text: String::new(),
            selected_index: 0,
            status_message: None,
        }
    }

    #[test]
    fn filtering_is_case_insensitive_and_empty_results_reset_selection() {
        let mut app = test_app();
        app.filter_text = "gIt".to_string();
        assert_eq!(app.filtered_commands()[0].name, "Git Status");

        app.filter_text = "no match".to_string();
        app.selected_index = 7;
        app.move_selection(true);
        assert_eq!(app.selected_index, 0);
        assert!(app.filtered_commands().is_empty());
    }

    #[test]
    fn selection_wraps_in_both_directions() {
        let mut app = test_app();

        app.move_selection(false);
        assert_eq!(app.selected_index, 1);
        app.move_selection(true);
        assert_eq!(app.selected_index, 0);
    }

    #[test]
    fn keyboard_events_filter_run_quit_and_handle_empty_results() {
        let mut app = test_app();

        assert!(matches!(
            app.handle_key(key(KeyCode::Up)),
            AppEvent::Continue
        ));
        assert_eq!(app.selected_index, 1);
        assert!(matches!(
            app.handle_key(key(KeyCode::Down)),
            AppEvent::Continue
        ));
        assert_eq!(app.selected_index, 0);

        assert!(matches!(
            app.handle_key(key(KeyCode::Char('g'))),
            AppEvent::Continue
        ));
        assert!(matches!(
            app.handle_key(key(KeyCode::Char('i'))),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "gi");
        assert_eq!(app.selected_index, 0);
        assert!(matches!(
            app.handle_key(key(KeyCode::Enter)),
            AppEvent::Run(CommandItem { name, .. }, _) if name == "Git Status"
        ));
        assert!(matches!(
            app.handle_key(key(KeyCode::Backspace)),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "g");
        assert_eq!(app.selected_index, 0);

        assert!(matches!(
            app.handle_key(key(KeyCode::Char('z'))),
            AppEvent::Continue
        ));
        assert!(matches!(
            app.handle_key(key(KeyCode::Enter)),
            AppEvent::Continue
        ));
        assert!(matches!(app.handle_key(key(KeyCode::Esc)), AppEvent::Hide));
        assert!(matches!(
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)),
            AppEvent::Quit
        ));
    }

    #[test]
    fn clearing_search_resets_the_filter_and_selection() {
        let mut app = test_app();
        app.filter_text = "Git Status".to_string();
        app.selected_index = 1;

        app.clear_search();

        assert!(app.filter_text().is_empty());
        assert_eq!(app.selected_index(), 0);
    }

    #[test]
    fn invocation_parameters_do_not_affect_command_filtering() {
        let mut app = test_app();
        app.filter_text = "Open Google --pid=page1".to_string();

        assert_eq!(app.filtered_commands()[0].name, "Open Google");
        assert!(matches!(
            app.handle_key(key(KeyCode::Enter)),
            AppEvent::Run(_, parameters) if parameters.get("pid").map(String::as_str) == Some("page1")
        ));
    }

    #[test]
    fn invocation_rejects_malformed_and_duplicate_parameters() {
        assert!(parse_parameters("--pid")
            .unwrap_err()
            .contains("--name=value"));
        assert!(parse_parameters("--pid=one --pid=two")
            .unwrap_err()
            .contains("more than once"));
        assert!(parse_parameters("--pid=")
            .unwrap_err()
            .contains("empty value"));
    }

    #[test]
    fn invocation_supports_quoted_values_with_spaces() {
        let parameters = parse_parameters(r#"--query="rust programming""#).unwrap();
        assert_eq!(
            parameters.get("query").map(String::as_str),
            Some("rust programming")
        );
        assert!(parse_parameters(r#"--query="unfinished"#)
            .unwrap_err()
            .contains("unclosed quote"));
    }

    #[test]
    fn parameter_suggestion_requires_the_highlighted_command_name() {
        let mut app = parameter_test_app();

        app.filter_text = "Open chap".to_string();
        assert_eq!(app.parameter_suggestion(), None);

        app.filter_text = "Open chapters".to_string();
        assert_eq!(app.parameter_suggestion().as_deref(), Some(" --workId="));

        app.move_selection(true);
        assert_eq!(app.parameter_suggestion(), None);
        app.move_selection(false);
        assert_eq!(app.parameter_suggestion().as_deref(), Some(" --workId="));
    }

    #[test]
    fn parameter_suggestion_advances_for_url_and_exec_and_ignores_shell() {
        let mut app = parameter_test_app();

        app.filter_text = "Open chapters --workId=123".to_string();
        assert_eq!(app.parameter_suggestion().as_deref(), Some(" --episodeId="));

        app.filter_text = "Open chapters --workId=123 --episodeId=456".to_string();
        assert_eq!(app.parameter_suggestion(), None);

        app.filter_text = "Open chapters archive".to_string();
        app.selected_index = 0;
        assert_eq!(app.parameter_suggestion().as_deref(), Some(" --path="));

        app.filter_text = "Open chapters archive --path=input.csv".to_string();
        assert_eq!(app.parameter_suggestion().as_deref(), Some(" --format="));

        app.filter_text = "Git Status".to_string();
        app.selected_index = 0;
        assert_eq!(app.parameter_suggestion(), None);
    }

    #[test]
    fn tab_accepts_the_parameter_suggestion() {
        let mut app = parameter_test_app();
        app.filter_text = "Open chapters".to_string();

        assert!(matches!(
            app.handle_key(key(KeyCode::Tab)),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "Open chapters --workId=");
        assert_eq!(app.parameter_suggestion(), None);
    }

    #[test]
    fn command_completion_appears_only_for_a_unique_prefix_match() {
        let mut app = parameter_test_app();

        app.filter_text = "Open chapters ar".to_string();
        assert_eq!(app.input_suggestion().as_deref(), Some("chive"));

        app.filter_text = "chap".to_string();
        assert_eq!(app.input_suggestion(), None);

        app.filter_text = "archive".to_string();
        assert_eq!(app.input_suggestion(), None);

        app.filter_text = "Open chapters ar --path=file".to_string();
        assert_eq!(app.input_suggestion(), None);
    }

    #[test]
    fn tab_completes_command_name_before_suggesting_its_parameters() {
        let mut app = parameter_test_app();
        app.filter_text = "Open chapters ar".to_string();

        assert!(matches!(
            app.handle_key(key(KeyCode::Tab)),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "Open chapters archive");
        assert_eq!(app.input_suggestion().as_deref(), Some(" --path="));

        assert!(matches!(
            app.handle_key(key(KeyCode::Tab)),
            AppEvent::Continue
        ));
        assert_eq!(app.filter_text, "Open chapters archive --path=");
    }

    #[test]
    fn command_completion_is_case_insensitive_and_preserves_non_ascii_names() {
        let mut app = parameter_test_app();
        app.filter_text = "open chapters ar".to_string();
        assert_eq!(app.input_suggestion().as_deref(), Some("chive"));

        app.config.commands = vec![CommandItem {
            name: "検索 ファイル".to_string(),
            action: Action::Url {
                target: "https://example.com/{id}".to_string(),
            },
        }];
        app.filter_text = "検索 ".to_string();
        assert_eq!(app.input_suggestion().as_deref(), Some("ファイル"));
    }
}

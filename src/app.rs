use crate::config::{load_from_environment, CommandItem, Config};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
    Run(CommandItem),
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
        let query = self.filter_text.to_lowercase();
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
                .map(|command| AppEvent::Run((*command).clone()))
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
            AppEvent::Run(CommandItem { name, .. }) if name == "Git Status"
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
}

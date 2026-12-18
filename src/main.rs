mod action;
mod app;
mod config;
mod platform;
mod ui;

use app::{App, AppEvent};
use crossterm::event::{self, Event};
use crossterm::{
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    io::{self, Stdout},
    time::Duration,
};

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

fn discard_pending_input() -> io::Result<()> {
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    Ok(())
}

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

fn run_tui(
    terminal: &mut TuiTerminal,
    app: &mut App,
    resident: &platform::ResidentSession,
) -> Result<(), Box<dyn std::error::Error>> {
    discard_pending_input()?;

    let mut visible = true;
    terminal.draw(|frame| ui::draw(frame, app))?;
    resident.show();

    loop {
        if resident.close_requested() {
            return Ok(());
        }

        if visible {
            terminal.draw(|frame| ui::draw(frame, app))?;

            if event::poll(Duration::from_millis(100))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == event::KeyEventKind::Press {
                        match app.handle_key(key) {
                            AppEvent::Hide => {
                                discard_pending_input()?;
                                resident.hide();
                                visible = false;
                            }
                            AppEvent::Quit => return Ok(()),
                            AppEvent::InvalidInvocation(error) => {
                                app.set_status_message(error);
                            }
                            AppEvent::Run(item, parameters) => {
                                let name = item.name.clone();
                                let message = match action::execute(&item, &parameters) {
                                    Ok(()) => format!("Started: {name}"),
                                    Err(error) => format!("Could not start {name}: {error}"),
                                };
                                app.clear_search();
                                app.set_status_message(message);
                            }
                            AppEvent::Continue => {}
                        }
                    }
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }

        while let Some(event) = resident.try_recv() {
            match event {
                platform::VisibilityEvent::Show => {
                    if !visible {
                        discard_pending_input()?;
                    }
                    resident.show();
                    visible = true;
                }
                platform::VisibilityEvent::Toggle => {
                    if visible {
                        visible = resident.toggle();
                    } else {
                        discard_pending_input()?;
                        visible = resident.toggle();
                    }
                }
                platform::VisibilityEvent::HotkeyUnavailable(error) => {
                    app.set_status_message(format!(
                        "Ctrl+Alt+Space unavailable: {error}. Launch shunskay again to show it."
                    ));
                }
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if !std::env::args().any(|argument| argument == "--resident") {
        config::load_from_environment()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        platform::launch()?;
        return Ok(());
    }

    let mut app = App::new().map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let Some(resident) = platform::ResidentSession::start()? else {
        return Ok(());
    };
    let mut session = TerminalSession::new()?;
    let run_result = run_tui(session.terminal_mut(), &mut app, &resident);
    let restore_result = session.restore();

    let outcome = match (run_result, restore_result) {
        (Err(run_error), Err(restore_error)) => Err(io::Error::new(
            io::ErrorKind::Other,
            format!("{run_error}; terminal restoration also failed: {restore_error}"),
        )
        .into()),
        (Err(run_error), _) => Err(run_error),
        (Ok(()), Err(restore_error)) => Err(restore_error.into()),
        (Ok(()), Ok(())) => Ok(()),
    };

    if resident.close_requested() {
        let close_result = resident.acknowledge_close();
        return match (outcome, close_result) {
            (Err(run_error), Err(close_error)) => Err(io::Error::new(
                io::ErrorKind::Other,
                format!("{run_error}; console close acknowledgment failed: {close_error}"),
            )
            .into()),
            (Err(run_error), _) => Err(run_error),
            (Ok(()), Err(close_error)) => Err(close_error.into()),
            (Ok(()), Ok(())) => Ok(()),
        };
    }

    outcome
}

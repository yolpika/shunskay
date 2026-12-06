mod action;
mod app;
mod config;
mod ui;

use app::{App, AppEvent};
use crossterm::{
    event::{self, Event},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    io::{self, Stdout},
    time::Duration,
};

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
        terminal.draw(|frame| ui::draw(frame, app))?;

        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != event::KeyEventKind::Press {
                    continue;
                }

                match app.handle_key(key.code) {
                    AppEvent::Quit => return Ok(()),
                    AppEvent::Run(item) => {
                        let name = item.name.clone();
                        let message = match action::execute(&item) {
                            Ok(()) => format!("Started: {name}"),
                            Err(error) => format!("Could not start {name}: {error}"),
                        };
                        app.set_status_message(message);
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

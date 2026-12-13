use crate::app::App;
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
    Frame,
};

pub(crate) fn draw(frame: &mut Frame<'_>, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(frame.area());

    let mut search_spans = vec![Span::raw(format!("Search: {}", app.filter_text()))];
    if let Some(suggestion) = app.parameter_suggestion() {
        search_spans.push(Span::styled(
            suggestion,
            Style::default().fg(Color::DarkGray),
        ));
    }
    let search_widget = Paragraph::new(Line::from(search_spans))
        .block(Block::default().borders(Borders::ALL).title("shunskay"));
    frame.render_widget(search_widget, chunks[0]);

    let items: Vec<ListItem> = app
        .filtered_commands()
        .iter()
        .enumerate()
        .map(|(display_index, command)| {
            let content = if display_index == app.selected_index() {
                format!("> {}", command.name)
            } else {
                format!("  {}", command.name)
            };
            let style = if display_index == app.selected_index() {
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
    frame.render_widget(list_widget, chunks[1]);

    let help_text = app
        .status_message()
        .unwrap_or(
            "Filter | --name=value | Tab: Complete | Enter: Run\nEsc: Hide | Ctrl+Alt+Space: Toggle | Ctrl+Q: Exit",
        );
    let help_widget = Paragraph::new(help_text).style(Style::default().fg(Color::DarkGray));
    frame.render_widget(help_widget, chunks[2]);
}

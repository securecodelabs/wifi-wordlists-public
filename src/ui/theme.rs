//! Classic 16-color terminal palette, shared by every interactive screen.
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType},
};

pub(super) fn panel() -> Style {
    Style::default().fg(Color::White).bg(Color::Blue)
}

pub(super) fn selection_style() -> Style {
    Style::default().fg(Color::Black).bg(Color::Cyan)
}

pub(super) fn accent() -> Style {
    panel().fg(Color::Yellow)
}

pub(super) fn error() -> Style {
    Style::default().fg(Color::White).bg(Color::Red)
}

pub(super) fn block<'a>() -> Block<'a> {
    Block::bordered()
        .border_type(BorderType::Double)
        .style(panel())
        .border_style(panel().fg(Color::Cyan))
        .title_style(accent())
}

pub(super) fn shortcuts(items: &[(&'static str, &'static str)]) -> Line<'static> {
    Line::from(
        items
            .iter()
            .flat_map(|(key, label)| {
                [
                    Span::styled(format!(" {key} "), accent()),
                    Span::styled(format!("{label} "), selection_style()),
                ]
            })
            .collect::<Vec<_>>(),
    )
}

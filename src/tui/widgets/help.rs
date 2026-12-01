use crate::tui::layout::centered;
use crate::tui::theme::Theme;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

const KEYS: &[(&str, &str)] = &[
    ("1", "Codex view"),
    ("2", "Claude view"),
    ("3", "Combined view"),
    ("4", "Planner view"),
    ("5", "OpenCode view"),
    ("6", "Antigravity view"),
    ("s", "Focus sessions"),
    ("m", "Focus model breakdown"),
    ("w", "Focus weekly usage"),
    ("h", "Focus history chart"),
    ("j/k, ↓/↑", "Move session cursor"),
    ("Enter", "Session detail"),
    ("o / O", "Cycle / reverse sort"),
    ("/", "Filter sessions"),
    ("v", "Rate ⇄ quota chart"),
    ("←/→", "Pan chart history"),
    ("+/-", "Zoom chart"),
    ("0", "Back to live edge"),
    ("r", "Refresh now"),
    ("p", "Pause / resume"),
    ("t / T", "Next / previous theme"),
    ("?", "Toggle this help"),
    ("q", "Quit"),
    ("Esc", "Close / clear / quit"),
];

pub fn render_help(frame: &mut Frame, area: Rect, theme: &Theme) {
    let height = (KEYS.len() + 4) as u16;
    let rect = centered(area, 44, height);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if theme.ascii {
            BorderType::Plain
        } else {
            BorderType::Rounded
        })
        .border_style(theme.border_focused())
        .title(Span::styled(" HELP ", theme.title()));
    let mut lines: Vec<Line> = vec![Line::default()];
    for (key, action) in KEYS {
        lines.push(Line::from(vec![
            Span::styled(format!("  {key:>9}  "), theme.title()),
            Span::styled(*action, theme.text()),
        ]));
    }
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

use super::bar;
use crate::domain::{
    Capability, Provider, ProviderSnapshot, QuotaOutlook, QuotaWindow, QuotaWindowKind,
    SessionState,
};
use crate::tui::theme::{Theme, fmt_duration_until, fmt_tokens};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

/// Capacity-planning verdict for one quota window: will it run out before
/// the reset? Derived purely from the provider-reported percentage trend.
fn outlook_span<'a>(w: &QuotaWindow, theme: &Theme, now: chrono::DateTime<Utc>) -> Span<'a> {
    let (ok, warn, bad) = if theme.ascii {
        ("ok", "!", "x")
    } else {
        ("✓", "⚠", "✗")
    };
    match w.outlook() {
        QuotaOutlook::Exhausted => Span::styled(
            format!(" {bad} exhausted"),
            Style::default().fg(theme.gauge_color(100.0)),
        ),
        QuotaOutlook::AtRisk {
            projected_exhaustion,
        } => {
            let eta = fmt_duration_until(
                projected_exhaustion
                    .signed_duration_since(now)
                    .num_seconds(),
            );
            Span::styled(
                format!(" {warn} empty ~{eta}{}", confidence_suffix(w)),
                Style::default().fg(theme.gauge_color(95.0)),
            )
        }
        QuotaOutlook::Lasts => Span::styled(
            format!(" {ok} lasts{}", confidence_suffix(w)),
            Style::default().fg(theme.gauge_color(0.0)),
        ),
        QuotaOutlook::Unknown => Span::styled(" · trend n/a".to_string(), theme.dim()),
    }
}

/// Pad a row label to `width`, always leaving at least one separating
/// space when the label is longer (e.g. "Weekly (Fable)").
pub(super) fn pad_label(label: &str, width: usize) -> String {
    let mut s = format!("{label:<width$}");
    if !s.ends_with(' ') {
        s.push(' ');
    }
    s
}

/// Compact confidence marker for a projection, e.g. "·med". Estimates are
/// always labeled with how much the trend can be trusted.
fn confidence_suffix(w: &QuotaWindow) -> String {
    match w.trend_confidence {
        Some(c) => format!("·{}", c.short_label()),
        None => String::new(),
    }
}

fn remaining_row(w: &QuotaWindow, theme: &Theme, now: DateTime<Utc>, width: u16) -> Line<'static> {
    let pct = w.used_percent;
    let stale = w.is_stale_for(Provider::Antigravity, now);
    let reset = w
        .resets_at
        .map(|t| {
            format!(
                "resets {}",
                t.with_timezone(&chrono::Local).format("%a %H:%M")
            )
        })
        .unwrap_or_else(|| {
            if pct == 0.0 {
                "no reset pending".into()
            } else {
                "reset unavailable".into()
            }
        });
    let mut spans = vec![Span::styled(pad_label(&w.label(), 18), theme.text())];
    if width >= 68 {
        spans.push(Span::styled(
            bar(10, 100.0 - pct, theme.ascii),
            if stale {
                theme.dim()
            } else {
                Style::default().fg(theme.gauge_color(pct))
            },
        ));
    }
    spans.push(Span::styled(
        format!(
            " {}{}% left · {reset}",
            if stale { "stale · last " } else { "" },
            w.remaining_whole_percent()
        ),
        if stale { theme.dim() } else { theme.text() },
    ));
    if !stale && w.burn_per_hour.is_some() {
        spans.push(outlook_span(w, theme, now));
    }
    Line::from(spans)
}

/// Quota + token summary panel for one provider. `detailed` adds capability
/// and health lines (used by the single-provider views). `history` supplies
/// the persisted quota samples behind the per-window trend sparkline.
#[allow(clippy::too_many_arguments)]
pub fn render_provider_panel(
    frame: &mut Frame,
    area: Rect,
    provider: Provider,
    snapshot: Option<&ProviderSnapshot>,
    history: Option<&crate::persist::HistoryStore>,
    theme: &Theme,
    now: DateTime<Utc>,
    focused: bool,
    detailed: bool,
) {
    let border_style = if focused {
        theme.border_focused()
    } else {
        theme.border()
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if theme.ascii {
            BorderType::Plain
        } else {
            BorderType::Rounded
        })
        .border_style(border_style)
        .title(Span::styled(
            format!(" {} ", provider.display_name().to_uppercase()),
            Style::default()
                .fg(theme.provider(provider))
                .add_modifier(ratatui::style::Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(snap) = snapshot else {
        let message = if matches!(provider, Provider::OpenCode | Provider::Antigravity) {
            "unavailable (collector not running yet)"
        } else {
            "starting…"
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(message, theme.dim()))),
            inner,
        );
        return;
    };
    if matches!(provider, Provider::OpenCode | Provider::Antigravity)
        && snap.week.is_none()
        && snap.quota_windows.is_empty()
        && snap.quota_exhaustion.is_none()
    {
        let message = snap.health.message.as_deref().unwrap_or("no database data");
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!("Usage unavailable: {message}"),
                theme.dim(),
            ))
            .wrap(ratatui::widgets::Wrap { trim: true }),
            inner,
        );
        return;
    }
    if matches!(provider, Provider::OpenCode | Provider::Antigravity)
        && !detailed
        && inner.width < 50
        && let Some(week) = &snap.week
    {
        // Leave room for observed usage in the small combined cards.
        let quota = if let Some(w) = snap.tightest_window("Gemini", now) {
            if w.is_stale_for(Provider::Antigravity, now) {
                format!("{} quota stale", w.kind.label())
            } else {
                format!("{} {}% left", w.label(), w.remaining_whole_percent())
            }
        } else if snap.shared_plans.is_empty() {
            "Quota unavailable".into()
        } else {
            let panels = snap
                .shared_plans
                .iter()
                .map(|p| p.panel().display_name())
                .collect::<Vec<_>>()
                .join(" / ");
            format!("Quota: see {panels}")
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(quota, theme.dim())),
                Line::from(Span::styled(
                    format!("Week {} tokens", fmt_tokens(week.tokens.total())),
                    Style::default().fg(theme.provider(provider)),
                )),
                Line::from(Span::styled(
                    if provider == Provider::Antigravity {
                        match snap.quota_note.as_deref() {
                            Some("enable --live for Antigravity quota") => {
                                "--live for quota".into()
                            }
                            Some(reason) => reason.into(),
                            None => "Gemini quota".into(),
                        }
                    } else {
                        format!("{} recent sessions", snap.sessions.len())
                    },
                    theme.dim(),
                )),
            ]),
            inner,
        );
        return;
    }

    let mut lines: Vec<Line> = Vec::new();
    let bar_width = (inner.width as usize).saturating_sub(44).clamp(6, 20);

    // Provider quota windows: authoritative provider percentages only.
    if snap.supports(Capability::ProviderQuota) && !snap.quota_windows.is_empty() {
        // Show 5h then weekly then any unknown windows, by kind not order.
        let mut windows: Vec<_> = snap.quota_windows.iter().collect();
        windows.sort_by_key(|w| match w.kind {
            QuotaWindowKind::FiveHour => 0,
            QuotaWindowKind::Weekly => 1,
            QuotaWindowKind::Unknown => 2,
        });
        for w in windows {
            let pct = w.used_percent;
            if provider == Provider::Antigravity {
                lines.push(remaining_row(w, theme, now, inner.width));
                continue;
            }
            // A reset time in the past means the window rolled over since
            // this snapshot was captured: the percentage describes a
            // finished window, so it must not render as a live value.
            if w.is_expired(now) {
                let ended = w
                    .resets_at
                    .map(|t| crate::tui::theme::fmt_age(now.signed_duration_since(t).num_seconds()))
                    .unwrap_or_else(|| "?".into());
                lines.push(Line::from(vec![
                    Span::styled(format!("{:<8}", w.label()), theme.text()),
                    Span::styled(
                        format!("stale · window reset {ended} ago · last {pct:.0}%"),
                        theme.dim(),
                    ),
                ]));
                continue;
            }
            let reset = w
                .resets_at
                .map(|t| {
                    format!(
                        " ↻{}",
                        fmt_duration_until(t.signed_duration_since(now).num_seconds())
                    )
                })
                .unwrap_or_default();
            let reset = if theme.ascii {
                reset.replace('↻', "r ")
            } else {
                reset
            };
            let mut spans = vec![
                Span::styled(pad_label(&w.label(), 8), theme.text()),
                Span::styled(
                    bar(bar_width, pct, theme.ascii),
                    Style::default().fg(theme.gauge_color(pct)),
                ),
                Span::styled(format!(" {pct:>5.1}%"), theme.text()),
                Span::styled(reset, theme.dim()),
            ];
            spans.push(outlook_span(w, theme, now));
            // Flag data that is only as fresh as the last provider event.
            let age_secs = now.signed_duration_since(w.captured_at).num_seconds();
            if age_secs > 600 {
                spans.push(Span::styled(
                    format!(" @{}", crate::tui::theme::fmt_age(age_secs)),
                    theme.dim(),
                ));
            }
            // Trend sparkline over the last three hours of persisted
            // samples, when there is room and data.
            if inner.width > 70
                && let Some(history) = history
            {
                let points: Vec<f64> = history
                    .quota_series(provider, now - chrono::Duration::hours(3), now)
                    .into_iter()
                    .filter(|q| q.matches(w))
                    .map(|q| q.used_percent)
                    .collect();
                if let Some(spark) = crate::tui::theme::sparkline(&points, 8, theme.ascii) {
                    spans.push(Span::styled(" ", theme.dim()));
                    spans.push(Span::styled(
                        spark,
                        Style::default().fg(theme.provider_dim(provider)),
                    ));
                }
            }
            lines.push(Line::from(spans));
        }
    } else if provider == Provider::Antigravity {
        lines.push(Line::from(Span::styled(
            format!(
                "Quota unavailable ({})",
                snap.quota_note.as_deref().unwrap_or("no quota reading")
            ),
            theme.dim(),
        )));
    } else if provider == Provider::OpenCode {
        if snap.shared_plans.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("Quota: ", theme.text()),
                Span::styled("unavailable (no plan quota for this backend)", theme.dim()),
            ]));
        } else {
            lines.extend(snap.shared_plans.iter().map(|plan| {
                Line::from(vec![
                    Span::styled("Quota: ", theme.text()),
                    Span::styled(plan.pointer(), theme.dim()),
                ])
            }));
        }
    } else {
        let reason = if snap.supports(Capability::ProviderQuota) {
            "no recent provider data"
        } else {
            "not exposed locally"
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "Quota"), theme.text()),
            Span::styled(format!("unavailable ({reason})"), theme.dim()),
        ]));
    }

    if let Some(hit) = &snap.quota_exhaustion {
        lines.push(Line::from(Span::styled(hit.label(now), theme.dim())));
    }

    // Credits.
    if let Some(credits) = &snap.credits {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "Credits"), theme.text()),
            Span::styled(format!("{:.0}", credits.balance), theme.text()),
        ]));
    } else if snap.supports(Capability::Credits) {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<12}", "Credits"), theme.text()),
            Span::styled("unavailable", theme.dim()),
        ]));
    }

    // Observed tokens: session and calendar week. Explicitly labeled as
    // observed so they are never mistaken for quota consumption.
    let session_tokens = snap.current_session_tokens.total();
    let session_label = if session_tokens > 0 {
        fmt_tokens(session_tokens)
    } else {
        "idle".to_string()
    };
    let week_tokens = snap
        .week
        .as_ref()
        .map(|w| fmt_tokens(w.tokens.total()))
        .unwrap_or_else(|| "unavailable".into());
    lines.push(Line::from(vec![
        Span::styled(format!("{:<12}", "Observed"), theme.text()),
        Span::styled(
            format!("session {session_label}"),
            Style::default().fg(theme.provider(provider)),
        ),
        Span::styled("  ·  ", theme.dim()),
        Span::styled(
            format!("week {week_tokens}"),
            Style::default().fg(theme.provider(provider)),
        ),
    ]));

    // Active sessions + last model.
    let active = snap
        .sessions
        .iter()
        .filter(|s| s.state(now) == SessionState::Active)
        .count();
    let model = snap
        .sessions
        .first()
        .and_then(|s| s.model.as_ref())
        .map(|m| m.display.clone())
        .unwrap_or_else(|| "-".into());
    lines.push(Line::from(vec![
        Span::styled(format!("{:<12}", "Sessions"), theme.text()),
        Span::styled(format!("{active} active"), theme.text()),
        Span::styled("  ·  ", theme.dim()),
        Span::styled(format!("model {model}"), theme.dim()),
    ]));

    if detailed {
        lines.push(Line::from(Span::styled(
            format!(
                "health: {} · files {} · parse errors {}",
                theme.status(snap.health.status).1,
                snap.health.files_scanned,
                snap.health.parse_errors
            ),
            theme.dim(),
        )));
        if let Some(msg) = &snap.health.message {
            lines.push(Line::from(Span::styled(msg.clone(), theme.dim())));
        }
        let caps = Capability::ALL
            .iter()
            .map(|c| {
                if snap.supports(*c) {
                    format!("+{}", c.label())
                } else {
                    format!("-{}", c.label())
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(Line::from(Span::styled(caps, theme.dim())));
    } else if let Some(msg) = &snap.health.message
        && snap.health.status != crate::domain::CollectorStatus::Ok
    {
        lines.push(Line::from(Span::styled(msg.clone(), theme.dim())));
    }

    frame.render_widget(
        Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
        inner,
    );
}

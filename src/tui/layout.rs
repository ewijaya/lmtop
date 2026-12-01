//! Screen partitioning for the dashboard, with a narrow-terminal fallback.

use ratatui::layout::{Constraint, Layout, Rect};

/// Terminals narrower than this stack panels vertically.
pub const NARROW_WIDTH: u16 = 80;
/// Below this, panels are collapsed to the essentials.
pub const MIN_WIDTH: u16 = 30;
pub const MIN_HEIGHT: u16 = 10;

#[derive(Debug, Clone)]
pub struct CombinedLayout {
    pub header: Rect,
    /// One panel per enabled provider, in display order.
    pub providers: Vec<Rect>,
    pub rate_chart: Rect,
    pub sessions: Rect,
    pub weekly: Rect,
    pub breakdown: Rect,
    pub footer: Rect,
    pub narrow: bool,
}

/// True when the terminal is too small to render anything meaningful.
pub fn too_small(area: Rect) -> bool {
    area.width < MIN_WIDTH || area.height < MIN_HEIGHT
}

pub fn combined(area: Rect, provider_count: usize) -> CombinedLayout {
    let provider_count = provider_count.clamp(1, crate::domain::Provider::ALL.len());
    let narrow = area.width < NARROW_WIDTH;
    let (panel_h, chart_h, bottom_h) = match area.height {
        ..=24 => (5, 5, 6),
        25..=31 => (7, 7, 7),
        _ => (9, 9, 9),
    };

    if narrow {
        // Providers stack vertically, one region each.
        let mut constraints = vec![Constraint::Length(1)];
        constraints.extend(std::iter::repeat_n(
            Constraint::Length(panel_h),
            provider_count,
        ));
        constraints.extend([
            Constraint::Length(chart_h),
            Constraint::Min(5),
            Constraint::Length(bottom_h),
            Constraint::Length(1),
        ]);
        let rows = Layout::vertical(constraints).split(area);
        let providers: Vec<Rect> = (0..provider_count).map(|i| rows[1 + i]).collect();
        let base = 1 + provider_count;
        // In narrow mode weekly and breakdown share one region split in two.
        let bottom = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(rows[base + 2]);
        CombinedLayout {
            header: rows[0],
            providers,
            rate_chart: rows[base],
            sessions: rows[base + 1],
            weekly: bottom[0],
            breakdown: bottom[1],
            footer: rows[base + 3],
            narrow,
        }
    } else {
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(panel_h),
            Constraint::Length(chart_h),
            Constraint::Min(6),
            Constraint::Length(bottom_h),
            Constraint::Length(1),
        ])
        .split(area);
        let share = (100 / provider_count as u16).max(1);
        let provider_cols: Vec<Constraint> = (0..provider_count)
            .map(|i| {
                if i == provider_count - 1 {
                    Constraint::Min(10) // absorb rounding
                } else {
                    Constraint::Percentage(share)
                }
            })
            .collect();
        let providers = Layout::horizontal(provider_cols).split(rows[1]).to_vec();
        let bottom = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(rows[4]);
        CombinedLayout {
            header: rows[0],
            providers,
            rate_chart: rows[2],
            sessions: rows[3],
            weekly: bottom[0],
            breakdown: bottom[1],
            footer: rows[5],
            narrow,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderLayout {
    pub header: Rect,
    pub panel: Rect,
    pub rate_chart: Rect,
    pub sessions: Rect,
    pub weekly: Rect,
    pub breakdown: Rect,
    pub footer: Rect,
    pub narrow: bool,
}

/// Layout for the single-provider views (keys 1, 2 and 5).
pub fn provider(area: Rect) -> ProviderLayout {
    let narrow = area.width < NARROW_WIDTH;
    let (panel_h, chart_h, bottom_h) = match area.height {
        ..=24 => (6, 5, 5),
        25..=31 => (8, 7, 7),
        _ => (10, 10, 10),
    };
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(panel_h),
        Constraint::Length(chart_h),
        Constraint::Min(6),
        Constraint::Length(bottom_h),
        Constraint::Length(1),
    ])
    .split(area);
    let bottom =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(rows[4]);
    ProviderLayout {
        header: rows[0],
        panel: rows[1],
        rate_chart: rows[2],
        sessions: rows[3],
        weekly: bottom[0],
        breakdown: bottom[1],
        footer: rows[5],
        narrow,
    }
}

#[derive(Debug, Clone)]
pub struct PlannerLayout {
    pub header: Rect,
    /// One planner section per enabled provider, stacked vertically.
    pub providers: Vec<Rect>,
    pub footer: Rect,
}

/// Layout for the planner view (key 4): full-height provider sections.
pub fn planner(area: Rect, provider_count: usize) -> PlannerLayout {
    let provider_count = provider_count.clamp(1, crate::domain::Provider::ALL.len());
    let mut constraints = vec![Constraint::Length(1)];
    constraints.extend(std::iter::repeat_n(
        Constraint::Ratio(1, provider_count as u32),
        provider_count,
    ));
    constraints.push(Constraint::Length(1));
    let rows = Layout::vertical(constraints).split(area);
    PlannerLayout {
        header: rows[0],
        providers: (0..provider_count).map(|i| rows[1 + i]).collect(),
        footer: rows[provider_count + 1],
    }
}

/// Centered rectangle used by overlays.
pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_layout_puts_providers_side_by_side() {
        let l = combined(Rect::new(0, 0, 120, 40), 2);
        assert!(!l.narrow);
        assert_eq!(l.providers.len(), 2);
        assert_eq!(l.providers[0].y, l.providers[1].y);
        assert!(l.providers[1].x > l.providers[0].x);
    }

    #[test]
    fn narrow_layout_stacks_providers() {
        let l = combined(Rect::new(0, 0, 60, 40), 2);
        assert!(l.narrow);
        assert_eq!(l.providers[0].x, l.providers[1].x);
        assert!(l.providers[1].y > l.providers[0].y);
    }

    #[test]
    fn three_providers_fit() {
        let l = combined(Rect::new(0, 0, 150, 40), 3);
        assert_eq!(l.providers.len(), 3);
        assert!(l.providers.iter().all(|r| r.width >= 10));
        let l = combined(Rect::new(0, 0, 60, 50), 3);
        assert_eq!(l.providers.len(), 3);
    }

    #[test]
    fn layouts_fit_within_area() {
        for (w, h) in [(30u16, 12u16), (60, 24), (100, 30), (200, 60)] {
            for n in 1..=3 {
                let area = Rect::new(0, 0, w, h);
                let l = combined(area, n);
                let mut rects = vec![
                    l.header,
                    l.rate_chart,
                    l.sessions,
                    l.weekly,
                    l.breakdown,
                    l.footer,
                ];
                rects.extend(l.providers.iter().copied());
                for r in rects {
                    assert!(r.right() <= area.right() && r.bottom() <= area.bottom());
                }
            }
        }
    }

    #[test]
    fn planner_sections_stack() {
        let l = planner(Rect::new(0, 0, 100, 40), 2);
        assert_eq!(l.providers.len(), 2);
        assert!(l.providers[1].y > l.providers[0].y);
        assert!(l.footer.y >= l.providers[1].bottom());
    }

    #[test]
    fn three_providers_keep_room_for_sessions_at_eighty_by_twenty_four() {
        let area = Rect::new(0, 0, 80, 24);
        assert!(combined(area, 3).sessions.height >= 5);
        assert!(provider(area).sessions.height >= 5);
    }

    #[test]
    fn too_small_detection() {
        assert!(too_small(Rect::new(0, 0, 20, 5)));
        assert!(!too_small(Rect::new(0, 0, 100, 30)));
    }
}

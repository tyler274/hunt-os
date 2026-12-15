#![forbid(unsafe_code)]

use std::fmt::Write as _;

/// Escapes HTML/XML special characters for safe interpolation in SVG and HTML output.
pub fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// One day's submission count for daily velocity visualization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyVelocityPoint {
    pub date: String,
    pub submitted: u32,
}

/// Conversion funnel counts from discovery through offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FunnelTotals {
    pub queued: u32,
    pub ready: u32,
    pub submitted: u32,
    pub interview: u32,
    pub offer: u32,
}

/// Track-level aggregate counts for horizontal distribution bars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackMetric {
    pub track: String,
    pub submitted: u32,
    pub total: u32,
}

/// ATS-level automation vs. manual friction counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtsFrictionMetric {
    pub ats: String,
    pub auto_submitted: u32,
    pub one_click_or_user: u32,
    pub manual_or_queued: u32,
}

impl AtsFrictionMetric {
    pub fn total(&self) -> u32 {
        self.auto_submitted
            .saturating_add(self.one_click_or_user)
            .saturating_add(self.manual_or_queued)
    }
}

/// Renders a deterministic pure-SVG Daily Velocity bar chart with a dashed goal line.
pub fn render_daily_velocity_svg(daily_counts: &[DailyVelocityPoint], daily_goal: u16) -> String {
    let width: u32 = 640;
    let height: u32 = 220;
    let pad_left: u32 = 42;
    let pad_right: u32 = 20;
    let pad_top: u32 = 24;
    let pad_bottom: u32 = 34;
    let plot_w = width - pad_left - pad_right;
    let plot_h = height - pad_top - pad_bottom;

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg viewBox="0 0 {width} {height}" role="img" aria-label="Daily submission velocity">"#,
    );

    if daily_counts.is_empty() {
        let _ = write!(
            svg,
            r#"<text x="{}" y="{}" text-anchor="middle" fill="currentColor" font-size="13">No daily submission data</text></svg>"#,
            width / 2,
            height / 2
        );
        return svg;
    }

    let goal = u32::from(daily_goal.max(1));
    let max_sub = daily_counts.iter().map(|d| d.submitted).max().unwrap_or(1);
    let y_max = max_sub.max(goal).max(1);

    // Goal threshold reference line
    let goal_y = pad_top + plot_h - ((goal * plot_h) / y_max);
    let _ = write!(
        svg,
        r##"<line x1="{pad_left}" y1="{goal_y}" x2="{}" y2="{goal_y}" stroke="#f59e0b" stroke-width="1.5" stroke-dasharray="4 4"/>"##,
        width - pad_right
    );
    let _ = write!(
        svg,
        r##"<text x="{}" y="{}" text-anchor="end" fill="#f59e0b" font-size="11">Goal: {goal}/day</text>"##,
        width - pad_right,
        goal_y.saturating_sub(4).max(12)
    );

    let count = u32::try_from(daily_counts.len()).unwrap_or(1).max(1);
    let step = (plot_w / count).max(1);
    let bar_w = (step / 2).clamp(14, 52);

    for (idx, pt) in daily_counts.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).unwrap_or(0);
        let cx = pad_left + idx_u32 * step + step / 2;
        let bx = cx.saturating_sub(bar_w / 2);
        let bh = ((pt.submitted * plot_h) / y_max).max(2);
        let by = pad_top + plot_h - bh;
        let label = escape_html(&pt.date);

        let _ = write!(
            svg,
            r##"<rect x="{bx}" y="{by}" width="{bar_w}" height="{bh}" rx="4" fill="#10b981"/>"##
        );
        let _ = write!(
            svg,
            r#"<text x="{cx}" y="{}" text-anchor="middle" fill="currentColor" font-size="11">{}</text>"#,
            by.saturating_sub(5).max(12),
            pt.submitted
        );
        let _ = write!(
            svg,
            r##"<text x="{cx}" y="{}" text-anchor="middle" fill="#94a3b8" font-size="10">{label}</text>"##,
            height - 10
        );
    }

    svg.push_str("</svg>");
    svg
}

/// Renders a deterministic pure-SVG Conversion Funnel (`Queued -> Ready -> Submitted -> Interview -> Offer`).
pub fn render_funnel_svg(totals: &FunnelTotals) -> String {
    let stages: [(&str, u32, &str); 5] = [
        ("Queued", totals.queued, "#64748b"),
        ("Ready", totals.ready, "#f59e0b"),
        ("Submitted", totals.submitted, "#10b981"),
        ("Interview", totals.interview, "#facc15"),
        ("Offer", totals.offer, "#38bdf8"),
    ];

    let width: u32 = 560;
    let row_h: u32 = 34;
    let height: u32 = 20 + row_h * 5;
    let label_x: u32 = 96;
    let bar_x: u32 = 108;
    let plot_w: u32 = width - bar_x - 64;
    let max_val = stages.iter().map(|(_, v, _)| *v).max().unwrap_or(1).max(1);

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg viewBox="0 0 {width} {height}" role="img" aria-label="Application conversion funnel">"#
    );

    for (idx, (label, val, color)) in stages.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).unwrap_or(0);
        let y = 12 + idx_u32 * row_h;
        let bar_w = if *val == 0 {
            0
        } else {
            ((*val * plot_w) / max_val).max(6)
        };
        let escaped_label = escape_html(label);
        let _ = write!(
            svg,
            r#"<text x="{label_x}" y="{}" text-anchor="end" fill="currentColor" font-size="12">{escaped_label}</text>"#,
            y + 15
        );
        let _ = write!(
            svg,
            r##"<rect x="{bar_x}" y="{}" width="{plot_w}" height="18" rx="4" fill="#1e293b" opacity="0.45"/>"##,
            y + 2
        );
        if bar_w > 0 {
            let _ = write!(
                svg,
                r#"<rect x="{bar_x}" y="{}" width="{bar_w}" height="18" rx="4" fill="{color}"/>"#,
                y + 2
            );
        }
        let _ = write!(
            svg,
            r##"<text x="{}" y="{}" text-anchor="start" fill="#94a3b8" font-size="11">{val}</text>"##,
            bar_x + plot_w + 10,
            y + 15
        );
    }

    svg.push_str("</svg>");
    svg
}

/// Renders deterministic horizontal ranked bars for role track distribution.
pub fn render_track_distribution_svg(track_counts: &[TrackMetric]) -> String {
    let width: u32 = 600;
    let row_h: u32 = 30;
    let label_w: u32 = 176;
    let plot_w: u32 = width - label_w - 86;

    if track_counts.is_empty() {
        return r#"<svg viewBox="0 0 600 120" role="img" aria-label="Role track distribution"><text x="300" y="64" text-anchor="middle" fill="currentColor" font-size="13">No track data</text></svg>"#.to_owned();
    }

    let mut ranked = track_counts.to_vec();
    ranked.sort_by(|a, b| {
        b.total
            .cmp(&a.total)
            .then_with(|| b.submitted.cmp(&a.submitted))
            .then_with(|| a.track.cmp(&b.track))
    });

    let height: u32 = 16 + row_h * u32::try_from(ranked.len()).unwrap_or(1);
    let max_total = ranked.iter().map(|t| t.total).max().unwrap_or(1).max(1);

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg viewBox="0 0 {width} {height}" role="img" aria-label="Role track distribution">"#
    );

    for (idx, item) in ranked.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).unwrap_or(0);
        let y = 10 + idx_u32 * row_h;
        let total_w = if item.total == 0 {
            0
        } else {
            ((item.total * plot_w) / max_total).max(4)
        };
        let sub_w = if item.submitted == 0 {
            0
        } else {
            ((item.submitted * plot_w) / max_total).max(3).min(total_w)
        };
        let escaped_track = escape_html(&item.track);

        let _ = write!(
            svg,
            r#"<text x="{}" y="{}" text-anchor="end" fill="currentColor" font-size="12">{escaped_track}</text>"#,
            label_w - 10,
            y + 14
        );
        let _ = write!(
            svg,
            r##"<rect x="{label_w}" y="{}" width="{total_w}" height="14" rx="3" fill="#64748b"/>"##,
            y + 3
        );
        if sub_w > 0 {
            let _ = write!(
                svg,
                r##"<rect x="{label_w}" y="{}" width="{sub_w}" height="14" rx="3" fill="#10b981"/>"##,
                y + 3
            );
        }
        let _ = write!(
            svg,
            r##"<text x="{}" y="{}" text-anchor="start" fill="#94a3b8" font-size="11">{}/{}</text>"##,
            label_w + total_w + 8,
            y + 14,
            item.submitted,
            item.total
        );
    }

    svg.push_str("</svg>");
    svg
}

/// Renders deterministic stacked bars showing ATS automation vs. 1-click vs. manual friction.
pub fn render_ats_friction_svg(ats_counts: &[AtsFrictionMetric]) -> String {
    let width: u32 = 600;
    let row_h: u32 = 30;
    let label_w: u32 = 132;
    let plot_w: u32 = width - label_w - 72;

    if ats_counts.is_empty() {
        return r#"<svg viewBox="0 0 600 120" role="img" aria-label="ATS friction analysis"><text x="300" y="64" text-anchor="middle" fill="currentColor" font-size="13">No ATS data</text></svg>"#.to_owned();
    }

    let mut ranked = ats_counts.to_vec();
    ranked.sort_by(|a, b| b.total().cmp(&a.total()).then_with(|| a.ats.cmp(&b.ats)));

    let height: u32 = 16 + row_h * u32::try_from(ranked.len()).unwrap_or(1);
    let max_total = ranked
        .iter()
        .map(AtsFrictionMetric::total)
        .max()
        .unwrap_or(1)
        .max(1);

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg viewBox="0 0 {width} {height}" role="img" aria-label="ATS friction analysis">"#
    );

    for (idx, item) in ranked.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).unwrap_or(0);
        let y = 10 + idx_u32 * row_h;
        let escaped_ats = escape_html(&item.ats);

        let _ = write!(
            svg,
            r#"<text x="{}" y="{}" text-anchor="end" fill="currentColor" font-size="12">{escaped_ats}</text>"#,
            label_w - 10,
            y + 14
        );

        let mut cursor_x = label_w;
        for (count, color) in [
            (item.auto_submitted, "#10b981"),
            (item.one_click_or_user, "#f59e0b"),
            (item.manual_or_queued, "#64748b"),
        ] {
            if count == 0 {
                continue;
            }
            let seg_w = ((count * plot_w) / max_total).max(3);
            let _ = write!(
                svg,
                r#"<rect x="{cursor_x}" y="{}" width="{seg_w}" height="14" rx="2" fill="{color}"/>"#,
                y + 3
            );
            cursor_x = cursor_x.saturating_add(seg_w + 1);
        }

        let _ = write!(
            svg,
            r##"<text x="{}" y="{}" text-anchor="start" fill="#94a3b8" font-size="11">{}</text>"##,
            cursor_x + 6,
            y + 14,
            item.total()
        );
    }

    svg.push_str("</svg>");
    svg
}

//! Tray icons as SVG: GNOME renders them at the screen's real resolution
//! (crisp at 150 % or 200 % scaling, where a PNG gets blown up and blurry),
//! with real fonts and smooth shapes.

use std::fmt::Write;

use crate::colors;
use crate::icon::{Column, Current, IconData, Thresholds, ceiling_ms};
use crate::system::Metric;

const FONT: &str = "Cantarell, Ubuntu, 'DejaVu Sans', sans-serif";
const WHITE: &str = "#f6f5f4";

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// What a graph is about, drawn small above its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// Radio waves: the connection.
    Waves,
    /// A chip with its pins.
    Chip,
    /// A memory module.
    Module,
    /// A memory module squeezed from both sides.
    Squeezed,
    /// Memory to disk and back.
    Exchange,
    /// Down and up.
    Traffic,
    /// A disk with traffic.
    DiskTraffic,
    /// A disk.
    Disk,
    /// A gauge.
    Gauge,
}

impl Glyph {
    pub fn of(m: Metric) -> Glyph {
        match m {
            Metric::Cpu => Glyph::Chip,
            Metric::Memory => Glyph::Module,
            Metric::Zram => Glyph::Squeezed,
            Metric::Swap => Glyph::Exchange,
            Metric::Network => Glyph::Traffic,
            Metric::Disk => Glyph::DiskTraffic,
            Metric::Space => Glyph::Disk,
            Metric::Pressure => Glyph::Gauge,
        }
    }

    /// Width and drawing, 10 units high; stroked in the current colour.
    fn drawing(self) -> (f64, &'static str) {
        const DISK: &str = r#"<path d="M.8,2.4v5.2c0,2.2 8.4,2.2 8.4,0v-5.2M.8,5c0,2.2 8.4,2.2 8.4,0"/><ellipse cx="5" cy="2.4" rx="4.2" ry="1.6"/>"#;
        const DISK_TRAFFIC: &str = r#"<path d="M.8,2.4v5.2c0,2.2 8.4,2.2 8.4,0v-5.2M.8,5c0,2.2 8.4,2.2 8.4,0"/><ellipse cx="5" cy="2.4" rx="4.2" ry="1.6"/><path d="M13,1v8M11.2,7l1.8,2 1.8,-2M17.6,9v-8M15.8,3l1.8,-2 1.8,2"/>"#;
        match self {
            Glyph::Waves => (13.0, r#"<path d="M.8,4.2a8,8 0 0 1 11.4,0M3,6.6a5,5 0 0 1 7,0"/><circle cx="6.5" cy="8.7" r=".7" fill="currentColor"/>"#),
            Glyph::Chip => (
                10.0,
                r#"<rect x="2" y="2" width="6" height="6" rx=".8" fill="currentColor" fill-opacity=".45"/><path d="M3.6,2v-1.6M6.4,2v-1.6M3.6,8v1.6M6.4,8v1.6M2,3.6h-1.6M2,6.4h-1.6M8,3.6h1.6M8,6.4h1.6"/>"#,
            ),
            Glyph::Module => (
                16.0,
                r#"<rect x=".7" y="1.6" width="14.6" height="5.4" rx=".7"/><path d="M4,3.2v2.2M8,3.2v2.2M12,3.2v2.2" stroke-width="2"/><path d="M2.6,7v2M5.3,7v2M8,7v2M10.7,7v2M13.4,7v2"/>"#,
            ),
            Glyph::Squeezed => (
                16.0,
                r#"<rect x="5.4" y="1" width="5.2" height="8" rx=".7" fill="currentColor" fill-opacity=".45"/><path d="M.6,5h3.4M2.4,3.2l1.7,1.8 -1.7,1.8M15.4,5h-3.4M13.6,3.2l-1.7,1.8 1.7,1.8"/>"#,
            ),
            Glyph::Exchange => (13.0, r#"<path d="M.8,3h11M9.6,.8l2.4,2.2 -2.4,2.2M12.2,7.2h-11M3.4,5l-2.4,2.2 2.4,2.2"/>"#),
            Glyph::Traffic => (10.0, r#"<path d="M2.8,.8v8.2M.6,6.8l2.2,2.4 2.2,-2.4M7.4,9.2v-8.2M5.2,3.2l2.2,-2.4 2.2,2.4"/>"#),
            Glyph::DiskTraffic => (20.0, DISK_TRAFFIC),
            Glyph::Disk => (10.0, DISK),
            Glyph::Gauge => (13.0, r#"<path d="M1,9a5.5,5.5 0 1 1 11,0M6.5,8.6l2.8,-4"/><circle cx="6.5" cy="8.6" r="1" fill="currentColor"/>"#),
        }
    }
}

/// Width of the left part of every graph icon, in icon heights: the same for
/// all, so that they line up in the panel.
const HEAD_W: f64 = 1.5;
const HEAD_GAP: f64 = 0.2;

/// The left part of every graph icon: what it is, above its number.
fn head(s: &mut String, glyph: Glyph, glyph_color: &str, label: &str, color: &str, h: f64) {
    let (w, drawing) = glyph.drawing();
    let k = h * 0.42 / 10.0;
    let center = h * HEAD_W / 2.0;
    let _ = write!(
        s,
        r#"<g transform="translate({:.2},{:.2}) scale({k:.4})" color="{glyph_color}" stroke="{glyph_color}" stroke-width="1.35" fill="none" stroke-linecap="round" stroke-linejoin="round">{drawing}</g>"#,
        center - w * k / 2.0,
        h * 0.02
    );
    let size = if label.chars().count() > 3 { h * 0.52 } else { h * 0.6 };
    let _ = write!(
        s,
        r#"<text x="{center:.2}" y="{:.2}" text-anchor="middle" font-family="{FONT}" font-weight="700" font-size="{size:.2}" fill="{color}">{label}</text>"#,
        h * 0.96
    );
}

/// Current median as a number, then the recent history SmokePing style.
pub fn ping(data: &IconData, height: f64, th: Thresholds) -> String {
    let h = height;
    let text_w = h * HEAD_W;
    let gap = h * HEAD_GAP;
    let graph_w = (h * 2.6).max(data.columns.len() as f64 * 1.5);
    let w = text_w + gap + graph_w;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.2} {h:.2}">"#
    );
    s.push_str(r#"<defs><filter id="soft" x="-5%" y="-20%" width="110%" height="140%"><feGaussianBlur stdDeviation="0.45"/></filter></defs>"#);

    // the number
    let (label, color) = match data.current {
        Current::Unknown => ("?".to_string(), "#9a9996".to_string()),
        Current::Lost => ("–".to_string(), hex(colors::BAD)),
        Current::Ms(ms) => {
            let label = match ms {
                m if m < 9.95 => format!("{m:.1}"),
                m if m < 999.5 => format!("{m:.0}"),
                m => format!("{:.1}s", m / 1000.0),
            };
            let color = if colors::latency_level(ms, th) == 0 { WHITE.to_string() } else { hex(colors::latency_rgb(ms, th)) };
            (label, color)
        }
    };
    head(&mut s, Glyph::Waves, WHITE, &label, &color, h);

    // the graph: frame, smoke, median
    let x0 = text_w + gap;
    let (top, bottom) = (0.5, h - 0.5);
    let ceiling = ceiling_ms(&data.columns);
    let y = |ms: f64| bottom - (ms / ceiling).clamp(0.0, 1.0) * (bottom - top);
    let _ = write!(
        s,
        r#"<rect x="{x0:.2}" y="0" width="{graph_w:.2}" height="{h:.2}" rx="{:.2}" fill="{WHITE}" fill-opacity="0.09"/>"#,
        h * 0.12
    );
    let _ = write!(
        s,
        r#"<text x="{:.2}" y="{:.2}" font-family="{FONT}" font-size="{:.2}" fill="{WHITE}" fill-opacity="0.45">{ceiling:.0}</text>"#,
        x0 + 1.0,
        h * 0.3,
        h * 0.27
    );
    let n = data.columns.len().max(1);
    let cw = graph_w / n as f64;
    let cx = |i: usize| x0 + (i as f64 + 0.5) * cw;

    // runs of columns with replies
    let mut runs: Vec<Vec<(usize, [f64; 5], f64)>> = Vec::new();
    for (i, c) in data.columns.iter().enumerate() {
        match c {
            Column { pcts: Some(p), loss, .. } => match runs.last_mut() {
                Some(r) if r.last().is_some_and(|l| l.0 + 1 == i) => r.push((i, *p, *loss)),
                _ => runs.push(vec![(i, *p, *loss)]),
            },
            Column { count, .. } if *count > 0 => {
                // nothing came back at all
                let _ = write!(
                    s,
                    r#"<rect x="{:.2}" y="0" width="{cw:.2}" height="{h:.2}" fill="{}" fill-opacity="0.85"/>"#,
                    x0 + i as f64 * cw,
                    hex(colors::OUTAGE)
                );
            }
            _ => {}
        }
    }
    for run in &runs {
        // a lone column still gets some width
        let xs: Vec<f64> = if run.len() == 1 {
            vec![cx(run[0].0) - cw / 2.0, cx(run[0].0) + cw / 2.0]
        } else {
            run.iter().map(|c| cx(c.0)).collect()
        };
        let vals = |k: usize| -> Vec<f64> {
            if run.len() == 1 { vec![run[0].1[k]; 2] } else { run.iter().map(|c| c.1[k]).collect() }
        };
        for (lo, hi, opacity) in [(0, 4, 0.22), (1, 3, 0.38)] {
            let (los, his) = (vals(lo), vals(hi));
            let mut d = String::new();
            for (i, x) in xs.iter().enumerate() {
                let _ = write!(d, "{}{:.2},{:.2} ", if i == 0 { "M" } else { "L" }, x, y(his[i]));
            }
            for (i, x) in xs.iter().enumerate().rev() {
                let _ = write!(d, "L{:.2},{:.2} ", x, y(los[i]));
            }
            let _ = write!(s, r#"<path d="{d}Z" fill="{WHITE}" fill-opacity="{opacity}" filter="url(#soft)"/>"#);
        }
        let med = vals(2);
        let losses: Vec<f64> = if run.len() == 1 { vec![run[0].2; 2] } else { run.iter().map(|c| c.2).collect() };
        for i in 0..xs.len().saturating_sub(1) {
            let _ = write!(
                s,
                r#"<line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{}" stroke-width="{:.2}" stroke-linecap="round"/>"#,
                xs[i],
                y(med[i]),
                xs[i + 1],
                y(med[i + 1]),
                hex(colors::loss_rgb(losses[i].max(losses[i + 1]))),
                (h * 0.09).max(1.2)
            );
        }
    }
    s.push_str("</svg>");
    s
}

/// Battery with its charge, a bolt while charging, and the mode as a
/// symbol: arrow up to the top for Maximize, a heart for Preserve (with a
/// tick where charging stops).
pub fn battery(percentage: f64, preserve: bool, threshold: u32, charging: bool, automatic: bool, height: f64) -> String {
    let h = height;
    let body_h = h * 0.62;
    let body_w = h * 1.25;
    let (bx, by) = (0.75, (h - body_h) / 2.0);
    let nub_w = h * 0.1;
    let sym = h * 0.72;
    let gap = h * 0.18;
    let w = bx + body_w + nub_w + gap + sym + 0.5;
    let stroke = (h * 0.075).max(1.1);
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.2} {h:.2}">"#
    );
    // outline and nub
    let _ = write!(
        s,
        r#"<rect x="{bx:.2}" y="{by:.2}" width="{body_w:.2}" height="{body_h:.2}" rx="{:.2}" fill="none" stroke="{WHITE}" stroke-width="{stroke:.2}"/>"#,
        h * 0.12
    );
    let _ = write!(
        s,
        r#"<rect x="{:.2}" y="{:.2}" width="{nub_w:.2}" height="{:.2}" rx="{:.2}" fill="{WHITE}"/>"#,
        bx + body_w + stroke / 2.0,
        by + body_h * 0.3,
        body_h * 0.4,
        nub_w / 2.0
    );
    // charge level
    let pad = stroke * 1.6;
    let inner_w = body_w - 2.0 * pad;
    let fill_w = inner_w * (percentage.clamp(0.0, 100.0) / 100.0);
    let _ = write!(
        s,
        r#"<rect x="{:.2}" y="{:.2}" width="{fill_w:.2}" height="{:.2}" rx="{:.2}" fill="{WHITE}" fill-opacity="{}"/>"#,
        bx + pad,
        by + pad,
        body_h - 2.0 * pad,
        h * 0.05,
        if charging { 0.95 } else { 0.6 }
    );
    if preserve {
        let x = bx + pad + inner_w * threshold.min(100) as f64 / 100.0;
        let _ = write!(
            s,
            r#"<line x1="{x:.2}" y1="{:.2}" x2="{x:.2}" y2="{:.2}" stroke="{WHITE}" stroke-width="{:.2}"/>"#,
            by - h * 0.08,
            by + body_h + h * 0.08,
            stroke * 0.9
        );
    }
    if charging {
        // bolt, cut out of the fill
        let (cx, cy, k) = (bx + body_w / 2.0, h / 2.0, body_h * 0.075);
        let pts = [(0.5, -5.0), (-2.5, 0.6), (-0.2, 0.6), (-1.0, 5.0), (2.5, -0.9), (0.2, -0.9)];
        let d: Vec<String> = pts.iter().map(|(x, y)| format!("{:.2},{:.2}", cx + x * k, cy + y * k)).collect();
        let _ = write!(
            s,
            r##"<polygon points="{}" fill="#241f31" stroke="{WHITE}" stroke-width="{:.2}" stroke-linejoin="round"/>"##,
            d.join(" "),
            stroke * 0.5
        );
    }
    // the mode
    let (sx, sy, u) = (bx + body_w + nub_w + gap, (h - sym) / 2.0, sym / 10.0);
    if automatic {
        // "A" badge: pingtray decides
        let _ = write!(
            s,
            r#"<text x="{:.2}" y="{:.2}" text-anchor="middle" font-family="{FONT}" font-weight="800" font-size="{:.2}" fill="{WHITE}">A</text>"#,
            sx + sym - h * 0.08,
            h * 0.36,
            h * 0.36
        );
    }
    let p = |x: f64, y: f64| format!("{:.2},{:.2}", sx + x * u, sy + y * u);
    if preserve {
        let _ = write!(
            s,
            r#"<path d="M{} C{} {} {} C{} {} {} C{} {} {} C{} {} {} Z" fill="{WHITE}"/>"#,
            p(5.0, 9.2),
            p(1.0, 6.4),
            p(-0.2, 4.0),
            p(1.4, 2.1),
            p(2.8, 0.6),
            p(4.5, 1.1),
            p(5.0, 2.7),
            p(5.5, 1.1),
            p(7.2, 0.6),
            p(8.6, 2.1),
            p(10.2, 4.0),
            p(9.0, 6.4),
            p(5.0, 9.2)
        );
    } else {
        let _ = write!(
            s,
            r#"<rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="{:.2}" fill="{WHITE}"/>"#,
            sx + 0.8 * u,
            sy + 0.3 * u,
            8.4 * u,
            1.5 * u,
            0.4 * u
        );
        let _ = write!(
            s,
            r#"<polygon points="{} {} {} {} {} {} {}" fill="{WHITE}"/>"#,
            p(5.0, 2.6),
            p(9.2, 6.6),
            p(6.5, 6.6),
            p(6.5, 9.8),
            p(3.5, 9.8),
            p(3.5, 6.6),
            p(0.8, 6.6)
        );
    }
    s.push_str("</svg>");
    s
}

/// A system metric: its number, then the recent history as smoke in the
/// metric's own hue. Marks on top where something waited (pressure).
pub fn metric(glyph: Glyph, label: &str, columns: &[(Column, bool)], ceiling: f64, rgb: [u8; 3], height: f64) -> String {
    let h = height;
    let text_w = h * HEAD_W;
    let gap = h * HEAD_GAP;
    let graph_w = (h * 2.6).max(columns.len() as f64 * 1.5);
    let w = text_w + gap + graph_w;
    let color = hex(rgb);
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.2} {h:.2}">"#
    );
    s.push_str(r#"<defs><filter id="soft" x="-5%" y="-20%" width="110%" height="140%"><feGaussianBlur stdDeviation="0.45"/></filter></defs>"#);
    head(&mut s, glyph, &hex(rgb), label, WHITE, h);
    let x0 = text_w + gap;
    let (top, bottom) = (0.5, h - 0.5);
    let y = |v: f64| bottom - (v / ceiling.max(f64::MIN_POSITIVE)).clamp(0.0, 1.0) * (bottom - top);
    let _ = write!(
        s,
        r#"<rect x="{x0:.2}" y="0" width="{graph_w:.2}" height="{h:.2}" rx="{:.2}" fill="{WHITE}" fill-opacity="0.09"/>"#,
        h * 0.12
    );
    let n = columns.len().max(1);
    let cw = graph_w / n as f64;
    let cx = |i: usize| x0 + (i as f64 + 0.5) * cw;
    let mut runs: Vec<Vec<(usize, [f64; 5])>> = Vec::new();
    for (i, (c, _)) in columns.iter().enumerate() {
        if let Some(p) = c.pcts {
            match runs.last_mut() {
                Some(r) if r.last().is_some_and(|l| l.0 + 1 == i) => r.push((i, p)),
                _ => runs.push(vec![(i, p)]),
            }
        }
    }
    for run in &runs {
        let xs: Vec<f64> = if run.len() == 1 {
            vec![cx(run[0].0) - cw / 2.0, cx(run[0].0) + cw / 2.0]
        } else {
            run.iter().map(|c| cx(c.0)).collect()
        };
        let vals = |k: usize| -> Vec<f64> {
            if run.len() == 1 { vec![run[0].1[k]; 2] } else { run.iter().map(|c| c.1[k]).collect() }
        };
        // filled from the bottom up to the median, smoke from min to max
        let med = vals(2);
        let mut d = format!("M{:.2},{bottom:.2} ", xs[0]);
        for (i, x) in xs.iter().enumerate() {
            let _ = write!(d, "L{:.2},{:.2} ", x, y(med[i]));
        }
        let _ = write!(d, "L{:.2},{bottom:.2} Z", xs[xs.len() - 1]);
        let _ = write!(s, r#"<path d="{d}" fill="{color}" fill-opacity="0.35"/>"#);
        for (lo, hi, opacity) in [(0, 4, 0.25), (1, 3, 0.4)] {
            let (los, his) = (vals(lo), vals(hi));
            let mut d = String::new();
            for (i, x) in xs.iter().enumerate() {
                let _ = write!(d, "{}{:.2},{:.2} ", if i == 0 { "M" } else { "L" }, x, y(his[i]));
            }
            for (i, x) in xs.iter().enumerate().rev() {
                let _ = write!(d, "L{:.2},{:.2} ", x, y(los[i]));
            }
            let _ = write!(s, r#"<path d="{d}Z" fill="{color}" fill-opacity="{opacity}" filter="url(#soft)"/>"#);
        }
        let mut d = String::new();
        for (i, x) in xs.iter().enumerate() {
            let _ = write!(d, "{}{:.2},{:.2} ", if i == 0 { "M" } else { "L" }, x, y(med[i]));
        }
        let _ = write!(
            s,
            r#"<path d="{d}" fill="none" stroke="{color}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            (h * 0.09).max(1.2)
        );
    }
    for (i, (_, stalled)) in columns.iter().enumerate() {
        if *stalled {
            let _ = write!(
                s,
                r#"<rect x="{:.2}" y="0" width="{:.2}" height="{:.2}" fill="{WHITE}"/>"#,
                x0 + i as f64 * cw + cw * 0.1,
                cw * 0.8,
                (h * 0.12).max(1.5)
            );
        }
    }
    s.push_str("</svg>");
    s
}

/// A number, then a pie of `used_pct` (0..=100): used in the metric's hue,
/// orange below 10 % left, red below 5 %.
pub fn pie(glyph: Glyph, label: &str, used_pct: f64, rgb: [u8; 3], height: f64) -> String {
    let h = height;
    let text_w = h * HEAD_W;
    let gap = h * HEAD_GAP;
    let w = text_w + gap + h;
    let used = (used_pct / 100.0).clamp(0.0, 1.0);
    let color = match 1.0 - used {
        left if left < 0.05 => "#e01b24".to_string(),
        left if left < 0.10 => "#ff7800".to_string(),
        _ => hex(rgb),
    };
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.2} {h:.2}">"#
    );
    head(&mut s, glyph, &hex(rgb), label, WHITE, h);
    let (cx, cy, r) = (text_w + gap + h / 2.0, h / 2.0, h / 2.0 - 0.75);
    // what is left: a faint disc with a rim, so an almost full pie still reads
    let _ = write!(
        s,
        r#"<circle cx="{cx:.2}" cy="{cy:.2}" r="{r:.2}" fill="{WHITE}" fill-opacity="0.15" stroke="{color}" stroke-width="{:.2}"/>"#,
        (h * 0.05).max(0.8)
    );
    if used >= 0.999 {
        let _ = write!(s, r#"<circle cx="{cx:.2}" cy="{cy:.2}" r="{r:.2}" fill="{color}"/>"#);
    } else if used > 0.001 {
        // clockwise from twelve o'clock
        let a = used * std::f64::consts::TAU;
        let (x, y) = (cx + r * a.sin(), cy - r * a.cos());
        let large = if used > 0.5 { 1 } else { 0 };
        let _ = write!(
            s,
            r#"<path d="M{cx:.2},{cy:.2} L{cx:.2},{:.2} A{r:.2},{r:.2} 0 {large} 1 {x:.2},{y:.2} Z" fill="{color}"/>"#,
            cy - r
        );
    }
    s.push_str("</svg>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PINGTRAY_ICONS=dir cargo test icon_samples: every icon as a file, to look at.
    #[test]
    fn icon_samples() {
        let cols: Vec<(Column, bool)> =
            (0..20).map(|i| (Column::from_samples(&[Some(20.0 + i as f64), Some(30.0 + (i * 13 % 30) as f64)]), i == 12)).collect();
        let dir = std::env::var_os("PINGTRAY_ICONS").map(std::path::PathBuf::from);
        let mut icons = vec![("ping", ping(
            &IconData { current: Current::Ms(28.0), columns: cols.iter().map(|c| c.0.clone()).collect() },
            20.0,
            Thresholds { warn_ms: 60.0, bad_ms: 200.0 },
        ))];
        for (m, label) in Metric::ALL.into_iter().zip(["100%", "61G", "7.5G", "0.2G", "120k", "1.2M", "94G", "3%"]) {
            let g = Glyph::of(m);
            icons.push((m.key(), if m == Metric::Space { pie(g, label, 88.0, m.rgb(), 20.0) } else { metric(g, label, &cols, 100.0, m.rgb(), 20.0) }));
        }
        for (name, svg) in icons {
            assert!(svg.contains("<g transform") && svg.ends_with("</svg>"), "{name}");
            if let Some(d) = &dir {
                std::fs::write(d.join(format!("{name}.svg")), svg).unwrap();
            }
        }
    }

    #[test]
    fn pie_slices() {
        let half = pie(Glyph::Disk, "94G", 50.0, [0xf6, 0xd3, 0x2d], 22.0);
        assert!(half.contains(" A") && half.contains("#f6d32d"));
        assert!(pie(Glyph::Disk, "9G", 92.0, [0, 0, 0], 22.0).contains("#ff7800"));
        assert!(pie(Glyph::Disk, "1G", 99.9995, [0, 0, 0], 22.0).matches("<circle").count() == 2);
        assert!(!pie(Glyph::Disk, "900G", 0.0, [0, 0, 0], 22.0).contains(" Z\""));
    }

    #[test]
    fn icons_are_wide_svgs() {
        let data = IconData { current: Current::Ms(28.0), columns: vec![Column::from_samples(&[Some(25.0), Some(31.0)]); 20] };
        let th = Thresholds { warn_ms: 60.0, bad_ms: 200.0 };
        let svg = ping(&data, 20.0, th);
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>") && svg.contains(">28<"));
        let b = battery(62.0, true, 80, true, true, 20.0);
        assert!(b.contains("<path") && b.contains("<polygon"));
        let cols = vec![(Column::from_samples(&[Some(20.0), Some(40.0)]), false); 20];
        let m = metric(Glyph::Chip, "23%", &cols, 100.0, [0xc0, 0x61, 0xcb], 20.0);
        assert!(m.starts_with("<svg") && m.contains(">23%<") && m.contains("#c061cb"));
    }
}

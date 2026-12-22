//! The system pages of the window: the tray icons' graphs, bigger and longer,
//! with the curves an icon has no room for (CPU by kind or per core, memory by
//! use), and the overview with all the graphs side by side.

use eframe::egui::{self, Color32, RichText};
use egui_plot::{GridMark, HoverPosition, Legend, Line, Plot, PlotPoints, Polygon};

use std::time::Instant;

use crate::config::Config;
use crate::store::{Bucket as PingBucket, MEDIAN, Store};
use crate::system::{Detail, Metric, bytes_short};
use crate::window::Page;

const RANGES: [(&str, i64); 5] =
    [("10 min", 600_000), ("1 h", 3_600_000), ("6 h", 21_600_000), ("1 day", 86_400_000), ("7 days", crate::system::KEEP_MS)];
/// Points per curve at most: one per pixel or so of a wide window.
const MAX_POINTS: usize = 900;

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Percent,
    Bytes,
    BytesPerSec,
    Millis,
}

/// One curve: its name, colour and how to read it from a sample.
struct Curve {
    name: String,
    color: Color32,
    width: f32,
    value: Box<dyn Fn(&Detail) -> f64>,
}

fn curve(name: &str, rgb: [u8; 3], width: f32, value: impl Fn(&Detail) -> f64 + 'static) -> Curve {
    Curve { name: name.into(), color: Color32::from_rgb(rgb[0], rgb[1], rgb[2]), width, value: Box::new(value) }
}

/// Colours that stay apart on a dark background, for per-core lines.
fn core_color(i: usize, n: usize) -> Color32 {
    let h = i as f32 / n.max(1) as f32;
    egui::ecolor::Hsva::new(h, 0.55, 0.95, 1.0).into()
}

/// A pinged destination in the overview.
struct PingLine {
    name: String,
    color: Color32,
    id: Option<i64>,
    buckets: Vec<PingBucket>,
}

pub struct SystemView {
    store: Option<Store>,
    metric: Metric,
    range_ms: i64,
    per_core: bool,
    samples: Vec<Detail>,
    loaded: Option<(Instant, i64)>,
    pings: Vec<PingLine>,
    pings_loaded: Option<(Instant, i64)>,
}

impl SystemView {
    fn reload(&mut self) {
        // the collector writes every 5 s: reading more often finds nothing new
        if self.loaded.is_some_and(|(at, range)| range == self.range_ms && at.elapsed().as_secs() < 5) {
            return;
        }
        let now = crate::pinger::now_ms();
        self.samples = self.store.as_ref().and_then(|s| s.system(now - self.range_ms, now + 1).ok()).unwrap_or_default();
        self.loaded = Some((Instant::now(), self.range_ms));
    }

    fn unit(metric: Metric) -> Unit {
        match metric {
            Metric::Cpu | Metric::Pressure => Unit::Percent,
            Metric::Memory | Metric::Zram | Metric::Swap | Metric::Space => Unit::Bytes,
            Metric::Network | Metric::Disk => Unit::BytesPerSec,
        }
    }

    fn curves(&self, metric: Metric, per_core: bool) -> Vec<Curve> {
        let hue = metric.rgb();
        match metric {
            Metric::Cpu if per_core => {
                let n = self.samples.last().map_or(0, |d| d.cores.len());
                (0..n)
                    .map(|i| Curve {
                        name: format!("core {i}"),
                        color: core_color(i, n),
                        width: 1.2,
                        value: Box::new(move |d: &Detail| d.cores.get(i).copied().unwrap_or(0.0)),
                    })
                    .collect()
            }
            Metric::Cpu => vec![
                curve("busy", hue, 2.5, Detail::cpu_busy),
                curve("user", [0x62, 0xa0, 0xea], 1.5, |d| d.cpu_user),
                curve("system", [0xe0, 0x1b, 0x24], 1.5, |d| d.cpu_system),
                curve("waiting for disk (iowait)", [0xf6, 0xd3, 0x2d], 1.5, |d| d.cpu_iowait),
                curve("stolen by the hypervisor", [0x9a, 0x99, 0x96], 1.0, |d| d.cpu_steal),
                curve("tasks waited for a CPU (pressure)", [0xff, 0xff, 0xff], 1.0, |d| d.psi_cpu),
            ],
            Metric::Memory => vec![
                curve("really taken", hue, 2.5, Detail::mem_used),
                curve("available (headroom)", [0x57, 0xe3, 0x89], 1.5, |d| d.mem_available),
                curve("really available (+ room left in zram and disk swap)", [0xf6, 0xf5, 0xf4], 2.0, {
                    let zram = crate::system::zram_size();
                    move |d: &Detail| d.really_available(zram)
                }),
                curve("cache, given back on demand", [0x62, 0xa0, 0xea], 1.5, |d| d.mem_cache),
                // zram is compressed RAM, not swap: what it holds and what it costs
                curve("compressed RAM (zram): data held", Metric::Zram.rgb(), 1.5, |d| d.swap_zram),
                curve("compressed RAM: RAM it really takes", [0xdc, 0x8a, 0xdd], 1.5, |d| d.zram_ram),
                curve("swap on disk", [0xe0, 0x1b, 0x24], 1.5, |d| d.swap_disk),
                curve("installed", [0x9a, 0x99, 0x96], 1.0, |d| d.mem_total),
            ],
            Metric::Zram => {
                let size = crate::system::zram_size();
                vec![
                    curve("data held", hue, 2.5, |d| d.swap_zram),
                    curve("RAM it really takes", [0xdc, 0x8a, 0xdd], 1.5, |d| d.zram_ram),
                    curve("size", [0x9a, 0x99, 0x96], 1.0, move |_| size),
                ]
            }
            Metric::Swap => {
                let disk_size = (self.samples.last().map_or(0.0, |d| d.swap_total) - crate::system::zram_size()).max(0.0);
                vec![
                    curve("on disk", hue, 2.5, |d| d.swap_disk),
                    curve("size", [0x9a, 0x99, 0x96], 1.0, move |_| disk_size),
                ]
            }
            Metric::Network => vec![
                curve("in", hue, 2.0, |d| d.net_in),
                curve("out", [0xff, 0xa3, 0x48], 2.0, |d| d.net_out),
            ],
            Metric::Disk => vec![
                curve("read", [0x62, 0xa0, 0xea], 2.0, |d| d.disk_read),
                curve("written", [0xff, 0xa3, 0x48], 2.0, |d| d.disk_write),
                curve("tasks waited for I/O (pressure)", [0xff, 0xff, 0xff], 1.0, |d| d.psi_io),
            ],
            Metric::Space => vec![
                // samples from before disk space was recorded: none
                curve("used", hue, 2.5, |d| if d.fs_used > 0.0 { d.fs_used } else { f64::NAN }),
                curve("left", [0x57, 0xe3, 0x89], 1.5, |d| if d.fs_used > 0.0 { d.fs_avail } else { f64::NAN }),
                curve("size", [0x9a, 0x99, 0x96], 1.0, |d| if d.fs_used > 0.0 { d.fs_used + d.fs_avail } else { f64::NAN }),
            ],
            Metric::Pressure => vec![
                curve("CPU", Metric::Cpu.rgb(), 2.0, |d| d.psi_cpu),
                curve("memory", Metric::Memory.rgb(), 2.0, |d| d.psi_mem),
                curve("I/O", [0x62, 0xa0, 0xea], 2.0, |d| d.psi_io),
            ],
        }
    }

    fn ranges(&mut self, ui: &mut egui::Ui) {
        for (label, ms) in RANGES {
            if ui.selectable_label(self.range_ms == ms, label).clicked() {
                self.range_ms = ms;
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            self.ranges(ui);
            if self.metric == Metric::Cpu {
                ui.separator();
                ui.selectable_value(&mut self.per_core, false, "overall");
                ui.selectable_value(&mut self.per_core, true, "per core");
            }
        });
    }

    fn summary(&self, ui: &mut egui::Ui) {
        let Some(d) = self.samples.last() else { return };
        let g = |b: f64| format!("{:.1} G", b / 1024f64.powi(3));
        let text = match self.metric {
            Metric::Cpu => {
                let hot = d.cores.iter().filter(|c| **c >= 90.0).count();
                format!(
                    "{:.0} % busy (user {:.0}, system {:.0}), iowait {:.0} %, {hot} of {} cores above 90 %, CPU pressure {:.1} %",
                    d.cpu_busy(), d.cpu_user, d.cpu_system, d.cpu_iowait, d.cores.len(), d.psi_cpu
                )
            }
            Metric::Memory => format!(
                "{} really available, {} available of {}, {} of it cache; {} really taken; memory pressure {:.1} %\ncompressed RAM (zram): {} of data in {} of RAM; swap on disk: {}; {}",
                g(d.really_available(crate::system::zram_size())), g(d.mem_available), g(d.mem_total), g(d.mem_cache), g(d.mem_used()), d.psi_mem,
                g(d.swap_zram), g(d.zram_ram), g(d.swap_disk), swap_traffic(d)
            ),
            Metric::Zram => {
                let ratio = if d.zram_ram > 0.0 { d.swap_zram / d.zram_ram } else { 0.0 };
                format!(
                    "{} of data in {} of RAM ({ratio:.1}:1), {} of room; {}",
                    g(d.swap_zram), g(d.zram_ram), g((crate::system::zram_size() - d.swap_zram).max(0.0)), swap_traffic(d)
                )
            }
            Metric::Swap => format!(
                "{} on disk of {}; {}",
                g(d.swap_disk), g((d.swap_total - crate::system::zram_size()).max(0.0)), swap_traffic(d)
            ),
            Metric::Network => format!("in {}/s, out {}/s", bytes_short(d.net_in), bytes_short(d.net_out)),
            Metric::Disk => format!(
                "read {}/s, written {}/s, I/O pressure {:.1} %",
                bytes_short(d.disk_read), bytes_short(d.disk_write), d.psi_io
            ),
            Metric::Space if d.fs_used <= 0.0 => "system disk (/): not recorded yet, it is from pingtray's next start".to_string(),
            Metric::Space => format!(
                "system disk (/): {} left of {}, {:.0} % used",
                g(d.fs_avail), g(d.fs_used + d.fs_avail), d.fs_used * 100.0 / (d.fs_used + d.fs_avail).max(1.0)
            ),
            Metric::Pressure => format!("CPU {:.1} %, memory {:.1} %, I/O {:.1} % of the time something waited", d.psi_cpu, d.psi_mem, d.psi_io),
        };
        ui.label(RichText::new(text).strong());
        if self.metric != Metric::Cpu || !self.per_core {
            ui.weak("The shaded area around the main curve spans its lowest to highest value within each point.");
        }
    }

    fn plot(&self, ui: &mut egui::Ui) {
        let per_core = self.metric == Metric::Cpu && self.per_core;
        if !matches!(self.metric, Metric::Memory | Metric::Zram | Metric::Swap) {
            return self.chart(ui, "main", self.curves(self.metric, self.per_core), Self::unit(self.metric), !per_core, ui.available_height());
        }
        // what sits in swap says little; what moves through it is the real use
        let traffic = vec![
            curve("read back from compressed RAM or swap", [0x62, 0xa0, 0xea], 1.5, |d| d.swap_in),
            curve("pushed out to compressed RAM or swap", [0xe0, 0x1b, 0x24], 1.5, |d| d.swap_out),
        ];
        let small = 150.0;
        self.chart(ui, "main", self.curves(self.metric, self.per_core), Self::unit(self.metric), true, (ui.available_height() - small - 8.0).max(150.0));
        ui.add_space(8.0);
        self.chart(ui, "swap traffic", traffic, Unit::BytesPerSec, false, small);
    }

    fn chart(&self, ui: &mut egui::Ui, id: &str, curves: Vec<Curve>, unit: Unit, band: bool, height: f32) {
        let legend = Legend::default().position(egui_plot::Corner::LeftTop).follow_insertion_order(true);
        self.plot_curves(ui, self.metric, id, curves, unit, band, height, Some(legend));
    }

    #[allow(clippy::too_many_arguments)]
    fn plot_curves(
        &self,
        ui: &mut egui::Ui,
        metric: Metric,
        id: &str,
        curves: Vec<Curve>,
        unit: Unit,
        band: bool,
        height: f32,
        legend: Option<Legend>,
    ) -> egui::Response {
        let now = crate::pinger::now_ms() as f64 / 1000.0;
        let from = now - self.range_ms as f64 / 1000.0;
        let buckets = bucketed(&self.samples, &curves, from, now);
        // a sample every 5 s: a hole longer than a few points means pingtray was off
        let gap_s = (3.0 * (now - from) / MAX_POINTS as f64).max(20.0);
        let top = match unit {
            Unit::Percent if metric == Metric::Cpu => 100.0,
            _ => buckets.iter().flat_map(|b| b.max.iter().copied()).fold(0.0, f64::max).max(match unit {
                Unit::Percent => 5.0,
                Unit::Bytes => 1024f64.powi(3),
                Unit::BytesPerSec => 100e3,
                Unit::Millis => 20.0,
            }) * 1.05,
        };
        let mut plot = time_plot(("system", metric.key(), self.per_core, id.to_string()), height, unit);
        if let Some(l) = legend {
            plot = plot.legend(l);
        }
        plot.show(ui, |pui| {
                pui.set_auto_bounds([false, false]);
                pui.set_plot_bounds_x(from..=now);
                pui.set_plot_bounds_y(0.0..=top);
                for (k, c) in curves.iter().enumerate() {
                    for run in runs(&buckets, gap_s) {
                        // the main curve's spread within each point, as smoke: one
                        // quad per step, since egui_plot fills a polygon as a fan
                        // from its first point and a long band is far from convex
                        if k == 0 && band {
                            for w in run.windows(2) {
                                let quad = vec![[w[0].t, w[0].max[k]], [w[1].t, w[1].max[k]], [w[1].t, w[1].min[k]], [w[0].t, w[0].min[k]]];
                                pui.polygon(
                                    Polygon::new("", PlotPoints::from(quad))
                                        .fill_color(c.color.gamma_multiply(0.18))
                                        .stroke(egui::Stroke::NONE)
                                        .allow_hover(false),
                                );
                            }
                        }
                        let pts: Vec<[f64; 2]> = run.iter().map(|b| [b.t, b.mean[k]]).collect();
                        pui.line(Line::new(c.name.clone(), PlotPoints::from(pts)).color(c.color).width(c.width));
                    }
                }
            })
            .response
    }
}

/// Whether swap is in use now, not just occupied.
fn swap_traffic(d: &Detail) -> String {
    if d.swap_in + d.swap_out < 4096.0 {
        "nothing moving in or out of compressed RAM or swap".into()
    } else {
        format!("moving: {}/s in, {}/s out", bytes_short(d.swap_in), bytes_short(d.swap_out))
    }
}

/// Mean, min and max of each curve over one span of time.
struct Bucket {
    t: f64,
    mean: Vec<f64>,
    min: Vec<f64>,
    max: Vec<f64>,
}

/// Stretches without a hole: no line across the time pingtray was not running.
fn runs(buckets: &[Bucket], gap_s: f64) -> Vec<&[Bucket]> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=buckets.len() {
        if i == buckets.len() || buckets[i].t - buckets[i - 1].t > gap_s {
            out.push(&buckets[start..i]);
            start = i;
        }
    }
    out
}

/// Samples merged so that a long range stays at MAX_POINTS per curve; a
/// short one keeps every sample.
fn bucketed(samples: &[Detail], curves: &[Curve], from_s: f64, to_s: f64) -> Vec<Bucket> {
    let span_ms = ((to_s - from_s) * 1000.0 / MAX_POINTS as f64).max(1.0) as i64;
    let mut out: Vec<Bucket> = Vec::new();
    let mut key = i64::MIN;
    let mut n = 0.0;
    for d in samples {
        // a curve without data then (NaN) leaves a gap, not a line at 0
        if curves.iter().any(|c| (c.value)(d).is_nan()) {
            continue;
        }
        let k = d.ts_ms / span_ms;
        if k != key || out.is_empty() {
            if let Some(b) = out.last_mut() {
                b.mean.iter_mut().for_each(|m| *m /= n);
            }
            key = k;
            n = 0.0;
            out.push(Bucket {
                t: d.ts_ms as f64 / 1000.0,
                mean: vec![0.0; curves.len()],
                min: vec![f64::INFINITY; curves.len()],
                max: vec![f64::NEG_INFINITY; curves.len()],
            });
        }
        let b = out.last_mut().expect("pushed");
        n += 1.0;
        for (i, c) in curves.iter().enumerate() {
            let v = (c.value)(d);
            b.mean[i] += v;
            b.min[i] = b.min[i].min(v);
            b.max[i] = b.max[i].max(v);
        }
    }
    if let Some(b) = out.last_mut() {
        b.mean.iter_mut().for_each(|m| *m /= n);
    }
    out
}

/// Round steps: 1, 2 or 5 G and so on for memory, the usual decimal ones else.
fn value_grid(input: egui_plot::GridInput, unit: Unit) -> Vec<GridMark> {
    let scale = if unit == Unit::Bytes { 1024f64.powi(3) } else { 1.0 };
    let (min, max) = (input.bounds.0 / scale, input.bounds.1 / scale);
    let span = (max - min).max(1e-9);
    let step = |target: f64| {
        let raw = span / target;
        let p = 10f64.powf(raw.log10().floor());
        [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * p).find(|s| *s >= raw).unwrap_or(10.0 * p)
    };
    let (major, minor) = (step(6.0), step(30.0));
    let mut marks = Vec::new();
    let mut v = (min / minor).ceil() * minor;
    while v <= max + 1e-9 {
        let on_major = ((v / major).round() * major - v).abs() < minor * 0.01;
        marks.push(GridMark { value: v * scale, step_size: if on_major { major } else { minor } * scale });
        v += minor;
    }
    marks
}

fn fmt_value(v: f64, unit: Unit) -> String {
    match unit {
        Unit::Percent => format!("{v:.0} %"),
        Unit::Bytes => {
            let g = v / 1024f64.powi(3);
            if g >= 10.0 || g.fract().abs() < 1e-6 { format!("{g:.0} G") } else { format!("{g:.1} G") }
        }
        Unit::BytesPerSec => format!("{}/s", bytes_short(v)),
        Unit::Millis => format!("{v:.0} ms"),
    }
}

/// A plot over time that only shows: no zoom or drag, one shared time cursor.
fn time_plot<'a>(id: impl std::hash::Hash + std::fmt::Debug, height: f32, unit: Unit) -> Plot<'a> {
    Plot::new(id)
        .height(height)
        .link_axis("time", [true, false])
        .link_cursor("time", [true, false])
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_drag(false)
        .allow_double_click_reset(false)
        .x_grid_spacer(crate::viewer::time_grid)
        .x_axis_formatter(|m, _| crate::viewer::fmt_axis(m))
        .y_axis_formatter(move |m: GridMark, _| fmt_value(m.value, unit))
        .y_grid_spacer(move |input| value_grid(input, unit))
        .label_formatter(move |pos| {
            let (name, p) = match pos {
                HoverPosition::NearDataPoint { plot_name, position, .. } => (*plot_name, *position),
                HoverPosition::Elsewhere { position } => ("", *position),
            };
            let at = chrono::TimeZone::timestamp_opt(&chrono::Local, p.x as i64, 0)
                .single()
                .map(|t| t.format("%a %H:%M:%S").to_string())
                .unwrap_or_default();
            Some(if name.is_empty() { at } else { format!("{name}: {}\n{at}", fmt_value(p.y, unit)) })
        })
}

/// The one figure that sums up a metric, for the overview.
fn headline(m: Metric, d: &Detail) -> String {
    let g = |b: f64| format!("{:.0} G", b / 1024f64.powi(3));
    match m {
        Metric::Cpu => format!("{:.0} % busy", d.cpu_busy()),
        Metric::Memory => format!("{} available of {}", g(d.mem_available), g(d.mem_total)),
        Metric::Zram => format!("{} held in {} of RAM", g(d.swap_zram), g(d.zram_ram)),
        Metric::Swap => format!("{} on disk", g(d.swap_disk)),
        Metric::Network => format!("in {}/s, out {}/s", bytes_short(d.net_in), bytes_short(d.net_out)),
        Metric::Disk => format!("read {}/s, written {}/s", bytes_short(d.disk_read), bytes_short(d.disk_write)),
        Metric::Space if d.fs_used <= 0.0 => "not recorded yet".into(),
        Metric::Space => format!("{} left of {}", g(d.fs_avail), g(d.fs_used + d.fs_avail)),
        Metric::Pressure => format!("CPU {:.0} %, memory {:.0} %, I/O {:.0} %", d.psi_cpu, d.psi_mem, d.psi_io),
    }
}

impl SystemView {
    pub fn new(cfg: &Config) -> SystemView {
        let store = Store::open(&crate::config::db_path()).ok();
        let rows = store.as_ref().and_then(|s| s.targets().ok()).unwrap_or_default();
        let pings = cfg
            .targets
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let [r, g, b] = crate::colors::TARGETS[i % crate::colors::TARGETS.len()];
                PingLine {
                    name: t.name.clone(),
                    color: Color32::from_rgb(r, g, b),
                    id: rows.iter().find(|r| r.kind == "icmp" && r.name == t.name).map(|r| r.id),
                    buckets: Vec::new(),
                }
            })
            .collect();
        SystemView {
            store,
            metric: Metric::Cpu,
            // PINGTRAY_SNAPSHOT_RANGE=7d (one of the range buttons): start there (snapshots)
            range_ms: std::env::var("PINGTRAY_SNAPSHOT_RANGE")
                .ok()
                .and_then(|r| RANGES.iter().find(|(l, _)| l.replace(' ', "").starts_with(&r)).map(|(_, ms)| *ms))
                .unwrap_or(3_600_000),
            // PINGTRAY_SNAPSHOT_CORES=1: start per core (snapshots)
            per_core: std::env::var_os("PINGTRAY_SNAPSHOT_CORES").is_some(),
            samples: Vec::new(),
            loaded: None,
            pings,
            pings_loaded: None,
        }
    }

    /// Whether there is something to draw.
    pub fn ready(&self) -> bool {
        !self.samples.is_empty()
    }

    fn reload_pings(&mut self) {
        // one bucket is what a new reading would add: no need to read more often
        let bucket_ms = (self.range_ms / 300).max(10_000);
        if self.pings_loaded.is_some_and(|(at, range)| range == self.range_ms && (at.elapsed().as_millis() as i64) < bucket_ms) {
            return;
        }
        let now = crate::pinger::now_ms();
        if let Some(store) = &self.store {
            for p in &mut self.pings {
                p.buckets = p.id.and_then(|id| store.buckets(id, now - self.range_ms, now + 1, bucket_ms).ok()).unwrap_or_default();
            }
        }
        self.pings_loaded = Some((Instant::now(), self.range_ms));
    }

    /// One metric, in full.
    pub fn page(&mut self, ui: &mut egui::Ui, metric: Metric) {
        self.metric = metric;
        self.reload();
        egui::CentralPanel::default().show(ui, |ui| {
            self.controls(ui);
            ui.add_space(4.0);
            if self.samples.is_empty() {
                no_samples(ui);
            } else {
                self.summary(ui);
                ui.add_space(4.0);
                self.plot(ui);
            }
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
    }

    /// Every graph, small; gives the page to open when one is clicked.
    pub fn overview(&mut self, ui: &mut egui::Ui) -> Option<Page> {
        const COLUMNS: usize = 3;
        self.reload();
        self.reload_pings();
        let mut open = None;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                self.ranges(ui);
                ui.separator();
                ui.weak("Click a graph to open it in full.");
            });
            ui.add_space(4.0);
            let pages: Vec<Page> = std::iter::once(Page::Connection).chain(Metric::ALL.into_iter().map(Page::System)).collect();
            let rows = pages.len().div_ceil(COLUMNS);
            let title_h = 24.0;
            let height = (ui.available_height() / rows as f32 - title_h - 2.0 * ui.spacing().item_spacing.y).max(90.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                for row in pages.chunks(COLUMNS) {
                    ui.columns(COLUMNS, |cols| {
                        for (ui, &page) in cols.iter_mut().zip(row) {
                            if self.small(ui, page, height) {
                                open = Some(page);
                            }
                        }
                    });
                }
            });
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
        open
    }

    /// One graph of the overview; true when clicked.
    fn small(&self, ui: &mut egui::Ui, page: Page, height: f32) -> bool {
        let (title, color, text) = match page {
            Page::System(m) => {
                let [r, g, b] = m.rgb();
                (m.title(), Color32::from_rgb(r, g, b), self.samples.last().map(|d| headline(m, d)).unwrap_or_default())
            }
            _ => {
                let last = |p: &PingLine| match p.buckets.last().map(|b| b.pcts) {
                    None => format!("{} …", p.name),
                    Some(None) => format!("{} lost", p.name),
                    Some(Some(v)) => format!("{} {:.0} ms", p.name, v[MEDIAN]),
                };
                ("Connection", Color32::WHITE, self.pings.iter().map(last).collect::<Vec<_>>().join(", "))
            }
        };
        let head = ui.horizontal(|ui| {
            let link = ui.add(egui::Label::new(RichText::new(title).color(color).strong()).sense(egui::Sense::click()));
            ui.add(egui::Label::new(RichText::new(text).weak()).truncate());
            link.clicked()
        });
        let plot = match page {
            Page::System(m) => {
                let mut curves = self.curves(m, false);
                // the lines that tell the story; the full page has the rest
                match m {
                    Metric::Cpu => curves.truncate(1),
                    Metric::Memory => curves.truncate(2),
                    Metric::Disk => curves.truncate(2),
                    _ => {}
                }
                self.plot_curves(ui, m, "overview", curves, Self::unit(m), true, height, None)
            }
            _ => self.ping_plot(ui, height),
        };
        let plot = plot.on_hover_cursor(egui::CursorIcon::PointingHand);
        head.inner || plot.clicked()
    }

    fn ping_plot(&self, ui: &mut egui::Ui, height: f32) -> egui::Response {
        let now = crate::pinger::now_ms() as f64 / 1000.0;
        let from = now - self.range_ms as f64 / 1000.0;
        let mut medians: Vec<f64> = self.pings.iter().flat_map(|p| p.buckets.iter().filter_map(|b| b.pcts.map(|v| v[MEDIAN]))).collect();
        medians.sort_by(f64::total_cmp);
        // one spike must not flatten the rest
        let top = if medians.is_empty() { 20.0 } else { (crate::icon::percentile(&medians, 0.98) * 1.3).max(20.0) };
        time_plot(("overview", "connection"), height, Unit::Millis)
            .show(ui, |pui| {
                pui.set_auto_bounds([false, false]);
                pui.set_plot_bounds_x(from..=now);
                pui.set_plot_bounds_y(0.0..=top);
                for p in &self.pings {
                    // a bucket with nothing back breaks the line
                    for run in p.buckets.split(|b| b.pcts.is_none()) {
                        let pts: Vec<[f64; 2]> =
                            run.iter().filter_map(|b| b.pcts.map(|v| [b.ts_ms as f64 / 1000.0, v[MEDIAN].min(top)])).collect();
                        if !pts.is_empty() {
                            pui.line(Line::new(p.name.clone(), PlotPoints::from(pts)).color(p.color).width(1.8));
                        }
                    }
                }
            })
            .response
    }
}

fn no_samples(ui: &mut egui::Ui) {
    ui.centered_and_justified(|ui| ui.label("No system samples yet: the pingtray tray records them every 5 s while it runs."));
}

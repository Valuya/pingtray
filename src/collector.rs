//! Long-running process: pings, stores history, feeds the tray icon.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::sync::mpsc;

use crate::config::{self, Config};
use crate::icon::{self, Column, Current, IconData, IconSink, Thresholds};
use crate::pinger::{self, Kind, Sample};
use crate::store::Store;
use crate::tray::{TrayHandle, TrayState};

/// Recent samples per target, for the icon and the tooltip.
struct Live {
    names: Vec<String>,
    recent: Vec<VecDeque<(i64, Option<f64>)>>,
    /// Last HTTP probe per target: total ms, or `None` when it failed.
    last_http: Vec<Option<Option<f64>>>,
    keep_ms: i64,
    columns: usize,
    column_ms: i64,
    /// Window for the number shown in the icon.
    current_ms: i64,
}

const TOOLTIP_WINDOW_MS: i64 = 300_000;

impl Live {
    fn new(cfg: &Config) -> Live {
        let column_ms = (cfg.icon_column_secs * 1000.0) as i64;
        Live {
            names: cfg.targets.iter().map(|t| t.name.clone()).collect(),
            recent: vec![VecDeque::new(); cfg.targets.len()],
            last_http: vec![None; cfg.targets.len()],
            keep_ms: TOOLTIP_WINDOW_MS.max(column_ms * cfg.icon_columns as i64),
            columns: cfg.icon_columns,
            column_ms,
            current_ms: ((cfg.interval_secs * 2.5).max(5.0) * 1000.0) as i64,
        }
    }

    fn push_http(&mut self, s: &Sample) {
        self.last_http[s.target] = Some(s.rtt.map(|d| d.as_secs_f64() * 1000.0));
    }

    fn push(&mut self, s: &Sample) {
        let q = &mut self.recent[s.target];
        q.push_back((s.ts_ms, s.rtt.map(|d| d.as_secs_f64() * 1000.0)));
        while q.front().is_some_and(|(ts, _)| *ts < s.ts_ms - self.keep_ms) {
            q.pop_front();
        }
    }

    /// Samples of one target (`Some(index)`) or of all of them, in a time range.
    fn pooled(&self, which: Option<usize>, from_ms: i64, to_ms: i64) -> Vec<Option<f64>> {
        self.recent
            .iter()
            .enumerate()
            .filter(|(i, _)| which.is_none_or(|w| w == *i))
            .map(|(_, q)| q)
            .flat_map(|q| q.iter().filter(|(ts, _)| *ts >= from_ms && *ts < to_ms).map(|(_, v)| *v))
            .collect()
    }

    fn icon_data(&self, now_ms: i64, which: Option<usize>) -> IconData {
        // columns aligned on wall-clock slices, the last one still filling
        let end = (now_ms / self.column_ms + 1) * self.column_ms;
        let columns = (0..self.columns)
            .map(|i| {
                let from = end - (self.columns - i) as i64 * self.column_ms;
                Column::from_samples(&self.pooled(which, from, from + self.column_ms))
            })
            .collect();
        let latest = Column::from_samples(&self.pooled(which, now_ms - self.current_ms, now_ms + 1));
        let current = match latest.pcts {
            Some(p) => Current::Ms(p[2]),
            None if latest.count > 0 => Current::Lost,
            None => Current::Unknown,
        };
        IconData { current, columns }
    }

    /// One line per target, for the top of the menu.
    fn status_lines(&self, which: Option<usize>) -> Vec<String> {
        self.names
            .iter()
            .zip(&self.recent)
            .enumerate()
            .map(|(i, (name, q))| {
                let last = match q.back() {
                    None => "…".to_string(),
                    Some((_, None)) => "lost".to_string(),
                    Some((_, Some(ms))) => format!("{ms:.0} ms"),
                };
                let lost = q.iter().filter(|(_, v)| v.is_none()).count();
                let loss = if q.is_empty() { 0.0 } else { 100.0 * lost as f64 / q.len() as f64 };
                let mark = if which.is_none_or(|w| w == i) { "● " } else { "○ " };
                let http = match self.last_http[i] {
                    None => String::new(),
                    Some(None) => ", HTTP failed".to_string(),
                    Some(Some(ms)) => format!(", HTTP {ms:.0} ms"),
                };
                format!("{mark}{name}: ping {last}{http}, loss {loss:.1} % (5 min)")
            })
            .collect()
    }

    fn tooltip(&self, cfg: &Config, which: Option<usize>) -> String {
        let mut lines: Vec<String> = self
            .names
            .iter()
            .zip(&self.recent)
            .enumerate()
            .map(|(i, (name, q))| {
                let last = match q.back() {
                    None => "…".to_string(),
                    Some((_, None)) => "lost".to_string(),
                    Some((_, Some(ms))) => format!("{ms:.1} ms"),
                };
                let lost = q.iter().filter(|(_, v)| v.is_none()).count();
                let loss = if q.is_empty() { 0.0 } else { 100.0 * lost as f64 / q.len() as f64 };
                let mark = if which.is_none_or(|w| w == i) { "▸ " } else { "   " };
                format!("{mark}{name}: {last}, loss {loss:.0}% over 5 min")
            })
            .collect();
        lines.push(String::new());
        lines.push(format!(
            "{}The number is the median reply time now. The graph covers {} min, top = {} ms:\n\
             the line is the median, coloured by loss; the grey around it is the spread.",
            if which.is_none() { "All targets pooled (▸). " } else { "" },
            (self.columns as f64 * cfg.icon_column_secs / 60.0).round(),
            icon::ceiling_ms(&self.icon_data(crate::pinger::now_ms(), which).columns)
        ));
        lines.join("\n")
    }
}

struct TrayFeed {
    handle: TrayHandle,
    sink: Option<IconSink>,
    base: TrayState,
    thresholds: Thresholds,
    height: usize,
    last: Option<Instant>,
    /// What the tray shows now: icon, tooltip, menu lines.
    shown: Option<(Option<PathBuf>, String, Vec<String>)>,
}

impl TrayFeed {
    async fn refresh(&mut self, live: &Live, cfg: &Config) {
        // every update makes the panel reload the icon and rebuild the menu:
        // keep them rare
        if self.last.is_some_and(|t| t.elapsed() < TRAY_REFRESH) {
            return;
        }
        self.last = Some(Instant::now());
        let which = crate::tray::selected_target(&self.base.selection);
        let data = live.icon_data(pinger::now_ms(), which);
        let (w, h, rgba) = icon::render(&data, self.height, self.thresholds);
        let svg = crate::svg_icon::ping(&data, self.height as f64, self.thresholds);
        let icon_file = self.sink.as_mut().and_then(|s| {
            s.write_svg(&svg).map_err(|e| tracing::warn!("writing icon: {e}")).ok()
        });
        let tooltip = live.tooltip(cfg, which);
        let status = live.status_lines(which);
        let shown = (icon_file.clone(), tooltip.clone(), status.clone());
        if self.shown.as_ref() == Some(&shown) {
            return;
        }
        self.shown = Some(shown);
        let state = TrayState {
            icon_file,
            pixmap: (w, h, icon::rgba_to_argb(rgba)),
            tooltip,
            status,
            ..self.base.clone()
        };
        self.handle.update(state).await;
    }
}

/// Shortest time between two tray updates.
const TRAY_REFRESH: Duration = Duration::from_secs(5);

/// Set in the environment of a collector restarted for new settings.
pub const RESTARTED: &str = "PINGTRAY_RESTARTED";

fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Restarts this process (same arguments) when the config file changes:
/// simpler and safer than reconfiguring pingers, endpoint and tray live.
fn watch_config(path: PathBuf) {
    std::thread::spawn(move || {
        let start = modified(&path);
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = modified(&path);
            if now.is_some() && now != start {
                // let the writer finish
                std::thread::sleep(Duration::from_millis(300));
                if let Err(e) = Config::load(&path) {
                    tracing::error!("new settings not applied: {e}");
                    continue;
                }
                tracing::info!("settings changed, restarting");
                restart();
            }
        }
    });
}

/// Logout (SIGTERM, SIGHUP) and Ctrl-C leave like Quit: tray items closed
/// first.
fn exit_on_signals() {
    use tokio::signal::unix::{SignalKind, signal};
    for kind in [SignalKind::terminate(), SignalKind::hangup(), SignalKind::interrupt()] {
        let Ok(mut stream) = signal(kind) else { continue };
        tokio::spawn(async move {
            stream.recv().await;
            tracing::info!("signal {}, leaving", kind.as_raw_value());
            // exit() runs its own runtime: not from inside this one
            drop(std::thread::spawn(|| crate::tray::exit()));
        });
    }
}

fn restart() {
    let Ok(exe) = crate::tray::own_exe() else { return };
    // a new process, not exec(): the tray is registered on D-Bus under a name
    // containing the PID, and reusing it confuses the panel
    let started = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(RESTARTED, "1")
        .spawn();
    match started {
        // the new one waits for our lock, released on exit
        Ok(_) => crate::tray::exit(),
        Err(e) => tracing::error!("restart failed: {e}"),
    }
}

/// Charging mode: the policy loop, and its tray icon.
async fn start_power(cfg: &Config, config_path: &std::path::Path, with_tray: bool) {
    use crate::power::{Action, Status};
    use crate::tray::{PowerTrayHandle, PowerTrayState};
    let automatic = Arc::new(std::sync::atomic::AtomicBool::new(crate::power::load_automatic()));
    let base = PowerTrayState { automatic: automatic.clone(), config_path: config_path.to_path_buf(), threshold: 80, ..Default::default() };
    let handle = if with_tray { PowerTrayHandle::spawn(base.clone()).await } else { None };
    let mut sink = IconSink::new(&config::runtime_dir().join("power-icons")).ok();
    let rt = tokio::runtime::Handle::current();
    let height = cfg.icon_height;
    let mut last_shown = None;
    crate::power::spawn(cfg.power.clone(), cfg.location.max_gap_ms(), automatic, move |s: &Status| {
        let automatic_now = s.automatic;
        let Some(handle) = &handle else { return };
        let b = s.battery;
        let (w, h, rgba) = icon::render_battery(b.percentage, b.preserve, b.end_threshold, b.charging, height);
        let svg = crate::svg_icon::battery(b.percentage, b.preserve, b.end_threshold, b.charging, s.automatic, height as f64);
        let icon_file = sink.as_mut().and_then(|k| k.write_svg(&svg).ok());
        let how = if s.automatic { "Automatic" } else { "Manual" };
        let mode = if b.preserve {
            format!("{how}: preserve battery health, stops at {} %", b.end_threshold)
        } else {
            format!("{how}: maximize charge, charges to 100 %")
        };
        let power = match (b.plugged, b.charging) {
            (true, true) => "plugged in, charging",
            (true, false) => "plugged in",
            (false, _) => "on battery",
        };
        let mut status = vec![format!("Battery {:.0} %, {power}", b.percentage), mode];
        status.push(match &s.reason {
            Some(r) => format!("Travelling ({r})"),
            None => "Not travelling".to_string(),
        });
        if let (true, Some((action, why))) = (s.automatic, &s.last_action) {
            let what = if *action == Action::Maximize { "Switched to maximize" } else { "Switched to preserve" };
            status.push(format!("{what}: {why}"));
        }
        // nothing new to show: no update, the panel would redo its work
        let shown = (icon_file.clone(), status.clone(), automatic_now, b.preserve);
        if last_shown.as_ref() == Some(&shown) {
            return;
        }
        last_shown = Some(shown);
        let state = PowerTrayState {
            icon_file,
            pixmap: (w, h, icon::rgba_to_argb(rgba)),
            status,
            preserve: b.preserve,
            threshold: b.end_threshold,
            ..base.clone()
        };
        rt.block_on(handle.update(state));
    });
}

/// This computer's load: one tray icon per chosen metric, read every
/// second, shown at most every 5 s and only when the image or menu changed.
async fn start_system(cfg: &Config, config_path: &std::path::Path) {
    use crate::system::{History, Metric};
    use crate::tray::{SystemTrayHandle, SystemTrayState};
    let mut icons = Vec::new();
    for &metric in &cfg.system.metrics {
        let state = SystemTrayState { metric, icon_file: None, status: Vec::new(), config_path: config_path.to_path_buf() };
        let Some(handle) = SystemTrayHandle::spawn(state.clone()).await else { continue };
        let Ok(sink) = IconSink::new(&config::runtime_dir().join("system-icons").join(metric.key())) else { continue };
        icons.push((handle, sink, state, None::<(Option<PathBuf>, Vec<String>)>));
    }
    if icons.is_empty() {
        return;
    }
    let columns = cfg.icon_columns.max(2);
    let column_ms = (cfg.icon_column_secs * 1000.0) as i64;
    let height = cfg.icon_height as f64;
    let store = Store::open(&config::db_path()).map_err(|e| tracing::warn!("system samples not kept: {e:#}")).ok();
    tokio::spawn(async move {
        let mut history = History::new(columns as i64 * column_ms + column_ms);
        let mut recorder = crate::system::Recorder::new();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last_shown: Option<Instant> = None;
        let mut last_pruned: Option<Instant> = None;
        loop {
            tick.tick().await;
            let now = crate::pinger::now_ms();
            let Some(reading) = history.sample(now) else { continue };
            if last_shown.is_some_and(|t| t.elapsed() < TRAY_REFRESH) {
                continue;
            }
            last_shown = Some(Instant::now());
            // the system window's data: what changed over these few seconds
            if let (Some(store), Some(detail)) = (&store, recorder.sample(now)) {
                if let Err(e) = store.insert_system(&detail) {
                    tracing::warn!("system sample: {e:#}");
                }
                if last_pruned.is_none_or(|t| t.elapsed() >= Duration::from_secs(3600)) {
                    last_pruned = Some(Instant::now());
                    let _ = store.prune_system(now - crate::system::KEEP_MS);
                }
            }
            for (handle, sink, base, shown) in &mut icons {
                let metric: Metric = base.metric;
                let cols = history.columns(metric, now, columns, column_ms);
                let glyph = crate::svg_icon::Glyph::of(metric);
                let svg = if metric == Metric::Space {
                    crate::svg_icon::pie(glyph, &reading.label(metric), reading.value(metric), metric.rgb(), height)
                } else {
                    crate::svg_icon::metric(glyph, &reading.label(metric), &cols, history.ceiling(metric, &cols), metric.rgb(), height)
                };
                let icon_file = sink.write_svg(&svg).ok();
                let status = reading.status(metric);
                let now_shown = (icon_file.clone(), status.clone());
                if shown.as_ref() == Some(&now_shown) {
                    continue;
                }
                *shown = Some(now_shown);
                handle.update(SystemTrayState { icon_file, status, ..base.clone() }).await;
            }
        }
    });
}

/// Phone positions: HTTP endpoint and watched folder, when configured.
fn start_location_inputs(cfg: &Config) {
    let loc = &cfg.location;
    if loc.listen.is_some() {
        // the phone posts to <hostname>.local: keep that name ours
        crate::mdns::spawn_watchdog();
    }
    crate::nmea::spawn(&loc.nmea, config::db_path());
    if loc.adb {
        // apps on the phone reach the endpoint at 127.0.0.1 through adb reverse
        let port = loc.listen.as_deref().and_then(|l| l.rsplit(':').next()?.parse().ok());
        crate::adb::spawn(config::db_path(), port);
    }
    if loc.geoclue {
        crate::geoclue::ensure_desktop_file();
        // every ping within max_gap of a position, but never more than a scan a minute
        let every = Duration::from_secs_f64((loc.max_gap_secs / 2.0).clamp(60.0, 300.0));
        crate::geoclue::spawn(config::db_path(), every);
    }
    if let Some(listen) = &loc.listen {
        let started = listen
            .parse()
            .map_err(anyhow::Error::from)
            .and_then(|addr| crate::location::spawn_server(addr, loc.token.clone(), loc.plain_http, config::db_path()));
        if let Err(e) = started {
            tracing::error!("location endpoint: {e}");
        }
    }
    if let Some(dir) = loc.watch_dir() {
        tracing::info!("watching {} for position files", dir.display());
        crate::location::spawn_dir_watcher(dir, config::db_path());
    }
}

pub async fn run(cfg: Config, config_path: PathBuf, with_tray: bool) -> Result<()> {
    let cfg = Arc::new(cfg);
    if cfg.targets.is_empty() {
        anyhow::bail!("no [[target]] in {}", config_path.display());
    }
    let mut store = Store::open(&config::db_path())?;
    let ids = cfg
        .targets
        .iter()
        .map(|t| store.upsert_target(&t.name, &t.host, Kind::Icmp.as_str()))
        .collect::<Result<Vec<_>>>()?;
    let http_ids = cfg
        .targets
        .iter()
        .map(|t| t.http.as_ref().map(|u| store.upsert_target(&t.name, u, Kind::Http.as_str())).transpose())
        .collect::<Result<Vec<_>>>()?;

    start_location_inputs(&cfg);
    watch_config(config_path.clone());
    exit_on_signals();
    crate::memalarm::spawn(cfg.memory_alarm.clone());
    crate::hotspot::spawn_auto(cfg.hotspot.clone(), config_path.clone());
    crate::dyndns::spawn(cfg.dyndns.clone());

    let (tx, mut rx) = mpsc::channel::<Sample>(256);
    pinger::spawn_http(cfg.clone(), tx.clone());
    pinger::spawn_all(cfg.clone(), tx)?;

    let mut live = Live::new(&cfg);
    // start with a full icon after a restart
    let since = pinger::now_ms() - live.keep_ms;
    for (idx, id) in ids.iter().enumerate() {
        for (ts_ms, rtt) in store.samples_since(*id, since)? {
            live.recent[idx].push_back((ts_ms, rtt));
        }
    }
    let mut tray = None;
    if with_tray {
        let choices: Vec<String> = cfg.targets.iter().map(|t| t.name.clone()).collect();
        let selection = crate::tray::load_selection(&choices, cfg.tray_target.as_deref());
        let base = TrayState {
            tooltip: "starting…".into(),
            config_path: config_path.clone(),
            choices,
            selection,
            ..Default::default()
        };
        if let Some(handle) = TrayHandle::spawn(base.clone()).await {
            let sink = IconSink::new(&config::runtime_dir().join("icons"))
                .map_err(|e| tracing::warn!("icon directory: {e}"))
                .ok();
            let thresholds = Thresholds { warn_ms: cfg.warn_ms, bad_ms: cfg.bad_ms };
            tray = Some(TrayFeed { handle, sink, base, thresholds, height: cfg.icon_height, last: None, shown: None });
        }
    }

    if with_tray {
        start_system(&cfg, &config_path).await;
    }
    if cfg.power.enabled {
        start_power(&cfg, &config_path, with_tray).await;
    }

    let retention_ms = cfg.retention_days as i64 * 86_400_000;
    let mut pending = Vec::new();
    let mut pending_http = Vec::new();
    let mut last_flush = Instant::now();
    let mut last_purge: Option<Instant> = None;

    while let Some(s) = rx.recv().await {
        let us = |d: Duration| d.as_micros().min(u32::MAX as u128) as u32;
        let rtt_us = s.rtt.map(us);
        match s.kind {
            Kind::Icmp => {
                live.push(&s);
                pending.push((ids[s.target], s.ts_ms, rtt_us));
            }
            Kind::Http => {
                live.push_http(&s);
                let Some(id) = http_ids[s.target] else { continue };
                pending.push((id, s.ts_ms, rtt_us));
                if let Some(p) = s.http {
                    pending_http.push((id, s.ts_ms, [us(p.dns), us(p.connect), us(p.tls), us(p.wait)], p.status));
                }
            }
        }

        if last_flush.elapsed() >= cfg.interval().mul_f64(0.9) {
            last_flush = Instant::now();
            let batch = std::mem::take(&mut pending);
            let details = std::mem::take(&mut pending_http);
            tokio::task::block_in_place(|| {
                store.insert_samples(&batch)?;
                store.insert_http_details(&details)
            })
            .unwrap_or_else(|e| tracing::error!("storing samples: {e}"));
            if last_purge.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
                last_purge = Some(Instant::now());
                let cutoff = pinger::now_ms() - retention_ms;
                match tokio::task::block_in_place(|| store.purge_before(cutoff)) {
                    Ok(n) if n > 0 => tracing::info!("purged {n} old samples"),
                    Ok(_) => {}
                    Err(e) => tracing::error!("purging: {e}"),
                }
            }
        }
        if let Some(tray) = &mut tray {
            tray.refresh(&live, &cfg).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Target;

    #[test]
    fn columns_pool_targets_and_current_is_median() {
        let mut cfg = Config::default();
        cfg.icon_columns = 2;
        cfg.icon_column_secs = 10.0;
        cfg.targets = vec![
            Target { name: "a".into(), host: "a".into(), http: None },
            Target { name: "b".into(), host: "b".into(), http: None },
        ];
        let mut live = Live::new(&cfg);
        let ms = |v: u64| Some(Duration::from_millis(v));
        for (target, ts_ms, rtt) in [(0, 1_000, ms(10)), (1, 1_000, None), (0, 12_000, ms(20)), (1, 12_000, ms(40))] {
            live.push(&Sample { target, ts_ms, rtt, http: None, kind: Kind::Icmp });
        }
        let d = live.icon_data(13_000, None);
        assert_eq!(d.columns[0].loss, 0.5);
        assert_eq!(d.columns[1].pcts.unwrap()[2], 30.0);
        assert_eq!(d.current, Current::Ms(30.0));
    }
}

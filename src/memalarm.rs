//! A beep before memory runs out. On 13/11/2026 systemd-oomd killed GNOME
//! Shell (and every app with it) when swap was full, after 45 minutes of
//! silent decline. Both RAM headroom (MemAvailable) and free swap count:
//! the kill came from swap.
//!
//! Each level has its own tone, higher and more insistent as it gets worse.
//! A beep only when the level rises; critical repeats until it recovers.
//! Leaving a level takes a margin above its threshold, so a value hovering
//! at the border does not nag.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryAlarmConfig {
    pub enabled: bool,
    /// Warn below this much available memory, GiB.
    pub warn_available_gib: f64,
    /// Alert below this much available memory, or this much free swap.
    pub alert_available_gib: f64,
    pub alert_swap_free_gib: f64,
    /// Critical below this much free swap or available memory; repeats.
    pub critical_swap_free_gib: f64,
    pub critical_available_gib: f64,
    pub repeat_critical_secs: u64,
}

impl Default for MemoryAlarmConfig {
    fn default() -> Self {
        MemoryAlarmConfig {
            enabled: true,
            warn_available_gib: 20.0,
            alert_available_gib: 10.0,
            alert_swap_free_gib: 3.0,
            critical_swap_free_gib: 1.0,
            critical_available_gib: 4.0,
            repeat_critical_secs: 30,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Fine,
    Warn,
    Alert,
    Critical,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Fine => "fine",
            Level::Warn => "low",
            Level::Alert => "very low",
            Level::Critical => "critical",
        }
    }
}

/// Leaving a level takes this much above its threshold.
const MARGIN: f64 = 1.15;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Memory as the alarm sees it, bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Headroom {
    pub available: f64,
    pub swap_total: f64,
    pub swap_free: f64,
}

/// The level for these figures, `current` giving the hysteresis: a level
/// already reached holds until its figure is `MARGIN` above the threshold.
pub fn level(cfg: &MemoryAlarmConfig, h: Headroom, current: Level) -> Level {
    let below = |value: f64, gib: f64, lvl: Level| {
        let limit = gib * GIB * if current >= lvl { MARGIN } else { 1.0 };
        gib > 0.0 && value < limit
    };
    // without swap, "no free swap" means nothing
    let swap = h.swap_total > 0.0;
    if below(h.available, cfg.critical_available_gib, Level::Critical)
        || (swap && below(h.swap_free, cfg.critical_swap_free_gib, Level::Critical))
    {
        Level::Critical
    } else if below(h.available, cfg.alert_available_gib, Level::Alert)
        || (swap && below(h.swap_free, cfg.alert_swap_free_gib, Level::Alert))
    {
        Level::Alert
    } else if below(h.available, cfg.warn_available_gib, Level::Warn) {
        Level::Warn
    } else {
        Level::Fine
    }
}

/// Whether to sound now: the level rose, or critical is due again.
pub struct Alarm {
    pub level: Level,
    last_beep: Option<Instant>,
}

impl Alarm {
    pub fn new() -> Alarm {
        Alarm { level: Level::Fine, last_beep: None }
    }

    pub fn step(&mut self, cfg: &MemoryAlarmConfig, h: Headroom, now: Instant) -> Option<Level> {
        let before = self.level;
        self.level = level(cfg, h, before);
        let repeat = Duration::from_secs(cfg.repeat_critical_secs.max(5));
        let due = self.level > before
            || (self.level == Level::Critical && self.last_beep.is_none_or(|t| now.duration_since(t) >= repeat));
        if due {
            self.last_beep = Some(now);
        }
        due.then_some(self.level)
    }
}

// ---- muting from the tray, kept across restarts ----

static MUTED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Whether the alarm watches memory (enabled in the settings).
pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

fn mute_file() -> std::path::PathBuf {
    crate::config::data_dir().join("memory_alarm_muted")
}

pub fn muted() -> bool {
    MUTED.load(Ordering::Relaxed)
}

pub fn set_muted(on: bool) {
    MUTED.store(on, Ordering::Relaxed);
    let _ = if on { std::fs::write(mute_file(), "muted") } else { std::fs::remove_file(mute_file()) };
}

// ---- tones ----

const RATE: u32 = 44_100;

/// (frequency Hz, length ms) notes, silence when the frequency is 0.
fn notes(level: Level) -> &'static [(f64, u32)] {
    match level {
        Level::Fine => &[],
        Level::Warn => &[(660.0, 180), (0.0, 120), (660.0, 180)],
        Level::Alert => &[(880.0, 150), (0.0, 90), (880.0, 150), (0.0, 90), (880.0, 150)],
        Level::Critical => &[(988.0, 140), (1319.0, 140), (0.0, 60), (988.0, 140), (1319.0, 140), (0.0, 60), (988.0, 140), (1319.0, 280)],
    }
}

/// A 16-bit mono WAV of the level's tune.
pub fn wav(level: Level) -> Vec<u8> {
    let mut pcm: Vec<i16> = Vec::new();
    for &(freq, ms) in notes(level) {
        let n = (RATE * ms / 1000) as usize;
        // 8 ms ramps: no click at either end
        let ramp = (RATE as usize * 8 / 1000).min(n / 2).max(1);
        for i in 0..n {
            let env = (i.min(n - 1 - i) as f64 / ramp as f64).min(1.0);
            let t = i as f64 / RATE as f64;
            let v = if freq > 0.0 { (std::f64::consts::TAU * freq * t).sin() * env * 0.35 } else { 0.0 };
            pcm.push((v * i16::MAX as f64) as i16);
        }
    }
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Plays the level's tune through the normal audio output, without waiting.
pub fn play(level: Level) {
    let path = crate::config::runtime_dir().join(format!("memory-alarm-{}.wav", level.label().replace(' ', "-")));
    if !path.exists()
        && let Err(e) = std::fs::write(&path, wav(level))
    {
        return tracing::warn!("memory alarm: cannot write {}: {e}", path.display());
    }
    for player in ["pw-play", "paplay", "aplay"] {
        match std::process::Command::new(player).arg(&path).spawn() {
            Ok(mut c) => return drop(std::thread::spawn(move || c.wait())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return tracing::warn!("memory alarm: {player}: {e}"),
        }
    }
    tracing::warn!("memory alarm: no audio player (pw-play, paplay, aplay)");
}

fn headroom() -> Headroom {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let kb = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|r| r.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.0)
            * 1024.0
    };
    Headroom { available: kb("MemAvailable"), swap_total: kb("SwapTotal"), swap_free: kb("SwapFree") }
}

/// Watches /proc/meminfo every 2 s and beeps as configured.
pub fn spawn(cfg: MemoryAlarmConfig) {
    if !cfg.enabled {
        return;
    }
    MUTED.store(mute_file().exists(), Ordering::Relaxed);
    RUNNING.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        let mut alarm = Alarm::new();
        loop {
            let h = headroom();
            let before = alarm.level;
            let beep = alarm.step(&cfg, h, Instant::now());
            if alarm.level != before {
                tracing::warn!(
                    "memory {}: {:.1} G available, swap {:.1} G free of {:.1} G",
                    alarm.level.label(),
                    h.available / GIB,
                    h.swap_free / GIB,
                    h.swap_total / GIB
                );
            }
            if let Some(level) = beep
                && !muted()
            {
                play(level);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(avail_g: f64, swap_free_g: f64) -> Headroom {
        Headroom { available: avail_g * GIB, swap_total: 24.0 * GIB, swap_free: swap_free_g * GIB }
    }

    #[test]
    fn levels_and_hysteresis() {
        let c = MemoryAlarmConfig::default();
        assert_eq!(level(&c, h(43.0, 20.0), Level::Fine), Level::Fine);
        assert_eq!(level(&c, h(18.0, 20.0), Level::Fine), Level::Warn);
        // the 13/11 crash: 18 G available but swap almost gone
        assert_eq!(level(&c, h(18.0, 0.8), Level::Fine), Level::Critical);
        assert_eq!(level(&c, h(18.0, 2.5), Level::Fine), Level::Alert);
        // just above the threshold: holds the level
        assert_eq!(level(&c, h(21.0, 20.0), Level::Warn), Level::Warn);
        assert_eq!(level(&c, h(24.0, 20.0), Level::Warn), Level::Fine);
        // no swap at all: never "out of swap"
        let none = Headroom { available: 30.0 * GIB, swap_total: 0.0, swap_free: 0.0 };
        assert_eq!(level(&c, none, Level::Fine), Level::Fine);
    }

    #[test]
    fn beeps_when_worse_and_repeats_critical() {
        let c = MemoryAlarmConfig::default();
        let mut a = Alarm::new();
        let t0 = Instant::now();
        assert_eq!(a.step(&c, h(18.0, 20.0), t0), Some(Level::Warn));
        assert_eq!(a.step(&c, h(17.0, 20.0), t0 + Duration::from_secs(2)), None);
        assert_eq!(a.step(&c, h(30.0, 20.0), t0 + Duration::from_secs(4)), None);
        assert_eq!(a.level, Level::Fine);
        assert_eq!(a.step(&c, h(15.0, 0.5), t0 + Duration::from_secs(6)), Some(Level::Critical));
        assert_eq!(a.step(&c, h(15.0, 0.5), t0 + Duration::from_secs(10)), None);
        assert_eq!(a.step(&c, h(15.0, 0.5), t0 + Duration::from_secs(36)), Some(Level::Critical));
    }

    #[test]
    fn wav_is_well_formed() {
        let w = wav(Level::Critical);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
        assert!(wav(Level::Fine).len() == 44);
    }
}

mod adb;
mod collector;
mod colors;
mod config;
mod daily;
mod dyndns;
mod geoclue;
mod hotspot;
mod http_probe;
mod icon;
mod location;
mod map;
mod mdns;
mod nmea;
mod notes;
mod phone;
mod pinger;
mod power;
mod secure;
mod settings;
mod smoke;
mod store;
mod svg_icon;
mod memalarm;
mod system;
mod system_view;
mod transport;
mod tray;
mod viewer;
mod window;

use std::fs::File;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

/// Pings a few hosts, shows a tiny graph in the system tray and the full history on click.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Configuration file (default: ~/.config/pingtray/config.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Ping and record, with the tray icon (default).
    Run,
    /// Ping and record without any icon (servers, unsupported desktops).
    Collect,
    /// Open the graph window: one page per graph, and an overview of them all.
    View {
        /// Page to show: overview, connection, cpu, memory, zram, swap, network, disk, space or pressure.
        #[arg(long)]
        page: Option<String>,
    },
    /// Add a note for now ("crowded train"); without text, open the note window.
    Note {
        text: Vec<String>,
    },
    /// Same as `view --page <metric>`.
    System {
        /// Metric to show: cpu, memory, zram, swap, network, disk, space or pressure.
        #[arg(long)]
        metric: Option<String>,
    },
    /// Open the settings window.
    Settings {
        /// Tab to open: destinations, pinging, tray, positions or power.
        #[arg(long)]
        tab: Option<String>,
    },
    /// Import positions from GPX, CSV, OwnTracks .rec or JSON files.
    Import {
        files: Vec<PathBuf>,
    },
    /// List journeys with their guessed transport mode.
    Trips {
        /// How far back, in hours.
        #[arg(long, default_value_t = 24.0)]
        hours: f64,
    },
    /// Play the memory alarm's tone for a level (low, very-low, critical), or save it as WAV.
    Beep {
        level: String,
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Point the dynamic DNS name at this computer now ([dyndns] in the config).
    Dyndns,
    /// Turn on a Samsung phone's hotspot over Bluetooth (Auto Hotspot, same account).
    /// `setup` first, with the phone on adb, reads the account and keys from it.
    Hotspot {
        /// `setup`, or nothing to wake the hotspot.
        action: Option<String>,
        /// Also join it with NetworkManager.
        #[arg(long)]
        connect: bool,
        /// Report the outcome as a desktop notification.
        #[arg(long)]
        notify: bool,
    },
    /// Start pingtray with the desktop session (XDG autostart).
    Autostart {
        /// Remove the autostart entry instead.
        #[arg(long)]
        remove: bool,
    },
}

/// Holds an exclusive lock on `name` in the data dir for the life of the process.
/// After a restart for new settings, the old process may hold the lock a
/// moment longer: wait for it then.
fn single_instance(name: &str) -> Result<Option<File>> {
    let patience = if std::env::var_os(collector::RESTARTED).is_some() { 50 } else { 1 };
    lock(name, patience)
}

/// Tries `patience` times, 100 ms apart. The holder writes its PID in the file.
fn lock(name: &str, patience: u32) -> Result<Option<File>> {
    use std::io::Write;
    let path = config::data_dir().join(name);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .with_context(|| path.display().to_string())?;
    for _ in 0..patience {
        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                write!(file, "{}", std::process::id())?;
                return Ok(Some(file));
            }
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Ok(None)
}

/// For windows: a new launch replaces an open one (which may be hidden
/// behind others or on another workspace, and Wayland will not let it raise
/// itself), so that a click always brings a window up front.
fn take_over(name: &str) -> Result<Option<File>> {
    if let Some(f) = lock(name, 1)? {
        return Ok(Some(f));
    }
    let pid = std::fs::read_to_string(config::data_dir().join(name)).unwrap_or_default();
    if let Ok(pid) = pid.trim().parse::<u32>()
        && pid != std::process::id()
    {
        tracing::info!("replacing the open window (pid {pid})");
        #[cfg(unix)]
        let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
    }
    lock(name, 30)
}

fn autostart(remove: bool, config_path: &std::path::Path) -> Result<()> {
    let dir = directories::BaseDirs::new().context("no home")?.config_dir().join("autostart");
    let file = dir.join("pingtray.desktop");
    if remove {
        let _ = std::fs::remove_file(&file);
        println!("removed {}", file.display());
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        &file,
        format!(
            "[Desktop Entry]\nType=Application\nName=pingtray\nComment=Network latency in the tray\n\
             Exec=\"{}\" --config \"{}\" run\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
            exe.display(),
            config_path.display()
        ),
    )?;
    println!("wrote {}", file.display());
    Ok(())
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pingtray=info".into()),
        )
        .init();
    let cli = Cli::parse();
    let config_path = cli.config.unwrap_or_else(config::default_config_path);
    let cfg = config::Config::load(&config_path)?;

    let command = cli.command.unwrap_or(Command::Run);
    let page = match &command {
        Command::View { page: Some(p) } | Command::System { metric: Some(p) } => {
            window::Page::from_key(p).with_context(|| format!("unknown page {p}"))?
        }
        Command::System { metric: None } => window::Page::Overview,
        _ => window::Page::Connection,
    };
    match command {
        cmd @ (Command::Run | Command::Collect) => {
            let Some(_lock) = single_instance("collector.lock")? else {
                tracing::info!("pingtray is already running");
                return Ok(());
            };
            let with_tray = matches!(cmd, Command::Run);
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(collector::run(cfg, config_path, with_tray))
        }
        Command::View { .. } | Command::System { .. } => {
            // a snapshot (debug aid) may run next to an open window
            let lock = if std::env::var_os("PINGTRAY_SNAPSHOT").is_some() {
                Some(None)
            } else {
                take_over("viewer.lock")?.map(Some)
            };
            let Some(_lock) = lock else {
                tracing::info!("viewer already open");
                return Ok(());
            };
            window::run(cfg, config_path, page)
        }
        Command::Autostart { remove } => autostart(remove, &config_path),
        Command::Dyndns => {
            let ip = dyndns::current_ip().context("no network")?;
            let host = cfg.dyndns.active_hostname().context("dynamic DNS is off ([dyndns] enabled, hostname)")?;
            dyndns::update(&cfg.dyndns, ip)?;
            println!("{host} -> {ip}");
            Ok(())
        }
        Command::Hotspot { action, connect, notify } => {
            match action.as_deref() {
                Some("setup") => println!("{}", hotspot::setup()?),
                Some(other) => anyhow::bail!("unknown hotspot action {other} (setup, or nothing)"),
                None => match hotspot::wake_and_join(connect) {
                    Ok(ssid) => {
                        let what = if connect { format!("Connected to {ssid}") } else { format!("Hotspot on: {ssid}") };
                        println!("{what}");
                        if notify {
                            hotspot::notify("Phone hotspot", &what);
                        }
                    }
                    Err(e) => {
                        if notify {
                            hotspot::notify("Phone hotspot failed", &format!("{e:#}"));
                        }
                        return Err(e);
                    }
                },
            }
            Ok(())
        }
        Command::Beep { level, save } => {
            use memalarm::Level;
            let level = match level.as_str() {
                "low" => Level::Warn,
                "very-low" => Level::Alert,
                "critical" => Level::Critical,
                other => anyhow::bail!("unknown level {other}: low, very-low or critical"),
            };
            match save {
                Some(path) => std::fs::write(path, memalarm::wav(level))?,
                None => memalarm::play(level),
            }
            Ok(())
        }
        Command::Note { text } => notes::run(&text),
        Command::Settings { tab } => {
            let Some(_lock) = take_over("settings.lock")? else {
                tracing::info!("settings already open");
                return Ok(());
            };
            settings::run(cfg, config_path, tab.as_deref())
        }
        Command::Trips { hours } => {
            let store = store::Store::open(&config::db_path())?;
            let now = pinger::now_ms();
            let fixes = store.fixes(now - (hours * 3_600_000.0) as i64, now + 1)?;
            let gap = cfg.location.max_gap_ms();
            let segments = transport::classify(&fixes, gap, |track| transport::rails_for(&store, track));
            if segments.is_empty() {
                println!("no positions in the last {hours} h");
            }
            let t = |ms: i64| {
                chrono::TimeZone::timestamp_millis_opt(&chrono::Local, ms)
                    .single()
                    .map(|d| d.format("%a %d/%m %H:%M").to_string())
                    .unwrap_or_default()
            };
            for s in segments {
                let stops = if s.stops > 0 { format!("  {} stops", s.stops) } else { String::new() };
                println!(
                    "{} - {}  {:<10} {:>6.1} km  {:>4.0} km/h  {:>4} min{stops}",
                    t(s.from_ms),
                    t(s.to_ms),
                    s.mode.label(),
                    s.km,
                    s.kmh(),
                    (s.to_ms - s.from_ms) / 60_000
                );
            }
            Ok(())
        }
        Command::Import { files } => {
            let mut store = store::Store::open(&config::db_path())?;
            location::import_files(&mut store, &files)
        }
    }
}

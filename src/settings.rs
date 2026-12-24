//! Settings window. It edits the config file, which the running pingtray
//! watches: saving applies the changes (pingtray restarts itself).

use std::net::SocketAddr;
use std::path::PathBuf;

use eframe::egui::{self, RichText};

use crate::config::{Config, LocationConfig, Target};
use crate::phone::{self, Contact};

const DEFAULT_LISTEN: &str = "0.0.0.0:18765";

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Destinations,
    Pinging,
    Tray,
    Positions,
    Power,
    System,
}

pub struct SettingsApp {
    tab: Tab,
    path: PathBuf,
    cfg: Config,
    /// Last saved state, to know whether there is anything to save.
    saved: String,
    message: Option<(bool, String)>,
    lan_ip: Option<std::net::IpAddr>,
    /// This computer's certificate, for the QR code; or why there is none.
    fingerprint: Result<String, String>,
    /// Networks connected when the window opened (asking NetworkManager every frame is slow).
    networks_now: Vec<String>,
    /// The mDNS name avahi announces, read when the window opened.
    announced: Option<String>,
    snapshot: Option<(PathBuf, u32)>,
    /// Phone hotspot setup: pairing fields, the job running, its outcome.
    pair_address: String,
    pair_code: String,
    hotspot_job: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    hotspot_message: Option<(bool, String)>,
    /// Since when the phone's QR code is on screen.
    qr_shown_ms: Option<i64>,
}

fn serialize(cfg: &Config) -> String {
    toml::to_string(cfg).unwrap_or_default()
}

/// 128 random bits as hex.
fn new_token() -> String {
    use ring::rand::SecureRandom;
    let mut bits = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bits).expect("the system gives random bits");
    crate::secure::hex(&bits)
}

/// This computer's mDNS name ("host.local"), announced by avahi.
fn local_name() -> Option<String> {
    crate::mdns::hostname().map(|h| format!("{h}.local"))
}

/// The address other devices on the network see (no packet is sent).
fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

impl SettingsApp {
    pub fn new(cfg: Config, path: PathBuf) -> SettingsApp {
        let saved = serialize(&cfg);
        SettingsApp {
            tab: Tab::Destinations,
            path,
            cfg,
            saved,
            message: None,
            lan_ip: lan_ip(),
            fingerprint: crate::secure::Identity::load_or_create(&crate::config::identity_path(&crate::config::db_path()))
                .map(|identity| identity.fingerprint())
                .map_err(|e| format!("{e:#}")),
            networks_now: crate::power::active_networks(),
            announced: crate::mdns::announced(),
            snapshot: std::env::var_os("PINGTRAY_SNAPSHOT").map(|p| (PathBuf::from(p), 0)),
            pair_address: String::new(),
            pair_code: String::new(),
            hotspot_job: None,
            hotspot_message: None,
            qr_shown_ms: None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.cfg.targets.is_empty() {
            return Err("Add at least one destination.".into());
        }
        for (i, t) in self.cfg.targets.iter().enumerate() {
            if t.name.trim().is_empty() || t.host.trim().is_empty() {
                return Err(format!("Destination {} needs a name and a host.", i + 1));
            }
            if let Some(u) = &t.http
                && let Err(e) = crate::http_probe::Url::parse(u)
            {
                return Err(format!("{}: {e}", t.name));
            }
            if self.cfg.targets[..i].iter().any(|o| o.name.trim() == t.name.trim()) {
                return Err(format!("Two destinations are called \"{}\".", t.name.trim()));
            }
        }
        if let Some(listen) = &self.cfg.location.listen {
            let addr: SocketAddr = listen.parse().map_err(|_| format!("\"{listen}\" is not an address:port."))?;
            if !addr.ip().is_loopback() && self.cfg.location.token.as_deref().unwrap_or("").is_empty() {
                return Err("Receiving positions from the network needs a token.".into());
            }
        }
        Ok(())
    }

    fn save(&mut self) {
        if let Err(e) = self.validate() {
            self.message = Some((false, e));
            return;
        }
        for t in &mut self.cfg.targets {
            t.name = t.name.trim().to_string();
            t.host = t.host.trim().to_string();
        }
        let text = format!("# Written by pingtray's settings window.\n\n{}", serialize(&self.cfg));
        match std::fs::write(&self.path, text) {
            Ok(()) => {
                // the menu choice would otherwise override the one made here
                let _ = std::fs::remove_file(crate::config::data_dir().join("tray_target"));
                self.saved = serialize(&self.cfg);
                self.message = Some((true, "Saved. pingtray restarts with the new settings.".into()));
            }
            Err(e) => self.message = Some((false, format!("Cannot write {}: {e}", self.path.display()))),
        }
    }

    fn destinations(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        let mut swap = None;
        let n = self.cfg.targets.len();
        ui.horizontal(|ui| {
            ui.add_sized([180.0, 18.0], egui::Label::new(RichText::new("Name").strong()));
            ui.add_sized([150.0, 18.0], egui::Label::new(RichText::new("Ping host / IP").strong()));
            ui.add_sized([260.0, 18.0], egui::Label::new(RichText::new("HTTP probe URL (optional)").strong()));
        });
        for (i, t) in self.cfg.targets.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized([180.0, 22.0], egui::TextEdit::singleline(&mut t.name).hint_text("Name"));
                ui.add_sized([150.0, 22.0], egui::TextEdit::singleline(&mut t.host).hint_text("8.8.8.8"));
                let url = t.http.get_or_insert_with(String::new);
                ui.add_sized(
                    [260.0, 22.0],
                    egui::TextEdit::singleline(url).hint_text("https://www.google.com/generate_204"),
                );
                if url.trim().is_empty() {
                    t.http = None;
                }
                if ui.add_enabled(i > 0, egui::Button::new("⏶")).on_hover_text("Move up").clicked() {
                    swap = Some((i - 1, i));
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("⏷")).on_hover_text("Move down").clicked() {
                    swap = Some((i, i + 1));
                }
                if ui.button("Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some((a, b)) = swap {
            self.cfg.targets.swap(a, b);
        }
        if let Some(i) = remove {
            self.cfg.targets.remove(i);
        }
        if ui.button("+ Add destination").clicked() {
            self.cfg.targets.push(Target { name: String::new(), host: String::new(), http: None });
        }
        ui.weak("History is kept per name: renaming a destination starts a new history.");
        ui.weak("HTTP probes send a tiny HEAD request on a fresh connection, timing DNS, connect, TLS and the answer.");
    }

    fn pinging(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("ping").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Ping every");
            ui.add(egui::DragValue::new(&mut self.cfg.interval_secs).range(0.5..=60.0).speed(0.1).suffix(" s"));
            ui.end_row();
            ui.label("Count as lost after");
            ui.add(egui::DragValue::new(&mut self.cfg.timeout_ms).range(100..=10_000).speed(10).suffix(" ms"));
            ui.end_row();
            ui.label("HTTP probe every");
            ui.add(egui::DragValue::new(&mut self.cfg.http_interval_secs).range(1.0..=600.0).speed(0.5).suffix(" s"));
            ui.end_row();
            ui.label("HTTP failed after");
            ui.add(egui::DragValue::new(&mut self.cfg.http_timeout_ms).range(500..=30_000).speed(50).suffix(" ms"));
            ui.end_row();
            ui.label("Keep history for");
            ui.add(egui::DragValue::new(&mut self.cfg.retention_days).range(1..=3650).suffix(" days"));
            ui.end_row();
            ui.label("Slow above");
            ui.add(egui::DragValue::new(&mut self.cfg.warn_ms).range(1.0..=10_000.0).suffix(" ms"));
            ui.end_row();
            ui.label("Very slow above");
            ui.add(egui::DragValue::new(&mut self.cfg.bad_ms).range(1.0..=10_000.0).suffix(" ms"));
            ui.end_row();
        });
        ui.add_space(14.0);
        ui.heading("Phone hotspot");
        self.poll_hotspot_job(ui.ctx());
        let busy = self.hotspot_job.is_some();
        if let Some(summary) = crate::hotspot::summary() {
            ui.label(summary);
            ui.checkbox(&mut self.cfg.hotspot.auto, "Turn on my Samsung phone's hotspot when there is no network");
            ui.weak(
                "After 20 s without any connection while Wi-Fi is on, the phone's hotspot is switched on over \
                 Bluetooth and joined (Samsung Auto Hotspot, same account). The ping icon's menu can also do it by hand.",
            );
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Turn on now")).clicked() {
                    self.start_hotspot_job(|exe, cfg| {
                        let out = std::process::Command::new(exe)
                            .arg("--config")
                            .arg(cfg)
                            .args(["hotspot", "--connect", "--notify"])
                            .output()
                            .map_err(|e| e.to_string())?;
                        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        let err = String::from_utf8_lossy(&out.stderr);
                        if out.status.success() {
                            Ok(text)
                        } else {
                            Err(err.lines().rfind(|l| l.starts_with("Error")).unwrap_or("failed").to_string())
                        }
                    });
                }
            });
            ui.add_space(6.0);
            ui.weak("Keys expired or another phone? Set up again:");
        } else {
            ui.weak(
                "Turn on a Samsung phone's hotspot from this computer, the way a Samsung tablet does (Auto Hotspot). \
                 Setup reads your Samsung account and the phone's keys once, over adb.",
            );
        }
        ui.weak(
            "On the phone: Developer options > Wireless debugging on, same Wi-Fi as this computer. The first time, \
             tap \"Pair device with pairing code\" and copy the address and code here.",
        );
        egui::Grid::new("hotspot").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Pairing address");
            ui.add(egui::TextEdit::singleline(&mut self.pair_address).hint_text("192.168.1.20:37149 (first time only)"));
            ui.end_row();
            ui.label("Pairing code");
            ui.add(egui::TextEdit::singleline(&mut self.pair_code).hint_text("123456").desired_width(80.0));
            ui.end_row();
        });
        if ui.add_enabled(!busy, egui::Button::new("Set up from phone")).clicked() {
            let (address, code) = (self.pair_address.trim().to_string(), self.pair_code.trim().to_string());
            self.start_hotspot_job(move |_, _| {
                if !address.is_empty() {
                    crate::hotspot::adb_pair(&address, &code).map_err(|e| format!("{e:#}"))?;
                }
                crate::hotspot::setup().map_err(|e| format!("{e:#}"))
            });
        }
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Talking to the phone…");
            });
        } else if let Some((ok, text)) = &self.hotspot_message {
            let color = if *ok { ui.visuals().text_color() } else { ui.visuals().error_fg_color };
            ui.colored_label(color, text);
        }
    }

    /// Runs a phone exchange off the UI thread (it takes seconds).
    fn start_hotspot_job(
        &mut self,
        job: impl FnOnce(PathBuf, PathBuf) -> Result<String, String> + Send + 'static,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let cfg = self.path.clone();
        std::thread::spawn(move || {
            let result = crate::tray::own_exe().map_err(|e| e.to_string()).and_then(|exe| job(exe, cfg));
            let _ = tx.send(result);
        });
        self.hotspot_job = Some(rx);
        self.hotspot_message = None;
    }

    fn poll_hotspot_job(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.hotspot_job else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.hotspot_message = Some(match result {
                    Ok(text) => (true, text),
                    Err(text) => (false, text),
                });
                self.hotspot_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.hotspot_job = None,
        }
    }

    fn tray(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("tray").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Graph shows");
            let current = self.cfg.tray_target.clone().unwrap_or_else(|| {
                self.cfg.targets.first().map(|t| t.name.clone()).unwrap_or_default()
            });
            let shown = if current == "all" { "All destinations".to_string() } else { current.clone() };
            egui::ComboBox::from_id_salt("tray_target").selected_text(shown).show_ui(ui, |ui| {
                for t in &self.cfg.targets {
                    if ui.selectable_label(current == t.name, &t.name).clicked() {
                        self.cfg.tray_target = Some(t.name.clone());
                    }
                }
                if ui.selectable_label(current == "all", "All destinations").clicked() {
                    self.cfg.tray_target = Some("all".into());
                }
            });
            ui.end_row();
            ui.label("Columns");
            ui.add(egui::DragValue::new(&mut self.cfg.icon_columns).range(4..=120));
            ui.end_row();
            ui.label("One column per");
            ui.add(egui::DragValue::new(&mut self.cfg.icon_column_secs).range(1.0..=3600.0).suffix(" s"));
            ui.end_row();
            ui.label("Icon height");
            ui.add(egui::DragValue::new(&mut self.cfg.icon_height).range(9..=128).suffix(" px"));
            ui.end_row();
        });
        let minutes = self.cfg.icon_columns as f64 * self.cfg.icon_column_secs / 60.0;
        ui.weak(format!("The tray graph covers the last {minutes:.0} minutes."));
    }

    /// Whether the phone's positions arrive, and the QR code that sets it up.
    fn connect_phone(&mut self, ui: &mut egui::Ui) {
        // the tray process writes the contact: look again every second
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        let contact = Contact::load(&crate::config::db_path());
        let now = crate::pinger::now_ms();
        let state = contact.state(now);
        let color = match state {
            phone::State::Connected => egui::Color32::from_rgb(0x2e, 0xc2, 0x7e),
            phone::State::Silent => egui::Color32::from_rgb(0xff, 0x78, 0x00),
            phone::State::Refused => egui::Color32::from_rgb(0xe0, 0x1b, 0x24),
            phone::State::Waiting => ui.visuals().weak_text_color(),
        };
        let dot = |ui: &mut egui::Ui, color| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 5.0, color);
        };
        ui.label(RichText::new("pingtray for Android").strong());
        ui.horizontal_wrapped(|ui| {
            dot(ui, color);
            ui.colored_label(color, contact.describe(now));
        });
        let shown = self.qr_shown_ms.is_some();
        if ui.button(if shown { "Hide the QR code" } else { "Connect a phone (QR code)" }).clicked() {
            self.qr_shown_ms = (!shown).then_some(now);
        }
        let Some(since) = self.qr_shown_ms else { return };
        if contact.accepted.as_ref().is_some_and(|a| a.at_ms >= since) && state == phone::State::Connected {
            ui.label(RichText::new("The phone is connected. You can close this window.").size(18.0).color(color));
            return;
        }
        let saved: LocationConfig = toml::from_str::<Config>(&self.saved).map(|c| c.location).unwrap_or_default();
        let Some(listen) = saved.listen else {
            ui.label("First tick \"Receive positions from my phone\" below, then Save.");
            return;
        };
        let port = listen.rsplit(':').next().unwrap_or("18765");
        // with dynamic DNS, a name that works even on the phone's own hotspot
        let host = self.cfg.dyndns.active_hostname().map(str::to_string).or_else(local_name);
        let Some(host) = host else {
            ui.label("This computer has no name on the network (avahi is not running): the phone cannot find it.");
            return;
        };
        match &self.fingerprint {
            Ok(fingerprint) => {
                ui.weak("Scan it with the phone's camera, open the link with pingtray, then tap Send.");
                ui.weak("It contains a secret token: do not share it.");
                qr(ui, &android_config_uri(&format!("http://{host}:{port}/pub"), &saved.token.unwrap_or_default(), fingerprint));
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Waiting for the phone…");
                });
            }
            Err(e) => drop(ui.colored_label(egui::Color32::from_rgb(0xff, 0x78, 0x00), e)),
        }
    }

    fn positions(&mut self, ui: &mut egui::Ui) {
        self.connect_phone(ui);
        ui.add_space(10.0);
        let loc: &mut LocationConfig = &mut self.cfg.location;
        ui.label(RichText::new("Another app: the phone's GPS on the local network").strong());
        ui.weak(
            "With gpsdRelay on the phone (Android, F-Droid). Only the local link is used, so positions keep \
             coming without mobile coverage, and nothing has to find anything: the phone broadcasts, or \
             pingtray connects to it (while tethered, it is the gateway).",
        );
        let nmea = &mut loc.nmea;
        ui.horizontal(|ui| {
            let mut udp = nmea.udp_port.is_some();
            if ui.checkbox(&mut udp, "Listen on UDP port").changed() {
                nmea.udp_port = udp.then_some(10110);
            }
            if let Some(port) = &mut nmea.udp_port {
                ui.add(egui::DragValue::new(port).range(1024..=65535));
                ui.weak("in gpsdRelay: a UDP server, broadcast, this port");
            }
        });
        ui.horizontal(|ui| {
            let mut tcp = nmea.tcp_port.is_some();
            if ui.checkbox(&mut tcp, "Connect over TCP to port").changed() {
                nmea.tcp_port = tcp.then_some(10110);
            }
            if let Some(port) = &mut nmea.tcp_port {
                ui.add(egui::DragValue::new(port).range(1..=65535));
                ui.label("on");
                let mut host = nmea.tcp_host.clone().unwrap_or_default();
                if ui.add(egui::TextEdit::singleline(&mut host).hint_text("the gateway").desired_width(140.0)).changed() {
                    nmea.tcp_host = (!host.trim().is_empty()).then(|| host.trim().to_string());
                }
            }
        });
        ui.add_space(10.0);
        ui.checkbox(&mut loc.geoclue, "Use this computer's location service (GeoClue)");
        ui.weak(
            "Wi-Fi positioning where the networks around are known, a phone's GPS shared on the local network \
             (works over the hotspot link even without mobile coverage), else a rough IP-based guess.",
        );
        ui.add_space(8.0);
        let mut receive = loc.listen.is_some();
        if ui.checkbox(&mut receive, "Receive positions from my phone").changed() {
            loc.listen = receive.then(|| DEFAULT_LISTEN.to_string());
            if receive && loc.token.as_deref().unwrap_or("").is_empty() {
                loc.token = Some(new_token());
            }
        }
        if let Some(listen) = &mut loc.listen {
            egui::Grid::new("endpoint").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Listen on");
                ui.add(egui::TextEdit::singleline(listen).desired_width(180.0));
                ui.end_row();
                ui.label("Token");
                ui.horizontal(|ui| {
                    let token = loc.token.get_or_insert_with(String::new);
                    ui.add(egui::TextEdit::singleline(token).desired_width(260.0).font(egui::TextStyle::Monospace));
                    if ui.button("New").clicked() {
                        *token = new_token();
                    }
                });
                ui.end_row();
            });
            ui.checkbox(&mut loc.plain_http, "Also accept positions that are not encrypted");
            ui.weak(
                "pingtray for Android encrypts since version 0.3. OwnTracks, GPSLogger and older versions do not: \
                 their positions and the token can be read on the network they use.",
            );
            let port = listen.rsplit(':').next().unwrap_or("18765").to_string();
            let host = self.lan_ip.map_or("<this computer>".to_string(), |ip| ip.to_string());
            let token = loc.token.clone().unwrap_or_default();
            ui.add_space(4.0);
            ui.label("Phone setup (the phone must be able to reach this computer, e.g. same Wi-Fi or tethering):");
            let owntracks = format!("http://{host}:{port}/pub");
            // the name this computer announces on every network (mDNS):
            // stable, unlike its address
            // with dynamic DNS, a name that works even on the phone's own hotspot
            let fixed = self.cfg.dyndns.active_hostname().map(str::to_string);
            let by_name = fixed
                .as_ref()
                .map(|h| format!("http://{h}:{port}/pub"))
                .or_else(|| local_name().map(|n| format!("http://{n}:{port}/pub")));
            let gpslogger = format!(
                "http://{host}:{port}/log?token={token}&lat=%LAT&lon=%LON&acc=%ACC&spd=%SPD&time=%TIME"
            );
            if let Some(url) = &by_name {
                let how = if fixed.is_some() {
                    "OwnTracks (not encrypted): mode HTTP, this URL, password = token (any network)"
                } else {
                    "OwnTracks (not encrypted): mode HTTP, this URL, password = token (same Wi-Fi)"
                };
                copy_row(ui, how, url);
                if fixed.is_none()
                    && let (Some(want), Some(now)) = (local_name(), &self.announced)
                    && &want != now
                {
                    ui.label(
                        RichText::new(format!(
                            "This computer is announced as {now}, not {want}: the phone will not find it. \
                             pingtray puts the name back if your user is in the netdev group."
                        ))
                        .color(egui::Color32::from_rgb(0xff, 0x78, 0x00)),
                    );
                }
            }
            copy_row(ui, "Or by address (changes with the network)", &owntracks);
            ui.weak("OwnTracks queues positions while this computer is out of reach and sends them later.");
            if let Some(url) = &by_name {
                ui.add_space(6.0);
                egui::CollapsingHeader::new("QR code: set OwnTracks up by scanning it with the phone").show(ui, |ui| {
                    ui.weak("Scan with the phone's camera, open the link with OwnTracks, then tap Import.");
                    ui.weak("It contains the token: do not share it.");
                    qr(ui, &owntracks_config_uri(url, &token));
                });
            }
            copy_row(ui, "GPSLogger (custom URL)", &gpslogger);
        }
        ui.add_space(10.0);
        dyndns_ui(ui, &mut self.cfg.dyndns);
        ui.add_space(6.0);
        let mut watch = loc.watch_dir.is_some();
        if ui.checkbox(&mut watch, "Import position files from a folder (GPX, CSV, OwnTracks)").changed() {
            loc.watch_dir = watch.then(|| PathBuf::from("~/Sync/gpslogger"));
        }
        if let Some(dir) = &mut loc.watch_dir {
            let mut text = dir.display().to_string();
            if ui.add(egui::TextEdit::singleline(&mut text).desired_width(360.0)).changed() {
                *dir = PathBuf::from(text);
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Positions older or newer than");
            ui.add(egui::DragValue::new(&mut loc.max_gap_secs).range(30.0..=7200.0).suffix(" s"));
            ui.label("do not locate a ping");
        });
    }
}

impl SettingsApp {
    fn system(&mut self, ui: &mut egui::Ui) {
        use crate::system::Metric;
        ui.label(RichText::new("System icons").strong());
        ui.weak("One tray icon per metric: a number and the last minutes as a graph, in the metric's own colour.");
        ui.add_space(8.0);
        let chosen = &mut self.cfg.system.metrics;
        for m in Metric::ALL {
            let mut on = chosen.contains(&m);
            let [r, g, b] = m.rgb();
            if ui.checkbox(&mut on, RichText::new(m.title()).strong().color(egui::Color32::from_rgb(r, g, b))).changed() {
                if on {
                    chosen.push(m);
                } else {
                    chosen.retain(|x| *x != m);
                }
                // icons in a stable order
                chosen.sort_by_key(|x| Metric::ALL.iter().position(|a| a == x));
            }
            ui.indent(m.key(), |ui| ui.weak(m.description()));
            ui.add_space(4.0);
        }
        ui.add_space(8.0);
        ui.weak("Left click on an icon opens its graphs over time; the menu also opens the system monitor. Graph length and icon size follow the Tray icon tab.");
        ui.add_space(12.0);
        let a = &mut self.cfg.memory_alarm;
        ui.checkbox(&mut a.enabled, RichText::new("Beep when memory runs low").strong());
        ui.weak(
            "A tone per level, higher as it gets worse, once each time it gets worse; critical repeats until memory recovers. \
             Free swap counts too: when it runs out, systemd-oomd kills the desktop. The memory icon's menu can mute it.",
        );
        ui.add_enabled_ui(a.enabled, |ui| {
            let gib = |ui: &mut egui::Ui, label: &str, v: &mut f64| {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(v).range(0.0..=1024.0).speed(0.5).suffix(" G"));
                    ui.label(label);
                });
            };
            gib(ui, "low: less available memory than this", &mut a.warn_available_gib);
            gib(ui, "very low: less available memory than this", &mut a.alert_available_gib);
            gib(ui, "very low: or less free swap than this", &mut a.alert_swap_free_gib);
            gib(ui, "critical: less free swap than this", &mut a.critical_swap_free_gib);
            gib(ui, "critical: or less available memory than this", &mut a.critical_available_gib);
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut a.repeat_critical_secs).range(5..=600).suffix(" s"));
                ui.label("between critical beeps");
            });
            ui.weak("0 turns a threshold off.");
        });
    }

    fn power(&mut self, ui: &mut egui::Ui) {
        let p = &mut self.cfg.power;
        ui.checkbox(&mut p.enabled, RichText::new("Manage battery charging").strong());
        ui.weak(
            "Switches GNOME's Battery Charging setting between Maximize Charge and Preserve Battery Health, \
             and shows a battery icon with the current mode in the tray.",
        );
        ui.add_space(8.0);
        ui.add_enabled_ui(p.enabled, |ui| {
            ui.label(RichText::new("Automatic mode").strong());
            ui.checkbox(&mut p.maximize_when_travelling, "Maximize charge when plugged in while travelling");
            ui.weak("Typically: you found a socket on the train and want a full battery.");
            ui.weak("Otherwise (unplugged, or not travelling): Preserve Battery Health.");
            ui.add_space(8.0);
            ui.label(RichText::new("Travelling means").strong());
            ui.checkbox(&mut p.moving, "Moving in a vehicle, according to the phone's positions (last 10 minutes)");
            ui.label("Or connected to one of these networks (e.g. the phone's hotspot):");
            let mut remove = None;
            for (i, n) in p.networks.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized([260.0, 22.0], egui::TextEdit::singleline(n));
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                p.networks.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add network").clicked() {
                    p.networks.push(String::new());
                }
                for current in &self.networks_now {
                    if !p.networks.contains(current)
                        && ui.button(format!("+ Add current: {current}")).clicked()
                    {
                        p.networks.push(current.clone());
                    }
                }
            });
            ui.add_space(8.0);
            ui.weak(
                "The battery icon's menu chooses Automatic, or a mode by hand (manual: kept until you \
                 pick Automatic again). Changing the mode in GNOME's settings also switches to manual. \
                 An \"A\" on the icon means automatic.",
            );
        });
    }
}

/// OwnTracks' configuration link: HTTP mode to pingtray, with the token as
/// password, Move monitoring (a fix every 10 s while moving).
fn owntracks_config_uri(url: &str, token: &str) -> String {
    let json = serde_json::json!({
        "_type": "configuration",
        "mode": 3,
        "url": url,
        "username": "pingtray",
        "password": token,
        "monitoring": 2,
        "moveModeLocatorInterval": 10,
        "pubExtendedData": true,
    });
    let b64 = base64(json.to_string().as_bytes());
    let escaped: String = b64
        .chars()
        .map(|c| match c {
            '+' => "%2B".to_string(),
            '/' => "%2F".to_string(),
            '=' => "%3D".to_string(),
            c => c.to_string(),
        })
        .collect();
    format!("owntracks:///config?inline={escaped}")
}

/// pingtray for Android's setup link: where to send positions, and the token.
fn android_config_uri(url: &str, token: &str, fingerprint: &str) -> String {
    let enc = |v: &str| -> String {
        v.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    format!("pingtray://config?url={}&token={}&cert={}", enc(url), enc(token), enc(fingerprint))
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Draws `text` as a QR code, black on white with a quiet zone.
fn qr(ui: &mut egui::Ui, text: &str) {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        ui.label("Too long for a QR code.");
        return;
    };
    let width = code.width();
    let colors = code.to_colors();
    let module = 4.0;
    let quiet = 4.0 * module;
    let side = width as f32 * module + 2.0 * quiet;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, egui::Color32::WHITE);
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % width) as f32, (i / width) as f32);
            let min = rect.min + egui::vec2(quiet + x * module, quiet + y * module);
            painter.rect_filled(egui::Rect::from_min_size(min, egui::vec2(module, module)), 0.0, egui::Color32::BLACK);
        }
    }
}

fn copy_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(label);
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(value.to_string());
        }
    });
    ui.add(egui::Label::new(RichText::new(value).monospace().weak()).wrap());
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::viewer::snapshot_step(ui, &mut self.snapshot, true);
        let dirty = serialize(&self.cfg) != self.saved;
        egui::Panel::bottom("actions").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(dirty, egui::Button::new("Save")).clicked() {
                    self.save();
                }
                if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
                    if let Ok(cfg) = toml::from_str::<Config>(&self.saved) {
                        self.cfg = cfg;
                    }
                    self.message = None;
                }
                match &self.message {
                    Some((true, m)) => drop(ui.label(RichText::new(m).color(egui::Color32::from_rgb(0x2e, 0xc2, 0x7e)))),
                    Some((false, m)) => drop(ui.label(RichText::new(m).color(egui::Color32::from_rgb(0xe0, 0x1b, 0x24)))),
                    None if dirty => drop(ui.weak("Unsaved changes")),
                    None => {}
                }
            });
            ui.add_space(4.0);
        });
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (Tab::Destinations, "Destinations"),
                    (Tab::Pinging, "Pinging"),
                    (Tab::Tray, "Tray icon"),
                    (Tab::Positions, "Phone positions"),
                    (Tab::Power, "Power"),
                    (Tab::System, "System"),
                ] {
                    ui.selectable_value(&mut self.tab, tab, label);
                }
            });
            ui.add_space(2.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::Destinations => self.destinations(ui),
                Tab::Pinging => self.pinging(ui),
                Tab::Tray => self.tray(ui),
                Tab::Positions => self.positions(ui),
                Tab::Power => self.power(ui),
                Tab::System => self.system(ui),
            });
        });
    }
}

pub fn run(cfg: Config, path: PathBuf, tab: Option<&str>) -> anyhow::Result<()> {
    let connect = tab == Some("phone");
    let tab = match tab {
        Some("pinging") => Tab::Pinging,
        Some("tray") => Tab::Tray,
        Some("positions" | "phone") => Tab::Positions,
        Some("power") => Tab::Power,
        Some("system") => Tab::System,
        _ => Tab::Destinations,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("pingtray settings")
            .with_app_id("pingtray-settings")
            .with_inner_size([640.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native("pingtray settings", options, Box::new(move |_| {
        let mut app = SettingsApp::new(cfg, path);
        app.tab = tab;
        if connect {
            app.qr_shown_ms = Some(crate::pinger::now_ms());
        }
        Ok(Box::new(app))
    }))
        .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b"pingtray"), "cGluZ3RyYXk=");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert!(owntracks_config_uri("http://h.local:1/pub", "t").starts_with("owntracks:///config?inline="));
        assert_eq!(
            android_config_uri("http://h.local:18765/pub", "ab12", "c0ffee"),
            "pingtray://config?url=http%3A%2F%2Fh.local%3A18765%2Fpub&token=ab12&cert=c0ffee"
        );
    }

    #[test]
    fn config_roundtrips_through_toml() {
        let mut cfg = Config::default();
        cfg.targets = vec![Target { name: "UCLouvain".into(), host: "130.104.1.1".into(), http: Some("https://uclouvain.be/".into()) }];
        cfg.tray_target = Some("UCLouvain".into());
        cfg.location.listen = Some(DEFAULT_LISTEN.into());
        cfg.location.token = Some(new_token());
        let text = serialize(&cfg);
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(serialize(&back), text);
        assert_eq!(back.targets[0].host, "130.104.1.1");
    }
}

/// Dynamic DNS: one fixed name for this computer, on any network.
fn dyndns_ui(ui: &mut egui::Ui, d: &mut crate::dyndns::DynDnsConfig) {
    use crate::dyndns::Provider;
    ui.label(RichText::new("A fixed name for this computer (dynamic DNS)").strong());
    ui.weak(
        "The phone finds this computer by name, also on the phone's own hotspot, where .local names do not \
         work. pingtray points the name at this computer's current address (a private one is fine) whenever \
         it changes. Some home routers refuse names pointing at private addresses (rebinding protection).",
    );
    ui.checkbox(&mut d.enabled, "Keep a DNS name pointing at this computer");
    if !d.enabled {
        return;
    }
    let secret = |ui: &mut egui::Ui, v: &mut String| {
        ui.add(egui::TextEdit::singleline(v).password(true).desired_width(320.0));
    };
    egui::Grid::new("dyndns").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Service");
        egui::ComboBox::from_id_salt("dyndns_provider").selected_text(d.provider.label()).show_ui(ui, |ui| {
            for p in Provider::ALL {
                ui.selectable_value(&mut d.provider, p, p.label());
            }
        });
        ui.end_row();
        ui.label("Name");
        let hint = if d.provider == Provider::Duckdns { "name.duckdns.org" } else { "pingtray.example.com" };
        ui.add(egui::TextEdit::singleline(&mut d.hostname).hint_text(hint).desired_width(320.0));
        ui.end_row();
        match d.provider {
            Provider::Ovh => {
                ui.label("Endpoint");
                ui.add(egui::TextEdit::singleline(&mut d.ovh_endpoint).hint_text("eu").desired_width(60.0));
                ui.end_row();
                ui.label("Application key");
                ui.add(egui::TextEdit::singleline(&mut d.ovh_application_key).desired_width(320.0));
                ui.end_row();
                ui.label("Application secret");
                secret(ui, &mut d.ovh_application_secret);
                ui.end_row();
                ui.label("Consumer key");
                secret(ui, &mut d.ovh_consumer_key);
                ui.end_row();
                ui.label("Record id");
                let mut id = d.ovh_record_id.map(|i| i.to_string()).unwrap_or_default();
                if ui.add(egui::TextEdit::singleline(&mut id).hint_text("123456789").desired_width(140.0)).changed() {
                    d.ovh_record_id = id.trim().parse().ok();
                }
                ui.end_row();
            }
            Provider::Dyndns2 => {
                ui.label("Update URL");
                ui.add(
                    egui::TextEdit::singleline(&mut d.update_url)
                        .hint_text("https://www.ovh.com/nic/update")
                        .desired_width(320.0),
                );
                ui.end_row();
                ui.label("User name");
                ui.add(egui::TextEdit::singleline(&mut d.username).desired_width(320.0));
                ui.end_row();
                ui.label("Password");
                secret(ui, &mut d.password);
                ui.end_row();
            }
            Provider::Duckdns => {
                ui.label("Token");
                secret(ui, &mut d.token);
                ui.end_row();
            }
        }
    });
    match d.provider {
        Provider::Ovh => ui.weak(
            "Create an A record for the name (TTL 60) and a key allowed only GET and PUT on \
             /domain/zone/<zone>/record/<id> and POST on /domain/zone/<zone>/refresh.",
        ),
        Provider::Dyndns2 => ui.weak("OVH DynHost: https://www.ovh.com/nic/update with the DynHost login of the name."),
        Provider::Duckdns => ui.weak("The token from duckdns.org, for a name already created there."),
    };
    match crate::dyndns::last_status() {
        Some(s) => ui.label(format!("Last update: {s}")),
        None => ui.weak("Not updated yet: pingtray does it after Save, then whenever the address changes."),
    };
}

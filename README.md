# pingtray

Network latency at a glance: a tiny bar graph in the system tray, the full
history (minutes to months, zoomable and scrollable) one click away.

- Pings a few hosts you configure, every 2 s by default, with unprivileged ICMP.
- Tray icon: the current median in ms (yellow / orange above the thresholds,
  red `--` when nothing comes back), then a SmokePing-style mini graph of the
  last 5 minutes, one column per 15 s, all targets pooled. The tooltip lists
  each target and gives the scale.
- Double click the icon (or *Show graph* in its menu) for the graph window, drawn
  like SmokePing: one chart per target, grey smoke for the spread of the
  pings (min-max, 10-90 %, 25-75 %), the median as a line coloured by loss,
  red shading where everything was lost.
- Optional HTTP probes per destination: a tiny HEAD request on a fresh
  connection every 10 s, timed phase by phase (DNS, connect, TLS, answer),
  drawn dashed next to the pings, so you see what browsing actually feels
  like compared to the raw network.
- History lives in SQLite, so the graph covers everything since the first run
  (180 days by default).

## Install

Download the Linux binary (x86-64) from the
[latest release](https://github.com/Valuya/pingtray/releases/latest) and put
`pingtray` somewhere in your `PATH`, such as `~/.local/bin`. Or build it:

```bash
cargo install --path .
```

Then:

```bash
pingtray autostart     # start with the desktop session
pingtray &             # or start it now
```

On GNOME the tray needs the AppIndicator extension (enabled by default on
Ubuntu). KDE, XFCE and most wlroots bars support it natively.

Linux needs unprivileged ICMP, which most distributions allow:
`sysctl net.ipv4.ping_group_range` must include your group.

## Settings

*Settings…* in the tray menu (or ⚙ in the graph window) opens the settings
window: destinations, ping timing, tray graph, phone positions. Saving
applies the changes at once (pingtray restarts itself).

They are stored in `~/.config/pingtray/config.toml`. History is kept per
destination name: renaming one starts a new history.

## Map

*Map* in the graph window. Zoom with the wheel, drag to move; *Fit* frames
what is shown.

- **Track**: the chart's range, or untick *Follow the chart* and pick any
  slice of history with the slider (15 min to a day before that time).
  Coloured by connection quality or transport mode; dotted where the route
  between two positions is unknown.
- **Every day at…**: every day's pings around one time of day (e.g. 8:30
  ±15 min, last 30 days, weekdays only), placed where they were sent from
  and merged into ~200 m cells: the usual connection along a regular
  journey at that hour.
- **Transport filter**: all, or only some modes (train / tram, car / bus,
  on foot…). While travelling, the current mode is preselected.

## Notes

*Add note…* in the tray menu (or *Note…* in the graph window, or
`pingtray note crowded` in a terminal) records what the graph cannot know:
crowded train, quiet carriage, Wi-Fi on board. Notes show as markers on
the charts, and the tooltip gives the latest one before the moment under
the mouse.

## System icons

Like indicator-multiload, one tray icon per metric, chosen in Settings →
System: CPU and memory by default, also compressed RAM (zram), swap on disk, network, disk I/O, disk space (a pie of the system disk) and pressure.
Each shows a number and the last minutes as a graph in its own colour (never
the green → red of connection quality). A white mark on top means something
actually waited (Linux pressure stall information).

Memory shows headroom: `MemAvailable`, which counts page cache as free since
the kernel gives it back on demand. "Used = total - free" calls a machine
with plenty to spare full. Swap reports zram (compressed in RAM) apart from
disk swap.

Read every second from `/proc`; the icons change at most every 5 s and only
when the image or the menu text did, each through two alternating files.

Above each number, a small symbol says what it is: waves for the connection, a
chip for the CPU, a memory module, a disk...

Double click on an icon opens the window on its page: the same metric over 10
minutes to 7 days, with more curves (CPU by user, system, iowait and
pressure, or one line per core; memory taken, available, cache and swap).
The collector keeps a sample every 5 s for a week. The menu also opens the
system monitor (Resources, GNOME System Monitor or Mission Center, whichever
is installed). `pingtray view --page memory` opens the window directly.

There is one window for everything. Its tabs switch between the connection and
each metric; the overview shows all the graphs side by side.

### Tooltips on GNOME

GNOME's AppIndicator extension does not show the tooltips of tray icons. The
small extension in `gnome-extension/` does, for pingtray's icons:

```sh
cp -r gnome-extension/pingtray-tooltips@valuya.be ~/.local/share/gnome-shell/extensions/
# log out and in, then
gnome-extensions enable pingtray-tooltips@valuya.be
```

## Memory alarm (Linux)

A beep before memory runs out, through the normal audio output (pw-play,
paplay or aplay). It watches available memory and free swap every 2 s: when
swap runs out, systemd-oomd kills the whole desktop.

| level    | default threshold                          | tone                      |
|----------|--------------------------------------------|---------------------------|
| low      | under 20 G available                       | two soft 660 Hz beeps     |
| very low | under 10 G available or 3 G free swap      | three 880 Hz beeps        |
| critical | under 1 G free swap or 4 G available       | rising pairs, every 30 s  |

It beeps once each time the level gets worse, and critical repeats until
memory recovers. Leaving a level takes 15 % above its threshold, so a value
at the border does not nag. Thresholds in Settings → System
(`[memory_alarm]` in the config); the memory icon's menu mutes it.
`pingtray beep critical` plays a tone, `--save file.wav` writes it.

## A fixed name for this computer (dynamic DNS)

Phones reach pingtray by URL to send positions. `.local` names work on a
shared Wi-Fi but not when the phone is the hotspot itself, so pingtray can
keep a DNS name pointing at this computer's current address (a private one is
fine): Settings → Phone positions. Services: the OVH API (with a key limited
to the one record: GET and PUT on `/domain/zone/<zone>/record/<id>`, POST on
`/domain/zone/<zone>/refresh`), the dyndns2 protocol (OVH DynHost, No-IP,
Dynu…), DuckDNS. The URLs and QR codes then use that name.
`pingtray dyndns` updates it right away.

## Phone hotspot (Samsung, Linux)

pingtray can switch on a Samsung phone's hotspot over Bluetooth and join it,
the way a Samsung tablet does with Auto Hotspot (same Samsung account). Set it
up once in Settings → Pinging → Phone hotspot: turn on Wireless debugging on
the phone (same Wi-Fi), paste the pairing address and code, and press
"Set up from phone". It reads the account and the phone's keys over adb and
keeps them in `autohotspot.json` (private to you). Then the ping icon's menu
has "Turn on phone hotspot", and an option turns it on by itself after 20 s
without any network. The keys last a few months: set up again when they
expire. Command line: `pingtray hotspot setup`, `pingtray hotspot --connect`.

## Battery charging (Linux)

Settings → Power. The battery icon's menu picks the mode:

- **Automatic**: pingtray decides. Maximize Charge when plugged in while
  travelling (moving according to the phone's positions, or connected to a
  network you list, such as the phone's hotspot), Preserve Battery Health
  otherwise. An "A" on the icon shows it.
- **Maximize charge** / **Preserve battery health**: manual, kept until you
  pick Automatic again. Changing the mode in GNOME's settings also switches
  to manual.

It uses UPower's charge threshold, the same switch as GNOME's settings.

## Phone positions

The connection page says where positions come from now and how old the latest
is ("pingtray Android: 10 s ago"); hover it for every source.

**Recommended: the phone's GPS as an NMEA stream on the local network**,
with [gpsdRelay](https://f-droid.org/packages/io.github.project_kaat.gpsdrelay/)
(Android, F-Droid). Either the phone broadcasts over UDP and pingtray
listens (port 10110 by default), or the phone runs a TCP server and
pingtray connects to it (by default at the gateway, which is the phone
while tethered). Nothing has to find anything, and only the local link is
used: positions keep coming without mobile coverage, which is what
pingtray is looking for. The firewall must let UDP 10110 in from the local
network.

OwnTracks also works (HTTP mode, `http://<hostname>.local:18765/pub`, or
the computer's address; a QR code in the settings sets it up), but it
relies on the phone resolving the computer's mDNS name, which proved
unreliable on Android.

`adb` (USB or wireless debugging) can also feed the phone's fixes, as a
debugging aid: `adb = true` under `[location]`.

The computer's own location service (GeoClue: Wi-Fi positioning, or a GPS
stream shared on the local network) is used too; IP-based guesses (often
tens of km off) are ignored. It is asked for one position every few minutes,
and only when the phone has been silent for 15 minutes: each Wi-Fi scan takes the
radio off its channel for a few seconds, which shows up as lost pings.

Other ways:

Turn on *Receive positions from my phone* in the settings; the window then
shows what the phone app needs:

- **[pingtray for Android](https://github.com/Valuya/pingtray-android)**
  (0.3 or later): scan its QR code. Positions are encrypted.
- **OwnTracks** (Android, iOS): mode HTTP, the URL shown, any user name,
  the token as password.
  Not encrypted.
- **GPSLogger** (Android): *Log to custom URL* with the URL shown. Not encrypted.

Encryption needs no domain name and no certificate authority: pingtray makes
its own certificate (`identity.pem`, next to its database, private to you) and
the QR code tells the phone its fingerprint. The phone then accepts that
certificate only. If the file is lost, scan the QR code again. Turn off *Also
accept positions that are not encrypted* when only pingtray for Android sends
positions.

The phone has to reach this computer (same Wi-Fi, or the laptop tethered on
the phone). Otherwise let the app write GPX or CSV files to a folder synced
to the laptop and pick that folder in *Import position files from a folder*;
`pingtray import FILE…` loads files by hand.

Each ping is then placed between the positions around it. The map shows
the uncertainty: accuracy discs around each fix, fainter lines where the
fix was vague, and a circle sized to the uncertainty at the moment under
the mouse (accuracy plus the leeway of interpolating between fixes).

The transport mode is guessed from speed patterns, then from the distance
to OpenStreetMap railways (fetched from Overpass, cached per tile) to tell
trains and trams from cars. `pingtray trips` lists the journeys.

## Commands

| Command | |
|---|---|
| `pingtray` / `pingtray run` | ping, record, show the tray icon |
| `pingtray collect` | same without icon (server, unsupported desktop) |
| `pingtray view` | graph window |
| `pingtray settings` | settings window |
| `pingtray import FILE…` | load positions (GPX, CSV, OwnTracks .rec, GeoJSON) |
| `pingtray trips [--hours N]` | journeys with their transport mode |
| `pingtray autostart [--remove]` | XDG autostart entry |

## Graph window

Wheel zooms the time axis around the pointer, dragging scrolls, horizontal
scroll pans, double-click goes back to live. The range buttons jump to the
last 5 minutes to 30 days, *All* to the whole history. Points are aggregated
into buckets (1 s up to 1 day) so that any range stays around 1200 points.

## Layout

| File | Role |
|---|---|
| `src/pinger.rs` | one tokio task per target (surge-ping) |
| `src/collector.rs` | stores samples, keeps the recent window for the icon |
| `src/store.rs` | SQLite schema, bucketed range queries |
| `src/icon.rs` | renders the tray bars to RGBA |
| `src/tray.rs` | tray backend (StatusNotifierItem via `ksni` on Linux) |
| `src/viewer.rs` | egui / egui_plot window, queries in a worker thread |

Porting: everything but `src/tray.rs` is portable. A Windows/macOS backend
would implement `TrayHandle` with the `tray-icon` crate; until then
`pingtray collect` + `pingtray view` work there.

Data: `~/.local/share/pingtray/pingtray.sqlite` (WAL, one writer, readers
welcome). Table `sample(target_id, ts_ms, rtt_us)`, `rtt_us` NULL for a lost
ping.

## Roadmap

1. ~~Tray graph and history window.~~
2. ~~Positions from the phone, map, transport mode.~~
3. Windows/macOS tray backend (`tray-icon` crate).

## Licence

[MIT](LICENSE)

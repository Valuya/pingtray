# pingtray

**Is it the train, the building or the website?** pingtray measures your
connection all day, shows it in the system tray of your Linux desktop, and
keeps the history: when it was slow, and where you were.

![An afternoon of pings: the line is the median, coloured by loss, the grey smoke is the spread](docs/graph.png)

![The tray icons: connection, processor, memory, disk, network...](docs/icons.png)

| On the computer: the graph, and where it happened | On the phone |
|---|---|
| ![Graph and map side by side, the trip coloured by connection quality](docs/map.jpg) | <img src="docs/android-map.jpg" alt="The map in pingtray for Android" width="260"> |

- **In sight**: the current response time and the last 5 minutes, in the tray.
- **Honest graphs**: the spread and the losses, not just an average, in the
  style of SmokePing. From 5 minutes to months.
- **What browsing feels like**: small web requests next to the pings, timed
  step by step.
- **On a map**: with [pingtray for Android](https://github.com/Valuya/pingtray-android),
  your trips coloured by connection quality.
- **The computer too**: processor, memory, disk and network in the same window.
- **Yours**: no account and no server; the history is a file on your computer.

[**Download for Linux**](https://github.com/Valuya/pingtray/releases/latest) ·
[**Android app**](https://github.com/Valuya/pingtray-android/releases/latest) ·
MIT licence

*The maps on this page show made-up trips.*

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

## The graph

Double click the tray icon, or pick *Show graph* in its menu.

The line is the median, coloured by loss. The smoke around it is the spread of
the pings (min-max, 10-90 %, 25-75 %). Red shading means that everything was
lost. Over a week, a bad hour stands out:

![A week of pings, with a few bad hours](docs/week.png)

*Split* gives each destination its own graph. When all of them suffer at the
same moment, it is your connection; when only one does, it is that site:

![Three destinations, one above the other](docs/destinations.png)

Hover for the numbers. Here with the web requests (*HTTP*, dashed, on the right
hand scale) and a note:

![Details of one moment: median, percentiles, losses, note](docs/details.png)

The wheel zooms around the pointer, dragging scrolls, a double click goes back
to live. The range buttons jump to the last 5 minutes to 30 days, *All* to the
whole history. Points are grouped (1 s up to 1 day each) so that any range stays
around 1200 points.

- Pings go out every 2 s by default, as unprivileged ICMP.
- A web request is a tiny HEAD on a fresh connection every 10 s, timed phase by
  phase: DNS, connect, TLS, answer.
- The history covers the last 180 days by default.

### Tray icon

The current median in ms, yellow or orange above the thresholds, a red `--` when
nothing comes back. Under it the last 5 minutes, one column per 15 s, all
destinations together. The tooltip lists each destination and gives the scale.

### Notes

*Add note…* in the tray menu (or *Note…* in the graph window, or
`pingtray note crowded` in a terminal) records what the graph cannot know:
crowded train, quiet carriage, Wi-Fi on board. Notes show as markers on
the charts, and the tooltip gives the latest one before the moment under
the mouse.

## Map

Tick *Map* in the graph window (picture at the top of this page). Zoom with the wheel, drag to move; *Fit* frames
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

## Phone positions

A laptop rarely knows where it is; a phone does. pingtray places each ping
between the positions received from the phone.

### pingtray for Android

<img src="docs/android-graph.jpg" alt="The graph in pingtray for Android" width="260">

[pingtray for Android](https://github.com/Valuya/pingtray-android) also measures
the connection by itself. To connect it:

1. On the computer, open *Settings… → Phone positions* and show the QR code.
2. Scan it with the phone's camera, open the link with pingtray, tap *Send*.

From version 0.2.2, the same page tells whether it works, or why the phone was
refused:

![Green dot: pingtray Android sent 12 positions just now, encrypted](docs/phone-connected.png)

Positions are encrypted, with no domain name and no certificate authority:
pingtray makes its own certificate (`identity.pem`, next to its database,
private to you) and the QR code tells the phone its fingerprint. The phone then
accepts that certificate only. If the file is lost, scan the QR code again. Turn
off *Also accept positions that are not encrypted* when no other app sends
positions.

The phone has to reach this computer: same Wi-Fi, or the laptop tethered on the
phone. Otherwise it keeps the positions and sends them later. When the phone
travels without the computer, that trip is left out of the computer's map (from
version 0.2.2).

### Other apps

Tick *Receive positions from my phone*; the window shows what each app needs.
None of these is encrypted.

- **OwnTracks** (Android, iOS): mode HTTP, the URL shown (or its QR code), any
  user name, the token as password. It relies on the phone resolving the
  computer's `.local` name, which proved unreliable on Android.
- **GPSLogger** (Android): *Log to custom URL* with the URL shown.
- **[gpsdRelay](https://f-droid.org/packages/io.github.project_kaat.gpsdrelay/)**
  (Android, F-Droid): the phone's GPS as an NMEA stream on the local network.
  Either the phone broadcasts over UDP and pingtray listens (port 10110 by
  default, to be let in by the firewall), or the phone runs a TCP server and
  pingtray connects to it (by default at the gateway, which is the phone while
  tethered).
- **Files**: any app that writes GPX or CSV to a folder synced to the laptop;
  pick it in *Import position files from a folder*, or run
  `pingtray import FILE…`.
- `adb` can also feed the phone's positions, as a debugging aid: `adb = true`
  under `[location]`.

### Without a phone

The computer's own location service (GeoClue: Wi-Fi positioning, or a GPS stream
shared on the local network) is used when the phone has been silent for 15
minutes. Guesses based on the IP address, often tens of km off, never make a
track. It is asked for one position every few minutes only: each Wi-Fi scan
takes the radio off its channel for a few seconds, which shows up as lost pings.

The connection page says where positions come from now and how old the latest is;
hover it for every source.

### Accuracy and transport

The map shows the uncertainty: accuracy discs around each position, fainter
lines where it was vague, and a circle sized to the uncertainty at the moment
under the mouse.

The transport mode is guessed from speed patterns, then from the distance to
OpenStreetMap railways (fetched from Overpass, cached per tile) to tell trains
and trams from cars. `pingtray trips` lists the journeys.

### A fixed name for this computer (dynamic DNS)

Phones reach pingtray by URL to send positions. `.local` names work on a
shared Wi-Fi but not when the phone is the hotspot itself, so pingtray can
keep a DNS name pointing at this computer's current address (a private one is
fine): Settings → Phone positions. Services: the OVH API (with a key limited
to the one record: GET and PUT on `/domain/zone/<zone>/record/<id>`, POST on
`/domain/zone/<zone>/refresh`), the dyndns2 protocol (OVH DynHost, No-IP,
Dynu…), DuckDNS. The URLs and QR codes then use that name.
`pingtray dyndns` updates it right away.

### Phone hotspot (Samsung, Linux)

pingtray can switch on a Samsung phone's hotspot over Bluetooth and join it,
the way a Samsung tablet does with Auto Hotspot (same Samsung account). Set it
up once in Settings → Pinging → Phone hotspot: turn on Wireless debugging on
the phone (same Wi-Fi), paste the pairing address and code, and press
"Set up from phone". It reads the account and the phone's keys over adb and
keeps them in `autohotspot.json` (private to you). Then the ping icon's menu
has "Turn on phone hotspot", and an option turns it on by itself after 20 s
without any network. The keys last a few months: set up again when they
expire. Command line: `pingtray hotspot setup`, `pingtray hotspot --connect`.

## The computer: processor, memory, disk, network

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

![Overview: all the graphs side by side](docs/overview.png)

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

## Settings

*Settings…* in the tray menu (or ⚙ in the graph window) opens the settings
window: destinations, ping timing, tray graph, phone positions. Saving
applies the changes at once (pingtray restarts itself).

They are stored in `~/.config/pingtray/config.toml`. History is kept per
destination name: renaming one starts a new history.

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

## For developers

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

## Licence

[MIT](LICENSE)

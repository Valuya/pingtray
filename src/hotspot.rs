//! Wakes a Samsung phone's hotspot the way a Samsung tablet does ("Auto
//! Hotspot", same Samsung account), over Bluetooth LE, then hands back the
//! network name and password.
//!
//! The exchange (from Samsung's semwifi-service, read statically):
//! - we advertise Samsung manufacturer data carrying a hash of the account id;
//! - the phone, seeing its own account, starts a GATT server and advertises;
//! - we read its clock, pick the shared AES key valid at that time, write the
//!   account id encrypted with it, and the phone turns its hotspot on;
//! - AUTH_STATUS, encrypted the same way, gives SSID and password.
//!
//! The account id and the monthly AES keys come from the phone itself, once,
//! over adb (`pingtray hotspot setup`); they stay valid for months.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aes::Aes128;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use anyhow::{Context, Result, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const SAMSUNG: u16 = 0x0075;
const SERVICE: &str = "7c7bcc5e-27a2-11e9-ab14-d663bd873d93";
const AUTH_STATUS: &str = "7c7bdb04-27a2-11e9-ab14-d663bd873d93";
const ENCRYPTED_AUTH_ID: &str = "7c7bd829-27a2-11e9-ab14-d663bd873d93";
const VER_UPDATE: &str = "c323b4e4-f4f9-11e9-802a-5aa538984bd8";
const GET_TIME: &str = "c323b908-f4f9-11e9-802a-5aa538984bd8";
const NOTIFY_MHS_ENABLED: &str = "7f7cdbf4-27a2-11f9-ab14-d663bd873d93";
const ADV_PATH: &str = "/org/pingtray/autohotspot";
const PROVIDER: &str = "content://com.samsung.android.wifi.softap/softapInfo";

/// What the phone shares with devices on the same Samsung account.
#[derive(Serialize, Deserialize, Debug)]
pub struct Secrets {
    /// Samsung account user id.
    guid: String,
    /// The phone's own hash of it, as stored there (advertised).
    guid_hash: i64,
    /// (valid until, ms since epoch; key string), in the phone's order.
    keys: Vec<(i64, String)>,
    /// The phone's Bluetooth name, to recognise its scan response.
    #[serde(default)]
    name: Option<String>,
}

fn secrets_path() -> PathBuf {
    crate::config::data_dir().join("autohotspot.json")
}

// ---- primitives (Samsung's AES helper and hash) ----

/// AES-128 key: the first 16 bytes of SHA-1 of the key string.
fn cipher(key: &str) -> Aes128 {
    let digest = Sha1::digest(key.as_bytes());
    Aes128::new(GenericArray::from_slice(&digest[..16]))
}

/// AES/ECB/PKCS5, Base64: `AES.encrypt`.
fn encrypt(plain: &[u8], key: &str) -> String {
    let c = cipher(key);
    let pad = 16 - plain.len() % 16;
    let mut data = plain.to_vec();
    data.extend(std::iter::repeat_n(pad as u8, pad));
    for block in data.chunks_mut(16) {
        c.encrypt_block(GenericArray::from_mut_slice(block));
    }
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// `AES.decrypt`.
fn decrypt(b64: &str, key: &str) -> Result<Vec<u8>> {
    let mut data = base64::engine::general_purpose::STANDARD.decode(b64.trim())?;
    if data.is_empty() || data.len() % 16 != 0 {
        bail!("not AES blocks");
    }
    let c = cipher(key);
    for block in data.chunks_mut(16) {
        c.decrypt_block(GenericArray::from_mut_slice(block));
    }
    let pad = *data.last().expect("not empty") as usize;
    if pad == 0 || pad > 16 || data[data.len() - pad..].iter().any(|b| *b as usize != pad) {
        bail!("wrong key (bad padding)");
    }
    data.truncate(data.len() - pad);
    Ok(data)
}

/// `generateHashKey`: Java long arithmetic.
fn hash31(s: &str) -> i64 {
    let mut h: i64 = 0;
    for c in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(c as i64) % 0x7fff_ffff_ffff_fffe;
    }
    h.wrapping_abs()
}

/// `getAESKey`: the first key still valid more than 2 minutes after `t`.
fn key_at(keys: &[(i64, String)], t: i64) -> Option<&str> {
    keys.iter().find(|(ts, _)| ts - t > 120_000).map(|(_, k)| k.as_str())
}

// ---- setup over adb ----

fn adb(args: &[&str]) -> Result<String> {
    let out = std::process::Command::new("adb").args(args).output().context("running adb")?;
    if !out.status.success() {
        bail!("adb {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `content query` rows as name → value; values may span several lines.
fn provider_rows(text: &str) -> HashMap<String, String> {
    let mut rows = HashMap::new();
    let mut current: Option<(String, String)> = None;
    for line in text.lines() {
        if line.starts_with("Row: ") {
            if let Some((n, v)) = current.take() {
                rows.insert(n, v);
            }
            let name = line.split(", name=").nth(1).and_then(|r| r.split(", value=").next()).unwrap_or("");
            let value = line.split_once(", value=").map_or("", |(_, v)| v);
            current = Some((name.to_string(), value.to_string()));
        } else if let Some((_, v)) = current.as_mut() {
            v.push('\n');
            v.push_str(line);
        }
    }
    if let Some((n, v)) = current {
        rows.insert(n, v);
    }
    rows
}

fn parse_keys(value: &str) -> Vec<(i64, String)> {
    let lines: Vec<&str> = value.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.chunks(2).filter_map(|p| Some((p.first()?.parse().ok()?, p.get(1)?.to_string()))).collect()
}

/// Devices adb is connected to and authorised on.
fn adb_devices() -> Vec<String> {
    adb(&["devices"])
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| l.strip_suffix("\tdevice").map(str::to_string))
        .collect()
}

/// Pairs adb with a phone over Wi-Fi: the address and 6-digit code shown by
/// Developer options > Wireless debugging > Pair device with pairing code.
pub fn adb_pair(address: &str, code: &str) -> Result<()> {
    let out = adb(&["pair", address.trim(), code.trim()])?;
    if !out.contains("Successfully paired") {
        bail!("pairing refused: {}", out.trim());
    }
    Ok(())
}

/// Connects adb to phones announcing wireless debugging on this network
/// (after pairing, or when the connection dropped), for up to 10 s.
fn reach_phones() -> Vec<String> {
    let started = Instant::now();
    loop {
        let found = adb_devices();
        if !found.is_empty() || started.elapsed() > Duration::from_secs(10) {
            return found;
        }
        for line in adb(&["mdns", "services"]).unwrap_or_default().lines() {
            if line.contains("_adb-tls-connect._tcp")
                && let Some(addr) = line.split_whitespace().last()
            {
                let _ = adb(&["connect", addr]);
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Reads the account id and keys from the phone (adb over Wi-Fi or USB,
/// already paired), checks them, and stores them privately. Returns what
/// was saved, in a sentence.
pub fn setup() -> Result<String> {
    let phones = reach_phones();
    if phones.is_empty() {
        bail!("no phone on adb: turn on Wireless debugging on the phone, on the same Wi-Fi, and pair it once");
    }
    let mut last_err = None;
    for serial in &phones {
        match setup_from(serial) {
            Ok(s) => return Ok(s),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.expect("at least one phone"))
}

fn setup_from(serial: &str) -> Result<String> {
    let sh = |args: &[&str]| adb(&[&["-s", serial, "shell"], args].concat());
    let rows = provider_rows(&sh(&["content", "query", "--uri", PROVIDER])?);
    let get = |n: &str| rows.get(n).map(|s| s.trim().to_string()).with_context(|| format!("{n} not on the phone"));
    let email = sh(&["dumpsys", "account"])?
        .lines()
        .find_map(|l| l.split("Account {name=").nth(1)?.strip_suffix(", type=com.osp.app.signin}").map(str::to_string))
        .context("no Samsung account on the phone")?;
    let guid_hash: i64 = get("hash_value_based_on_guid")?.parse().context("guid hash")?;
    let guid = String::from_utf8(decrypt(&get("smart_tethering_guid")?, &email)?)?;
    if hash31(&guid) != guid_hash {
        bail!("the account id does not match the phone's hash");
    }
    let keys = parse_keys(rows.get("smart_tethering_AES_keys").map(String::as_str).unwrap_or(""));
    if key_at(&keys, crate::pinger::now_ms()).is_none() {
        bail!("the phone has no current Auto Hotspot key (open Hotspot settings on it once, online)");
    }
    // the name its Bluetooth advertises, else the device name
    let name = [["secure", "bluetooth_name"], ["global", "device_name"]].iter().find_map(|[ns, key]| {
        let n = sh(&["settings", "get", ns, key]).ok()?.trim().to_string();
        (!n.is_empty() && n != "null").then_some(n)
    });
    let secrets = Secrets { guid, guid_hash, keys, name };
    let path = secrets_path();
    std::fs::write(&path, serde_json::to_string(&secrets)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(format!(
        "Set up with {}: {} keys, usable until {}.",
        secrets.name.as_deref().unwrap_or("the phone"),
        secrets.keys.len(),
        valid_until(&secrets)
    ))
}

fn valid_until(s: &Secrets) -> String {
    let last = s.keys.iter().map(|k| k.0).max().unwrap_or(0);
    chrono::DateTime::from_timestamp_millis(last).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// What setup saved, in a sentence, if it was done.
pub fn summary() -> Option<String> {
    let s: Secrets = serde_json::from_str(&std::fs::read_to_string(secrets_path()).ok()?).ok()?;
    Some(format!("{}: keys usable until {}.", s.name.as_deref().unwrap_or("Phone set up"), valid_until(&s)))
}

// ---- Bluetooth ----

/// Our "I need the hotspot" advertisement (`getclientAdvManufactureData`).
struct Advert {
    data: Vec<u8>,
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl Advert {
    fn release(&self) {}

    #[zbus(property(emits_changed_signal = "const"), name = "Type")]
    fn kind(&self) -> String {
        "peripheral".into()
    }

    /// Fast, ms: with its screen off the phone listens 34 ms every 1.95 s,
    /// and the kernel's default (1.28 s) would rarely meet that.
    #[zbus(property(emits_changed_signal = "const"))]
    fn min_interval(&self) -> u32 {
        20
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn max_interval(&self) -> u32 {
        30
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn manufacturer_data(&self) -> HashMap<u16, OwnedValue> {
        HashMap::from([(SAMSUNG, Value::from(self.data.clone()).try_into().expect("no fd"))])
    }
}

fn advert_data(guid_hash: i64) -> Vec<u8> {
    let mut d = vec![0u8; 24];
    d[0] = 0x01;
    d[1] = 0x12;
    d[2..6].copy_from_slice(&guid_hash.to_le_bytes()[..4]);
    d[10] = 0x01; // client request
    d[11] = 0x01; // we hold a valid key
    d
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

fn objects(conn: &Connection) -> Result<Objects> {
    let om = Proxy::new(conn, "org.bluez", "/", "org.freedesktop.DBus.ObjectManager")?;
    Ok(om.call("GetManagedObjects", &())?)
}

/// The phone answering us: Samsung data, MHS (byte 10 = 2), our account.
fn phone_in(objs: &Objects, guid_hash: i64) -> Option<OwnedObjectPath> {
    let want = &guid_hash.to_le_bytes()[..4];
    objs.iter().find_map(|(path, ifaces)| {
        let dev = ifaces.get("org.bluez.Device1")?;
        let md: HashMap<u16, Vec<u8>> = dev.get("ManufacturerData")?.try_clone().ok()?.try_into().ok()?;
        let d = md.get(&SAMSUNG)?;
        (d.len() > 10 && d[1] == 0x12 && d[10] == 0x02 && &d[2..6] == want).then(|| path.clone())
    })
}

fn characteristic(objs: &Objects, device: &OwnedObjectPath, uuid: &str) -> Option<OwnedObjectPath> {
    objs.iter().find_map(|(path, ifaces)| {
        let c = ifaces.get("org.bluez.GattCharacteristic1")?;
        let u: String = c.get("UUID")?.try_clone().ok()?.try_into().ok()?;
        (path.as_str().starts_with(device.as_str()) && u == uuid).then(|| path.clone())
    })
}

fn read(conn: &Connection, path: &OwnedObjectPath) -> Result<Vec<u8>> {
    let p = Proxy::new(conn, "org.bluez", path.as_str(), "org.bluez.GattCharacteristic1")?;
    Ok(p.call("ReadValue", &(HashMap::<String, Value>::new(),))?)
}

fn write(conn: &Connection, path: &OwnedObjectPath, value: &[u8]) -> Result<()> {
    let p = Proxy::new(conn, "org.bluez", path.as_str(), "org.bluez.GattCharacteristic1")?;
    let opts = HashMap::from([("type", Value::from("request"))]);
    p.call::<_, _, ()>("WriteValue", &(value, opts))?;
    Ok(())
}

/// The hotspot as the phone reports it.
#[derive(Debug)]
pub struct Hotspot {
    pub ssid: String,
    pub password: String,
    pub enabled: bool,
}

/// AUTH_STATUS, decrypted: auth, SSID, password, enabled, MAC tail, security.
fn parse_status(buf: &[u8]) -> Result<Hotspot> {
    let at = |i: usize| buf.get(i).copied().context("AUTH_STATUS too short");
    if at(0)? != 1 {
        bail!("the phone refused (not the same Samsung account, or Auto Hotspot off)");
    }
    let s = at(1)? as usize;
    let ssid = String::from_utf8_lossy(buf.get(2..2 + s).context("SSID")?).into_owned();
    let p = at(2 + s)? as usize;
    let password = String::from_utf8_lossy(buf.get(3 + s..3 + s + p).context("password")?).into_owned();
    Ok(Hotspot { ssid, password, enabled: at(3 + s + p)? == 1 })
}

fn wifi_mac() -> String {
    std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("wireless").exists())
        .find_map(|e| std::fs::read_to_string(e.path().join("address")).ok())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default()
}

fn auth_plaintext(guid: &str) -> Vec<u8> {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let host: String = host.trim().chars().filter(char::is_ascii).take(30).collect();
    let mac = wifi_mac();
    let (g, h, m) = (guid.as_bytes(), host.as_bytes(), mac.as_bytes());
    let mut buf = vec![0u8; g.len() + h.len() + m.len() + 20];
    buf[0] = 1; // same account
    let mut i = 1;
    for part in [g, h, m] {
        buf[i] = part.len() as u8;
        buf[i + 1..i + 1 + part.len()].copy_from_slice(part);
        i += 1 + part.len();
    }
    buf[i] = 1 | 2; // bands: 2.4 and 5 GHz
    buf[i + 1] = 2; // security
    buf[i + 2] = 1; // OWE supported
    buf[i + 3] = 0; // no Wi-Fi profile share
    buf
}

/// Asks the phone for its hotspot; returns its name and password once on.
pub fn wake(timeout: Duration) -> Result<Hotspot> {
    let secrets: Secrets = serde_json::from_str(
        &std::fs::read_to_string(secrets_path()).context("run `pingtray hotspot setup` first (phone on adb)")?,
    )?;
    let conn = Connection::system()?;
    conn.object_server().at(ADV_PATH, Advert { data: advert_data(secrets.guid_hash) })?;
    let adapter = objects(&conn)?
        .into_iter()
        .find(|(_, i)| i.contains_key("org.bluez.LEAdvertisingManager1"))
        .map(|(p, _)| p)
        .context("no Bluetooth adapter able to advertise")?;
    let ads = Proxy::new(&conn, "org.bluez", adapter.as_str(), "org.bluez.LEAdvertisingManager1")?;
    let adv_path = zbus::zvariant::ObjectPath::try_from(ADV_PATH)?;
    ads.call::<_, _, ()>("RegisterAdvertisement", &(&adv_path, HashMap::<String, Value>::new()))?;
    let result = talk(&conn, &adapter, &secrets, timeout);
    let _ = ads.call::<_, _, ()>("UnregisterAdvertisement", &(&adv_path,));
    result
}

/// Whether manufacturer data (a{qv}) is the phone's MHS answer for us
/// (`Some(true)`), or an Auto Hotspot scan response, which carries the end
/// of the phone's name instead of the account (`Some(false)`).
fn is_answer(md: &OwnedValue, want: &[u8], name: Option<&[u8]>) -> Option<bool> {
    let Ok(md) = md.try_clone().map(HashMap::<u16, Vec<u8>>::try_from) else { return None };
    let d = md.ok().and_then(|m| m.get(&SAMSUNG).cloned());
    if let Some(d) = &d
        && d.get(1) == Some(&0x12)
    {
        tracing::debug!("Samsung 01 12 advertisement: {}", d.iter().map(|b| format!("{b:02x}")).collect::<String>());
    }
    let d = d?;
    if d.len() <= 10 || d[0] != 0x01 || d[1] != 0x12 {
        return None;
    }
    match d[10] {
        0x02 => (&d[2..6] == want).then_some(true),
        0x01 => None, // another client asking
        // the scan response: from byte 7, (the end of) the phone's name
        _ => {
            let tail: Vec<u8> = d[7..].iter().copied().take_while(|b| *b != 0).collect();
            let theirs = name.is_none_or(|n| !tail.is_empty() && n.windows(tail.len()).any(|w| w == tail));
            theirs.then_some(false)
        }
    }
}

/// Every advertisement BlueZ reports, as it comes: the phone's answer and
/// its scan response share a company id, so the device's stored
/// ManufacturerData is mostly the scan response, without our account.
fn watch_answers(conn: &Connection, guid_hash: i64, name: Option<String>) -> Result<std::sync::mpsc::Receiver<(OwnedObjectPath, bool)>> {
    use zbus::blocking::MessageIterator;
    use zbus::message::Type;
    let want = guid_hash.to_le_bytes()[..4].to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    let rules = [
        zbus::MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.bluez")?
            .interface("org.freedesktop.DBus.Properties")?
            .member("PropertiesChanged")?
            .build(),
        zbus::MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.bluez")?
            .interface("org.freedesktop.DBus.ObjectManager")?
            .member("InterfacesAdded")?
            .build(),
    ];
    for rule in rules {
        let iter = MessageIterator::for_match_rule(rule, conn, Some(256))?;
        let (tx, want, name) = (tx.clone(), want.clone(), name.clone());
        std::thread::spawn(move || {
            for msg in iter.flatten() {
                let body = msg.body();
                let found = if let Ok((iface, changed, _)) =
                    body.deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                {
                    changed
                        .get("ManufacturerData")
                        .filter(|_| iface == "org.bluez.Device1")
                        .and_then(|m| is_answer(m, &want, name.as_deref().map(str::as_bytes)))
                        .and_then(|exact| Some((OwnedObjectPath::from(msg.header().path()?.to_owned()), exact)))
                } else if let Ok((path, ifaces)) =
                    body.deserialize::<(OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>)>()
                {
                    ifaces
                        .get("org.bluez.Device1")
                        .and_then(|d| d.get("ManufacturerData"))
                        .and_then(|m| is_answer(m, &want, name.as_deref().map(str::as_bytes)))
                        .map(|exact| (path, exact))
                } else {
                    None
                };
                if let Some(p) = found
                    && tx.send(p).is_err()
                {
                    return;
                }
            }
        });
    }
    Ok(rx)
}

/// Devices BlueZ remembers from earlier runs, ours or not: their data may be
/// stale, and a link to one made before the phone heard us has no service.
fn forget_stale(conn: &Connection, ad: &Proxy, guid_hash: i64) -> Result<()> {
    let want = &guid_hash.to_le_bytes()[..4];
    for (path, ifaces) in objects(conn)? {
        let Some(dev) = ifaces.get("org.bluez.Device1") else { continue };
        let paired = dev.get("Paired").and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
        let ours = dev
            .get("ManufacturerData")
            .and_then(|v| v.try_clone().ok())
            .and_then(|v| HashMap::<u16, Vec<u8>>::try_from(v).ok())
            .and_then(|m| m.get(&SAMSUNG).cloned())
            .is_some_and(|d| d.len() > 5 && d[1] == 0x12 && &d[2..6] == want);
        if ours && !paired {
            let _ = ad.call::<_, _, ()>("RemoveDevice", &(&path,));
        }
    }
    Ok(())
}

fn talk(conn: &Connection, adapter: &OwnedObjectPath, secrets: &Secrets, timeout: Duration) -> Result<Hotspot> {
    let started = Instant::now();
    let secs = || started.elapsed().as_secs_f64();
    let ad = Proxy::new(conn, "org.bluez", adapter.as_str(), "org.bluez.Adapter1")?;
    let filter = HashMap::from([("Transport", Value::from("le")), ("DuplicateData", Value::from(true))]);
    ad.call::<_, _, ()>("SetDiscoveryFilter", &(filter,))?;
    let answers = watch_answers(conn, secrets.guid_hash, secrets.name.clone())?;
    loop {
        forget_stale(conn, &ad, secrets.guid_hash)?;
        ad.call::<_, _, ()>("StartDiscovery", &())?;
        let scanning = Instant::now();
        let mut candidate = None;
        let phone = loop {
            match answers.recv_timeout(Duration::from_millis(300)) {
                Ok((p, true)) => break p,
                Ok((p, false)) => candidate = candidate.or(Some(p)),
                Err(_) => {}
            }
            // BlueZ mostly reports the scan response, which has no account:
            // settle for it when the full answer does not come through (a
            // phone on another account refuses the encrypted id anyway)
            if scanning.elapsed() > Duration::from_secs(2)
                && let Some(p) = candidate.take()
            {
                tracing::info!("{:.1} s: going by the scan response", secs());
                break p;
            }
            if let Some(p) = phone_in(&objects(conn)?, secrets.guid_hash) {
                break p;
            }
            if started.elapsed() > timeout {
                let _ = ad.call::<_, _, ()>("StopDiscovery", &());
                bail!("the phone did not answer (Bluetooth on, Auto Hotspot on, same Samsung account?)");
            }
        };
        while answers.try_recv().is_ok() {}
        let _ = ad.call::<_, _, ()>("StopDiscovery", &());
        tracing::info!("{:.1} s: phone found: {}", secs(), phone.as_str());
        let dev = Proxy::new(conn, "org.bluez", phone.as_str(), "org.bluez.Device1")?;
        if let Err(e) = dev.call::<_, _, ()>("Connect", &()) {
            tracing::info!("{:.1} s: connect: {e}", secs());
            continue;
        }
        let resolved = Instant::now();
        while !dev.get_property::<bool>("ServicesResolved").unwrap_or(false) && resolved.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let objs = objects(conn)?;
        if characteristic(&objs, &phone, GET_TIME).is_some() {
            tracing::info!("{:.1} s: Auto Hotspot service there", secs());
            let outcome = session(conn, &objs, &phone, secrets, started, timeout);
            let _ = dev.call::<_, _, ()>("Disconnect", &());
            return outcome;
        }
        tracing::info!("{:.1} s: no Auto Hotspot service yet, again", secs());
        let _ = dev.call::<_, _, ()>("Disconnect", &());
        if started.elapsed() > timeout {
            bail!("no Auto Hotspot service ({SERVICE}) on the phone");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn session(
    conn: &Connection,
    objs: &Objects,
    phone: &OwnedObjectPath,
    secrets: &Secrets,
    started: Instant,
    timeout: Duration,
) -> Result<Hotspot> {
    let ch = |u: &str| characteristic(objs, phone, u).with_context(|| format!("characteristic {u} missing"));
    let (time, ver, notify, auth_id, status) =
        (ch(GET_TIME)?, ch(VER_UPDATE)?, ch(NOTIFY_MHS_ENABLED)?, ch(ENCRYPTED_AUTH_ID)?, ch(AUTH_STATUS)?);
    // pick the key from the phone's clock, then tell it at once (it picks
    // from its own clock on this write)
    let t: i64 = String::from_utf8_lossy(&read(conn, &time)?).trim().parse().context("phone time")?;
    let key = key_at(&secrets.keys, t).context("no key valid now: run `pingtray hotspot setup` again")?.to_string();
    write(conn, &ver, &[1, 1])?;
    write(conn, &notify, &[1, 0])?;
    write(conn, &auth_id, encrypt(&auth_plaintext(&secrets.guid), &key).as_bytes())?;
    tracing::info!("{:.1} s: credentials sent", started.elapsed().as_secs_f64());
    loop {
        let raw = read(conn, &status)?;
        let hs = parse_status(&decrypt(&String::from_utf8_lossy(&raw), &key)?)?;
        if hs.enabled {
            return Ok(hs);
        }
        if started.elapsed() > timeout {
            bail!("accepted, but the hotspot did not come up");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_round_trip_and_java_hash() {
        let c = encrypt(b"\x01\x0aabcdefghij", "key");
        assert_eq!(decrypt(&c, "key").unwrap(), b"\x01\x0aabcdefghij");
        assert!(decrypt(&c, "other").is_err() || decrypt(&c, "other").unwrap() != b"\x01\x0aabcdefghij");
        // Java: "abc".hashCode() == 96354, same recurrence
        assert_eq!(hash31("abc"), 96354);
        // 200 zero-padded bytes encrypt to 280 Base64 characters
        assert_eq!(encrypt(&[0u8; 200], "k").len(), 280);
    }

    #[test]
    fn keys_and_rows() {
        let rows = provider_rows("Row: 0 _id=1, name=a, value=1\nRow: 1 _id=2, name=smart_tethering_AES_keys, value=100\nk1\n300000\nk2\nRow: 2 _id=3, name=b, value=");
        let keys = parse_keys(&rows["smart_tethering_AES_keys"]);
        assert_eq!(keys, vec![(100, "k1".into()), (300000, "k2".into())]);
        assert_eq!(key_at(&keys, 0), Some("k2"));
        assert_eq!(key_at(&keys, 200_000), None);
    }

    #[test]
    fn status_layout() {
        let mut b = vec![0u8; 200];
        b[0] = 1;
        b[1] = 3;
        b[2..5].copy_from_slice(b"Net");
        b[5] = 2;
        b[6..8].copy_from_slice(b"pw");
        b[8] = 1;
        let h = parse_status(&b).unwrap();
        assert_eq!((h.ssid.as_str(), h.password.as_str(), h.enabled), ("Net", "pw", true));
    }
}

// ---- from the desktop ----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HotspotConfig {
    /// Wake and join the phone's hotspot when there is no network.
    pub auto: bool,
}

/// Whether `pingtray hotspot setup` has been done.
pub fn configured() -> bool {
    secrets_path().exists()
}

/// A desktop notification (best effort).
pub fn notify(summary: &str, body: &str) {
    let _ = std::process::Command::new("notify-send")
        .args(["--app-name=pingtray", "--icon=network-wireless-hotspot", summary, body])
        .status();
}

/// No network at all while Wi-Fi is on and free: Wi-Fi disconnected (not
/// switched off, which NetworkManager calls "unavailable") and no
/// connectivity through anything else either.
fn offline() -> bool {
    let nmcli = |args: &[&str]| {
        std::process::Command::new("nmcli")
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let wifi_free = nmcli(&["-t", "-f", "TYPE,STATE", "device"]).lines().any(|l| l == "wifi:disconnected");
    wifi_free && nmcli(&["networking", "connectivity"]).trim() == "none"
}

/// Watches for "no network" and then runs `pingtray hotspot --connect
/// --notify` (its own process: the Bluetooth exchange blocks for seconds).
pub fn spawn_auto(cfg: HotspotConfig, config_path: PathBuf) {
    if !cfg.auto {
        return;
    }
    const CHECK: Duration = Duration::from_secs(5);
    const OFFLINE_FOR: u32 = 4; // 20 s
    const RETRY_AFTER: Duration = Duration::from_secs(300);
    std::thread::spawn(move || {
        let mut offline_checks = 0;
        let mut last_try: Option<Instant> = None;
        loop {
            std::thread::sleep(CHECK);
            if !configured() {
                continue;
            }
            offline_checks = if offline() { offline_checks + 1 } else { 0 };
            if offline_checks < OFFLINE_FOR || last_try.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
                continue;
            }
            last_try = Some(Instant::now());
            offline_checks = 0;
            tracing::info!("no network: waking the phone's hotspot");
            let Ok(exe) = crate::tray::own_exe() else { continue };
            let _ = std::process::Command::new(exe)
                .arg("--config")
                .arg(&config_path)
                .args(["hotspot", "--connect", "--notify"])
                .status();
        }
    });
}

/// Wakes the hotspot and, with `join`, connects to it (the network may take
/// a few seconds to show up in a scan). Returns its name.
pub fn wake_and_join(join: bool) -> Result<String> {
    // zbus serves our advertisement object on a Tokio runtime
    let rt = tokio::runtime::Runtime::new()?;
    let hs = {
        let _guard = rt.enter();
        wake(Duration::from_secs(40))?
    };
    if join {
        let started = Instant::now();
        loop {
            let out = std::process::Command::new("nmcli")
                .args(["device", "wifi", "connect", &hs.ssid, "password", &hs.password])
                .output()?;
            if out.status.success() {
                break;
            }
            if started.elapsed() > Duration::from_secs(30) {
                bail!("could not join {}: {}", hs.ssid, String::from_utf8_lossy(&out.stderr).trim());
            }
            let _ = std::process::Command::new("nmcli").args(["device", "wifi", "rescan"]).status();
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    Ok(hs.ssid)
}

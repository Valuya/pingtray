//! What the phone last did with this computer: the receiving server notes it
//! in a small file, for the settings window (another process) to show.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Longer without news than this is worth a look: the app repeats its
/// position every 5 minutes at rest, 9 at worst.
const FRESH_MS: i64 = 15 * 60_000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    pub accepted: Option<Accepted>,
    pub refused: Option<Refused>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Accepted {
    pub at_ms: i64,
    /// As in the `location` table, see [`crate::location::source_label`].
    pub source: String,
    pub positions: usize,
    pub encrypted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub at_ms: i64,
    pub reason: Reason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    WrongToken,
    NotEncrypted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Connected,
    Silent,
    Refused,
}

impl Contact {
    /// The file next to the database `db`.
    pub fn path(db: &Path) -> PathBuf {
        db.with_file_name("phone.json")
    }

    /// Nothing yet, or an unreadable file: no contact.
    pub fn load(db: &Path) -> Contact {
        std::fs::read(Contact::path(db)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    /// Only for show: failing to note it must not lose positions.
    pub fn note(db: &Path, change: impl FnOnce(&mut Contact)) {
        let mut contact = Contact::load(db);
        change(&mut contact);
        let path = Contact::path(db);
        // one name per thread: two of them receive, encrypted or not
        let draft = path.with_extension(format!("{:?}.tmp", std::thread::current().id()));
        let written = serde_json::to_vec(&contact)
            .map_err(std::io::Error::from)
            .and_then(|text| std::fs::write(&draft, text))
            .and_then(|()| std::fs::rename(&draft, &path));
        if let Err(e) = written {
            tracing::warn!("{}: {e}", path.display());
        }
    }

    pub fn state(&self, now_ms: i64) -> State {
        let accepted = self.accepted.as_ref().map(|a| a.at_ms);
        let refused = self.refused.as_ref().map(|r| r.at_ms);
        match (accepted, refused) {
            (a, Some(r)) if a.is_none_or(|a| r > a) => State::Refused,
            (Some(a), _) if now_ms - a <= FRESH_MS => State::Connected,
            (Some(_), _) => State::Silent,
            (None, _) => State::Waiting,
        }
    }

    pub fn describe(&self, now_ms: i64) -> String {
        match (self.state(now_ms), &self.accepted, &self.refused) {
            (State::Refused, _, Some(r)) => {
                let why = match r.reason {
                    Reason::WrongToken => "wrong token. Scan the QR code again",
                    Reason::NotEncrypted => "its positions were not encrypted. Update the app, then scan the QR code",
                };
                format!("A phone was refused {}: {why}.", ago(now_ms - r.at_ms))
            }
            (state, Some(a), _) => {
                let app = crate::location::source_label(&a.source);
                let safe = if a.encrypted { "encrypted" } else { "not encrypted" };
                if state == State::Connected {
                    let s = if a.positions == 1 { "" } else { "s" };
                    format!("It works: {app} sent {} position{s} {}, {safe}.", a.positions, ago(now_ms - a.at_ms))
                } else {
                    format!("No news from {app} for {}.", span(now_ms - a.at_ms))
                }
            }
            _ => "No phone has sent anything yet.".into(),
        }
    }
}

fn ago(ms: i64) -> String {
    if ms < 3_000 { "just now".into() } else { format!("{} ago", span(ms)) }
}

fn span(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=172_799 => format!("{} h", s / 3600),
        _ => format!("{} days", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepted(at_ms: i64) -> Accepted {
        Accepted { at_ms, source: "pingtray-android".into(), positions: 1, encrypted: true }
    }

    #[test]
    fn tells_working_from_silent_and_refused() {
        let mut c = Contact::default();
        assert_eq!(c.state(0), State::Waiting);
        c.refused = Some(Refused { at_ms: 1_000, reason: Reason::WrongToken });
        assert_eq!(c.state(2_000), State::Refused);
        c.accepted = Some(accepted(5_000));
        assert_eq!(c.state(6_000), State::Connected);
        assert_eq!(c.describe(15_000), "It works: pingtray Android sent 1 position 10 s ago, encrypted.");
        assert_eq!(c.state(5_000 + FRESH_MS + 1), State::Silent);
        assert_eq!(c.describe(5_000 + 3 * 3_600_000), "No news from pingtray Android for 3 h.");
    }
}

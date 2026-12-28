//! IEC 61850 files: a directory on the IED watched for new files, such as
//! the disturbance records (COMTRADE) a protection relay writes when it
//! trips, each said as an event at `_files` and, with `files_to`, saved on
//! the machine running the bridge.
//!
//! The directory is listed once connected and then every `files_every_ms`
//! at a poll of the first group. The first listing only notes what is
//! there, unless `files_from` is `oldest`; a file that appears after, or
//! whose size or time changes, is new. Where the listing was left stays
//! across a reconnect.

use clasp_core::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::link::Conn;
use crate::driver::DriverError;

/// The most files one listing downloads: the IED's thread waits for a
/// download, and reports and writes with it, so the rest come at the next
/// polls, listed again at once.
const MOST_DOWNLOADS: usize = 1;
/// The most files one listing says when none is downloaded.
const MOST_SAID: usize = 64;
/// Where files are said, under the namespace.
pub const ADDRESS: &str = "_files";

/// A directory to watch, as the options say.
#[derive(Clone, Debug, PartialEq)]
pub struct Watch {
    /// The directory on the IED, `COMTRADE`; none for every file.
    pub directory: Option<String>,
    /// Where new files are saved; none to only say them.
    pub to: Option<PathBuf>,
    /// Take what is already there the first time.
    pub from_oldest: bool,
    pub every: Duration,
    /// The largest file downloaded, in octets.
    pub most_bytes: usize,
}

impl Watch {
    /// From the `files`, `files_to`, `files_from`, `files_every_ms` and
    /// `max_file_mb` options; none without `files`.
    pub fn parse(
        files: Option<&str>,
        to: Option<&str>,
        from: Option<&str>,
        every_ms: Option<u64>,
        max_mb: Option<u64>,
    ) -> Result<Option<Watch>, String> {
        let Some(files) = files.map(str::trim) else {
            if to.is_some() || from.is_some() {
                return Err("files_to and files_from need files: the IED's directory".into());
            }
            return Ok(None);
        };
        let directory = match files.trim_matches('/') {
            "" if files.is_empty() => {
                return Err("files names a directory on the IED, or / for every file".into())
            }
            "" => None,
            dir => Some(dir.to_string()),
        };
        let from_oldest = match from.map(str::trim) {
            None | Some("now") => false,
            Some("oldest") => true,
            Some(other) => return Err(format!("files_from {other:?} is now or oldest")),
        };
        let to = match to.map(str::trim) {
            None => None,
            Some("") => return Err("files_to names a directory on this machine".into()),
            Some(dir) => Some(PathBuf::from(dir)),
        };
        let mb = max_mb.unwrap_or(64);
        if mb == 0 || mb > 4096 {
            return Err("max_file_mb is from 1 to 4096".into());
        }
        Ok(Some(Watch {
            directory,
            to,
            from_oldest,
            every: Duration::from_millis(every_ms.unwrap_or(10_000).clamp(1000, 3_600_000)),
            most_bytes: usize::try_from(mb << 20).unwrap_or(usize::MAX),
        }))
    }
}

/// What has been seen of the directory: each file's size and time.
#[derive(Clone, Debug, Default)]
pub(super) struct Watched {
    seen: HashMap<String, (u32, Option<String>)>,
    /// Whether the first listing has been taken.
    listed: bool,
    /// What was last said of a file that failed, so it is said once.
    said: HashMap<String, String>,
}

/// What a check found: files as events, and how many were new.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub events: Vec<(String, Value)>,
    pub files: u64,
    /// New files wait for the next listing, which is due at once.
    pub more: bool,
}

/// List the directory and take what is new, on the IED's thread. A lost
/// association is an error; a refused listing is said once.
pub(super) fn check(
    conn: &mut Conn,
    watch: &Watch,
    watched: &mut Watched,
) -> Result<Found, DriverError> {
    let mut found = Found::default();
    let dir = watch.directory.clone();
    let listing = match conn.call(move |c| c.file_directory(dir.as_deref())) {
        Ok(listing) => listing,
        Err(DriverError::Device(why)) => {
            let why = format!("the IED's files could not be listed: {why}");
            say_once(watched, "", &why, &mut found);
            return Ok(found);
        }
        Err(e) => return Err(e),
    };
    watched.said.remove("");
    let first = !watched.listed;
    watched.listed = true;
    let mut present = Vec::new();
    let mut taken = 0;
    for entry in listing {
        present.push(entry.name.clone());
        let now = (entry.size, entry.last_modified.clone());
        if watched.seen.get(&entry.name) == Some(&now) {
            continue;
        }
        if first && !watch.from_oldest {
            watched.seen.insert(entry.name, now);
            continue;
        }
        if taken
            == if watch.to.is_some() {
                MOST_DOWNLOADS
            } else {
                MOST_SAID
            }
        {
            found.more = true;
            continue;
        }
        taken += 1;
        let mut m = HashMap::new();
        m.insert("name".to_string(), Value::String(entry.name.clone()));
        m.insert("size".to_string(), Value::Int(i64::from(entry.size)));
        if let Some(t) = &entry.last_modified {
            m.insert("modified".to_string(), Value::String(t.clone()));
        }
        if let Some(to) = &watch.to {
            match save(conn, watch, to, &entry.name) {
                Ok(path) => {
                    m.insert(
                        "saved".to_string(),
                        Value::String(path.display().to_string()),
                    );
                }
                Err(DriverError::Device(why)) => {
                    // Said, and tried again only when it changes: a file
                    // that cannot be saved must not keep the others back.
                    say_once(watched, &entry.name, &why, &mut found);
                    watched.seen.insert(entry.name, now);
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        watched.said.remove(&entry.name);
        watched.seen.insert(entry.name, now);
        found.files += 1;
        found.events.push((ADDRESS.to_string(), Value::Map(m)));
    }
    // A file gone is new again if it comes back.
    watched.seen.retain(|name, _| present.contains(name));
    Ok(found)
}

fn say_once(watched: &mut Watched, name: &str, why: &str, found: &mut Found) {
    if watched.said.get(name).map(String::as_str) == Some(why) {
        return;
    }
    watched.said.insert(name.to_string(), why.to_string());
    let mut m = HashMap::new();
    if !name.is_empty() {
        m.insert("name".to_string(), Value::String(name.to_string()));
    }
    m.insert("error".to_string(), Value::String(why.to_string()));
    found.events.push((ADDRESS.to_string(), Value::Map(m)));
}

/// Download `name` into `to`, whole before it is in place.
fn save(conn: &mut Conn, watch: &Watch, to: &Path, name: &str) -> Result<PathBuf, DriverError> {
    let local = local_name(name, watch.directory.as_deref())
        .ok_or_else(|| DriverError::Device(format!("{name:?} cannot be saved by that name")))?;
    let most = watch.most_bytes;
    let path = name.to_string();
    let bytes = conn.call(move |c| c.read_file(&path, most))?;
    let place = to.join(&local);
    let part = to.join(format!(".{local}.part"));
    let wrote = std::fs::create_dir_all(to)
        .and_then(|()| std::fs::write(&part, &bytes))
        .and_then(|()| std::fs::rename(&part, &place));
    if let Err(e) = wrote {
        let _ = std::fs::remove_file(&part);
        return Err(DriverError::Device(format!(
            "{name} could not be saved in {}: {e}",
            to.display()
        )));
    }
    Ok(place)
}

/// The name a file from the IED is saved by: its path under the watched
/// directory, its parts joined by `_` so files of two directories do not
/// take each other's place, with nothing but letters, digits, `.`, `-` and
/// `_`, never hidden and never `..`.
pub(super) fn local_name(name: &str, directory: Option<&str>) -> Option<String> {
    let name = name.trim_start_matches('/');
    let under = directory
        .and_then(|d| name.strip_prefix(d.trim_matches('/')))
        .map_or(name, |rest| rest.trim_start_matches(['/', '\\']));
    if under.ends_with(['/', '\\']) {
        return None;
    }
    let parts: Vec<&str> = under
        .split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .collect();
    if parts.is_empty() {
        return None;
    }
    let clean: String = parts
        .join("_")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim_start_matches('.');
    (!clean.is_empty()).then(|| clean.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_saved_by_its_path_under_the_directory() {
        let c = Some("COMTRADE");
        let saved = |name: &str, dir: Option<&str>| local_name(name, dir);
        assert_eq!(
            saved("COMTRADE/TRIP_0012.cfg", c).as_deref(),
            Some("TRIP_0012.cfg")
        );
        assert_eq!(saved("COMTRADE/a/x.cfg", c).as_deref(), Some("a_x.cfg"));
        assert_eq!(saved("A/x.cfg", None).as_deref(), Some("A_x.cfg"));
        assert_eq!(saved("B/x.cfg", None).as_deref(), Some("B_x.cfg"));
        assert_eq!(
            saved("a\\b\\rec 1.dat", None).as_deref(),
            Some("a_b_rec_1.dat")
        );
        assert_eq!(
            saved("../../etc/passwd", None).as_deref(),
            Some("etc_passwd")
        );
        assert_eq!(saved("COMTRADE/..", c).as_deref(), None);
        assert_eq!(saved(".hidden", None).as_deref(), Some("hidden"));
        assert_eq!(saved("dir/", None).as_deref(), None);
    }

    #[test]
    fn a_watch_is_a_directory() {
        let w = Watch::parse(
            Some("/COMTRADE/"),
            Some("records"),
            Some("oldest"),
            None,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(w.directory.as_deref(), Some("COMTRADE"));
        assert_eq!(w.to, Some(PathBuf::from("records")));
        assert!(w.from_oldest);
        assert_eq!(w.every, Duration::from_secs(10));
        assert_eq!(w.most_bytes, 64 << 20);
        let all = Watch::parse(Some("/"), None, None, Some(10), Some(1))
            .unwrap()
            .unwrap();
        assert_eq!(all.directory, None);
        assert_eq!(all.every, Duration::from_secs(1));
        assert_eq!(Watch::parse(None, None, None, None, None), Ok(None));
        for bad in [
            Watch::parse(Some(""), None, None, None, None),
            Watch::parse(None, Some("x"), None, None, None),
            Watch::parse(Some("C"), None, Some("later"), None, None),
            Watch::parse(Some("C"), Some(" "), None, None, None),
            Watch::parse(Some("C"), None, None, None, Some(0)),
        ] {
            assert!(bad.is_err(), "{bad:?}");
        }
    }
}

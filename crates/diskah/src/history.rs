//! Scans that are remembered on this computer, to see later what has changed.
//!
//! There is a folder for each scanned folder, and in it a file for each scan
//! that is named after its time.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

use diskah_core::Snapshot;
use sha2::{Digest, Sha256};

const HOUR: u64 = 60 * 60;
pub const DAY: u64 = 24 * HOUR;
/// The older scans are, the fewer are kept: up to this age, one for each of
/// these spans of time. Each takes about 2 MB for a drive with a million files.
const KEPT: [(u64, u64); 4] =
    [(DAY, 4 * HOUR), (14 * DAY, DAY), (90 * DAY, 7 * DAY), (365 * DAY, 30 * DAY)];

/// All remembered scans.
#[derive(Clone, Debug)]
pub struct History(PathBuf);

/// Those of one folder.
#[derive(Clone, Debug)]
pub struct Earlier(PathBuf);

impl History {
    pub fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// Next to the settings. None if there is no place for those either.
    pub fn of_this_user() -> Option<Self> {
        Some(Self::new(eframe::storage_dir("diskah")?.join("scans")))
    }

    /// `serial` tells drives apart that show up in the same place.
    pub fn of(&self, folder: &Path, serial: Option<u64>) -> Earlier {
        let hash = Sha256::new()
            .chain_update(folder.as_os_str().as_encoded_bytes())
            .chain_update(serial.unwrap_or(0).to_le_bytes())
            .finalize();
        let name: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
        Earlier(self.0.join(name))
    }

    /// Forgets all of them.
    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.0) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

impl Earlier {
    /// When they were made, the latest first. Those that are no longer needed
    /// are deleted before.
    pub fn times(&self, now: u64) -> Vec<u64> {
        let (mut times, mut unfinished) = (Vec::new(), Vec::new());
        for entry in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            match name.strip_suffix(UNFINISHED) {
                Some(time) => unfinished.extend(time.parse::<u64>().ok()),
                None => times.extend(name.parse::<u64>().ok()),
            }
        }
        // It is harmless if any of this fails, and will be tried again.
        for time in unfinished.into_iter().filter(|time| time + HOUR < now) {
            let _ = fs::remove_file(self.unfinished(time));
        }
        times.sort_unstable_by(|a, b| b.cmp(a));
        let kept = worth_keeping(&times, now);
        for time in times.iter().filter(|time| !kept.contains(time)) {
            let _ = fs::remove_file(self.file(*time));
        }
        kept
    }

    /// None if it is gone or cannot be read.
    pub fn load(&self, time: u64) -> Option<Snapshot> {
        Snapshot::from_bytes(&fs::read(self.file(time)).ok()?)
    }

    pub fn save(&self, snapshot: &Snapshot) -> io::Result<()> {
        fs::create_dir_all(&self.0)?;
        // So that there is never half a scan, whatever happens.
        let unfinished = self.unfinished(snapshot.time);
        fs::write(&unfinished, snapshot.to_bytes())?;
        fs::rename(&unfinished, self.file(snapshot.time))
    }

    fn file(&self, time: u64) -> PathBuf {
        self.0.join(time.to_string())
    }

    fn unfinished(&self, time: u64) -> PathBuf {
        self.0.join(format!("{time}{UNFINISHED}"))
    }
}

const UNFINISHED: &str = ".new";

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// The latest of each span of time. `times` run from late to early.
fn worth_keeping(times: &[u64], now: u64) -> Vec<u64> {
    let mut kept = Vec::new();
    let mut last = None;
    for &time in times {
        let age = now.saturating_sub(time);
        let Some(&(_, span)) = KEPT.iter().find(|&&(up_to, _)| age < up_to) else { break };
        let part = Some((span, time / span));
        if part != last {
            kept.push(time);
            last = part;
        }
    }
    kept
}

/// How long ago that was, and the date if it was not today.
pub fn describe(time: u64, now: u64) -> String {
    let age = now.saturating_sub(time);
    let count = |count: u64, unit: &str| match count {
        1 => format!("1 {unit} ago"),
        _ => format!("{count} {unit}s ago"),
    };
    match age {
        0..60 => "just now".to_owned(),
        60..HOUR => count(age / 60, "minute"),
        HOUR..DAY => count(age / HOUR, "hour"),
        _ => {
            let date = diskah_core::format_date(time.try_into().unwrap_or(u32::MAX));
            format!("{}, {date}", count(age / DAY, "day"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use diskah_core::Tree;

    const NOW: u64 = 1_800_000_000;

    fn snapshot(time: u64) -> Snapshot {
        let tree = Tree::from_files(PathBuf::from("/"), &[("a/b", 5 << 20), ("c", 1 << 20)]);
        Snapshot::new(&tree, time, true)
    }

    #[test]
    fn scans_are_found_again_for_the_same_folder_and_drive() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(dir.path().join("scans"));
        let earlier = history.of(Path::new("/data"), Some(1));
        assert!(earlier.times(NOW).is_empty());
        for time in [NOW - 5 * DAY, NOW] {
            earlier.save(&snapshot(time)).unwrap();
        }
        let again = History::new(dir.path().join("scans")).of(Path::new("/data"), Some(1));
        assert_eq!(again.times(NOW), [NOW, NOW - 5 * DAY]);
        assert_eq!(again.load(NOW), Some(snapshot(NOW)));
        assert_eq!(again.load(NOW + 1), None);
        assert!(history.of(Path::new("/data"), Some(2)).times(NOW).is_empty());
        assert!(history.of(Path::new("/other"), Some(1)).times(NOW).is_empty());

        history.clear().unwrap();
        assert!(again.times(NOW).is_empty());
        assert!(!dir.path().join("scans").exists());
        history.clear().unwrap();
    }

    #[test]
    fn unfinished_and_broken_scans_do_no_harm() {
        let dir = tempfile::tempdir().unwrap();
        let earlier = History::new(dir.path().to_owned()).of(Path::new("/"), None);
        earlier.save(&snapshot(NOW)).unwrap();
        for time in [NOW - 2 * HOUR, NOW - 1] {
            fs::write(earlier.unfinished(time), "half a scan").unwrap();
        }
        fs::write(earlier.file(NOW - 5 * DAY), "nonsense").unwrap();
        fs::write(earlier.0.join("notes.txt"), "not ours").unwrap();
        assert_eq!(earlier.times(NOW), [NOW, NOW - 5 * DAY]);
        assert_eq!(earlier.load(NOW - 5 * DAY), None);
        assert!(!earlier.unfinished(NOW - 2 * HOUR).exists());
        assert!(earlier.unfinished(NOW - 1).exists(), "it may still be written");
        assert!(earlier.0.join("notes.txt").exists());
    }

    #[test]
    fn fewer_are_kept_the_older_they_are() {
        // One every ten minutes for three years, looked after once a day.
        let mut times: Vec<u64> = Vec::new();
        for time in (NOW - 3 * 365 * DAY..NOW).step_by(600) {
            times.insert(0, time);
            if time % DAY < 600 {
                times = worth_keeping(&times, time);
            }
        }
        let kept = worth_keeping(&times, NOW);
        assert_eq!(kept[0], NOW - 600, "the latest always stays");
        assert!((30..=45).contains(&kept.len()), "{}", kept.len());
        for (from, to, most) in
            [(0, 1, 4 * HOUR), (1, 14, DAY), (14, 90, 7 * DAY), (90, 365, 30 * DAY)]
        {
            let range = NOW - to * DAY..NOW - from * DAY;
            let times: Vec<u64> = kept.iter().copied().filter(|t| range.contains(t)).collect();
            for pair in times.windows(2) {
                assert!(pair[0] - pair[1] <= 2 * most, "{pair:?}");
            }
        }
        assert!(kept.iter().all(|time| time + 365 * DAY > NOW));
    }

    #[test]
    fn times_are_described_by_how_long_ago_they_were() {
        for (age, text) in [
            (5, "just now"),
            (60, "1 minute ago"),
            (59 * 60, "59 minutes ago"),
            (3 * HOUR, "3 hours ago"),
            (DAY, "1 day ago, 2027-01-14"),
            (30 * DAY, "30 days ago, 2026-12-16"),
        ] {
            assert_eq!(describe(NOW - age, NOW), text);
        }
        assert_eq!(describe(NOW + 100, NOW), "just now");
    }
}

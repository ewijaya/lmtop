//! Passive exhaustion evidence. Cache only file positions and pairs of
//! timestamps. A log message is never stored or returned.

use super::{Stamp, stamp};
use crate::domain::QuotaExhaustion;
use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct LogTail {
    files: HashMap<PathBuf, FileTail>,
}

struct FileTail {
    stamp: Stamp,
    offset: u64,
    hits: BTreeSet<(DateTime<Utc>, DateTime<Utc>)>,
}

#[derive(Default)]
pub(super) struct LogReport {
    pub count: usize,
    pub available: bool,
    pub errors: usize,
    pub latest: Option<QuotaExhaustion>,
}

impl LogTail {
    pub fn scan(&mut self, dir: &Path, now: DateTime<Utc>) -> LogReport {
        let mut report = LogReport::default();
        let cutoff = now - Duration::days(7);
        self.files
            .retain(|_, f| DateTime::<Utc>::from(f.stamp.modified) >= cutoff);
        match fs::read_dir(dir.join("log")) {
            Ok(entries) => {
                report.available = true;
                for entry in entries {
                    let result = entry.and_then(|e| {
                        let path = e.path();
                        let Some(start) = log_start(&path) else {
                            return Ok(());
                        };
                        if !e.file_type()?.is_file() {
                            return Ok(());
                        }
                        let current = stamp(&path)?;
                        if DateTime::<Utc>::from(current.modified) < cutoff {
                            return Ok(());
                        }
                        self.read_file(path, current, start)
                    });
                    if result.is_err() {
                        report.errors += 1;
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => report.errors += 1,
        }
        let mut hits = BTreeSet::new();
        for f in self.files.values_mut() {
            f.hits.retain(|(at, _)| *at >= cutoff);
            hits.extend(f.hits.iter().copied().filter(|(at, _)| *at <= now));
        }
        report.count = hits.len();
        report.latest = hits.last().map(|&(at, resets_at)| QuotaExhaustion {
            at,
            resets_at,
            scope: None,
        });
        report
    }

    fn read_file(&mut self, path: PathBuf, current: Stamp, start: NaiveDate) -> io::Result<()> {
        let prior = self.files.get(&path);
        if prior.is_some_and(|f| f.stamp == current) {
            return Ok(());
        }
        let append = prior.filter(|f| current.size > f.stamp.size && current.same_file(&f.stamp));
        let offset = append.map_or(0, |f| f.offset);
        let mut file = File::open(&path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut reader = BufReader::new(file.take(current.size.saturating_sub(offset)));
        let mut hits = append.map(|f| f.hits.clone()).unwrap_or_default();
        let complete = read_hits(&mut reader, offset, start, &mut hits)?;
        self.files.insert(
            path,
            FileTail {
                stamp: current,
                offset: complete,
                hits,
            },
        );
        Ok(())
    }
}

// Revisit a partial final line on append. Most complete lines are examined
// directly in the reader's borrowed buffer. Only a split warning/error can
// occupy the scratch buffer. Discard long lines through their actual newline.
fn read_hits(
    reader: &mut impl BufRead,
    mut offset: u64,
    start: NaiveDate,
    hits: &mut BTreeSet<(DateTime<Utc>, DateTime<Utc>)>,
) -> io::Result<u64> {
    const MAX_LINE: usize = 64 * 1024;
    let mut complete = offset;
    let mut partial = Vec::new();
    let mut discard = false;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(complete);
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let len = newline.map_or(buf.len(), |n| n + 1);
        let fragment = &buf[..len];
        if partial.is_empty() && !matches!(fragment.first(), Some(b'E' | b'W')) {
            discard = true;
        }
        discard |= partial.len() + len > MAX_LINE;
        if !discard {
            if newline.is_some() && partial.is_empty() {
                if let Some(hit) = parse(fragment, start) {
                    hits.insert(hit);
                }
            } else {
                partial.extend_from_slice(fragment);
                if newline.is_some()
                    && let Some(hit) = parse(&partial, start)
                {
                    hits.insert(hit);
                }
            }
        }
        reader.consume(len);
        offset += len as u64;
        if newline.is_some() {
            complete = offset;
            partial.clear();
            discard = false;
        }
    }
}

fn log_start(path: &Path) -> Option<NaiveDate> {
    let name = path
        .file_name()?
        .to_str()?
        .strip_prefix("cli-")?
        .strip_suffix(".log")?;
    NaiveDateTime::parse_from_str(name, "%Y%m%d_%H%M%S")
        .ok()
        .map(|t| t.date())
}

fn after<'a>(data: &'a [u8], needle: &[u8]) -> Option<&'a [u8]> {
    let pos = data.windows(needle.len()).position(|w| w == needle)?;
    data.get(pos + needle.len()..)
}

fn parse(line: &[u8], start: NaiveDate) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let body = after(line, b"ResourceExhausted, HTTP 429")?;
    let body = after(body, b"Individual quota reached")?;
    let duration = after(body, b"Resets in ")?;
    let end = duration
        .iter()
        .position(|b| !b.is_ascii_alphanumeric())
        .unwrap_or(duration.len());
    let seconds = reset_seconds(std::str::from_utf8(&duration[..end]).ok()?)?;
    // The glog prefix and filename use local time. Use the file date for
    // the missing year, including a process that spans New Year's Eve.
    if !matches!(line.first(), Some(b'E' | b'W')) || line.get(5) != Some(&b' ') {
        return None;
    }
    let month = std::str::from_utf8(line.get(1..3)?).ok()?.parse().ok()?;
    let day = std::str::from_utf8(line.get(3..5)?).ok()?.parse().ok()?;
    let year = start.year() + i32::from((month, day) < (start.month(), start.day()));
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time =
        NaiveTime::parse_from_str(std::str::from_utf8(line.get(6..14)?).ok()?, "%H:%M:%S").ok()?;
    let at = Local
        .from_local_datetime(&date.and_time(time))
        .single()?
        .to_utc();
    Some((at, at.checked_add_signed(Duration::try_seconds(seconds)?)?))
}

fn reset_seconds(mut text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    let mut seconds = 0_i64;
    let mut previous = i64::MAX;
    while !text.is_empty() {
        let i = text.bytes().position(|b| !b.is_ascii_digit())?;
        let amount = text[..i].parse::<i64>().ok()?;
        let scale = match text.as_bytes()[i] {
            b'h' => 3600,
            b'm' => 60,
            b's' => 1,
            _ => return None,
        };
        if scale >= previous {
            return None;
        }
        previous = scale;
        seconds = seconds.checked_add(amount.checked_mul(scale)?)?;
        text = &text[i + 1..];
    }
    Some(seconds)
}

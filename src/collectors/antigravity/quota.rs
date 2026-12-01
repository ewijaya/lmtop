//! The CLI owns authentication. Retain only the quota group/bucket metadata
//! from a successful /usage response, with one trend per provider bucket.

use super::process::Spawner;
use crate::aggregation::{QuotaSample, project_quota};
use crate::domain::{Capability, CollectorStatus, ProviderSnapshot, QuotaWindow, QuotaWindowKind};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

pub(super) const INTERVAL_SECS: i64 = 300;
const TIMEOUT: Duration = Duration::from_secs(20);
const DRIFT: &str = "unsupported agy /usage format";
pub(super) const DISABLED_HINT: &str = "enable --live for Antigravity quota";
const API_KEY: &str = "API-key sign-in has no plan quota";

#[derive(Deserialize)]
struct Report {
    status: String,
    command: Command,
}
#[derive(Deserialize)]
struct Command {
    name: String,
    data: Data,
}
#[derive(Deserialize)]
struct Data {
    groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Group {
    name: String,
    buckets: Vec<Bucket>,
}
#[derive(Deserialize)]
struct Bucket {
    id: String,
    window: String,
    remaining_fraction: f64,
    reset_time: DateTime<Utc>,
}

struct Reading {
    id: String,
    group: String,
    window: QuotaWindow,
}

fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 160 && !s.chars().any(char::is_control)
}

fn parse(data: &[u8], at: DateTime<Utc>) -> Result<Vec<Reading>, &'static str> {
    let report: Report = serde_json::from_slice(data).map_err(|_| DRIFT)?;
    if report.status != "SUCCESS" || report.command.name != "usage" {
        return Err(DRIFT);
    }
    let mut readings = Vec::new();
    let mut seen = HashSet::new();
    for group in report.command.data.groups {
        if !label(&group.name) || group.buckets.is_empty() {
            return Err(DRIFT);
        }
        let scope = match group.name.as_str() {
            "Gemini Models" => "Gemini",
            "Claude and GPT models" => "Claude & GPT",
            raw => raw,
        };
        for bucket in group.buckets {
            if !label(&bucket.id)
                || !label(&bucket.window)
                || !(0.0..=1.0).contains(&bucket.remaining_fraction)
                || !seen.insert((group.name.clone(), bucket.id.clone()))
            {
                return Err(DRIFT);
            }
            let (kind, minutes, name) = match bucket.window.as_str() {
                "weekly" => (QuotaWindowKind::Weekly, Some(10080), None),
                "5h" => (QuotaWindowKind::FiveHour, Some(300), None),
                _ => (QuotaWindowKind::Unknown, None, Some(bucket.window)),
            };
            readings.push(Reading {
                id: bucket.id,
                group: group.name.clone(),
                window: QuotaWindow {
                    kind,
                    window_name: name,
                    stale: false,
                    used_percent: (1.0 - bucket.remaining_fraction) * 100.0,
                    window_minutes: minutes,
                    resets_at: (bucket.reset_time != DateTime::UNIX_EPOCH)
                        .then_some(bucket.reset_time),
                    captured_at: at,
                    scope: Some(scope.into()),
                    burn_per_hour: None,
                    projected_exhaustion: None,
                    trend_confidence: None,
                },
            });
        }
    }
    if readings.is_empty() {
        return Err(DRIFT);
    }
    Ok(readings)
}

#[derive(Default)]
pub(super) struct LiveQuota {
    last_attempt: Option<DateTime<Utc>>,
    readings: Vec<Reading>,
    samples: HashMap<(String, String), Vec<QuotaSample>>,
    issue: Option<&'static str>,
}

impl LiveQuota {
    pub fn next_poll_at(&self) -> Option<DateTime<Utc>> {
        self.last_attempt?
            .checked_add_signed(chrono::Duration::seconds(INTERVAL_SECS))
    }

    pub fn unsupported(&self) -> bool {
        self.issue == Some(DRIFT)
    }

    pub fn update(&mut self, now: DateTime<Utc>, path: Option<&Path>, spawner: &dyn Spawner) {
        if self
            .last_attempt
            .is_some_and(|t| now.signed_duration_since(t).num_seconds() < INTERVAL_SECS)
        {
            return;
        }
        self.last_attempt = Some(now);
        let result = path
            .ok_or("agy executable unavailable")
            .and_then(|p| spawner.run(p, &["-p", "/usage", "--output-format", "json"], TIMEOUT))
            .and_then(|out| match out.code {
                Some(0) => parse(&out.stdout, out.completed_at),
                Some(2) => Err(API_KEY),
                _ => Err("agy /usage exited unsuccessfully"),
            });
        match result {
            Ok(mut readings) => {
                let mut series = HashMap::new();
                for r in &mut readings {
                    let w = &mut r.window;
                    let key = (r.group.clone(), r.id.clone());
                    let mut points = self.samples.remove(&key).unwrap_or_default();
                    let previous = self
                        .readings
                        .iter()
                        .find(|old| old.group == r.group && old.id == r.id);
                    if previous.is_some_and(|old| old.window.resets_at != w.resets_at) {
                        points.clear();
                    }
                    points.retain(|p| {
                        w.captured_at
                            .signed_duration_since(p.captured_at)
                            .num_hours()
                            < 24
                    });
                    points.push(QuotaSample {
                        captured_at: w.captured_at,
                        used_percent: w.used_percent,
                    });
                    let projection = project_quota(&points, w.captured_at);
                    w.burn_per_hour = projection.burn_per_hour;
                    w.projected_exhaustion = projection.projected_exhaustion;
                    w.trend_confidence = projection.confidence;
                    series.insert(key, points);
                }
                self.samples = series;
                self.readings = readings;
                self.issue = None;
            }
            Err(reason) => {
                if reason == API_KEY {
                    self.readings.clear();
                    self.samples.clear();
                }
                self.issue = Some(reason);
            }
        }
    }

    pub fn apply(&self, snapshot: &mut ProviderSnapshot) {
        snapshot.quota_note = self.issue.map(str::to_owned);
        if let Some(reason) = self.issue.filter(|&s| s != API_KEY) {
            snapshot.health.status = CollectorStatus::Degraded;
            let message = snapshot
                .health
                .message
                .take()
                .map(|s| format!("{s} · "))
                .unwrap_or_default();
            snapshot.health.message = Some(format!(
                "{message}Antigravity quota {}: {reason}",
                if self.readings.is_empty() {
                    "unavailable"
                } else {
                    "stale"
                }
            ));
        }
        if self.readings.is_empty() {
            return;
        }
        snapshot
            .capabilities
            .extend([Capability::ProviderQuota, Capability::ResetTimes]);
        for r in &self.readings {
            let mut w = r.window.clone();
            if self.issue.is_some() {
                w.stale = true;
                w.burn_per_hour = None;
                w.projected_exhaustion = None;
                w.trend_confidence = None;
            }
            snapshot.quota_windows.push(w);
        }
    }

    pub fn describe(&self, now: DateTime<Utc>) -> String {
        let Some(first) = self.readings.first() else {
            return format!("unavailable ({})", self.issue.unwrap_or(DISABLED_HINT));
        };
        let age = now
            .signed_duration_since(first.window.captured_at)
            .num_seconds()
            .max(0);
        let mut summary = format!(
            "{} · last OK {age}s ago",
            if self.issue.is_some() {
                "stale"
            } else {
                "enabled"
            }
        );
        for r in &self.readings {
            let w = &r.window;
            summary.push_str(&format!(
                "\n                     {} · {} {:.2}% left{}",
                r.group,
                w.window_name.as_deref().unwrap_or(w.kind.label()),
                100.0 - w.used_percent,
                if w.is_expired(now) { " (stale)" } else { "" }
            ));
        }
        summary
    }
}

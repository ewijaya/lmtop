//! The `doctor` subcommand and privacy-safe diagnostics.

use crate::domain::{Capability, Provider, ProviderSnapshot, SharedPlan};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Replace the user's home directory with `~` in any user-visible path or
/// message. Diagnostics must never leak absolute home paths, and nothing in
/// this module ever reads credential file contents.
pub fn redact_path(text: &str) -> String {
    match std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        Ok(home) if !home.is_empty() => text.replace(&home, "~"),
        _ => text.to_string(),
    }
}

/// What a collector discovered about its provider installation. Presence
/// booleans only — no credential contents, no file bodies.
#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryInfo {
    pub provider: Provider,
    pub installed: bool,
    /// Redacted (`~`-relative) session directories that exist.
    pub session_dirs: Vec<String>,
    pub session_files: u64,
    /// Whether an authentication artifact exists (presence only).
    pub auth_present: bool,
    pub cli_version: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub version: String,
    pub config_path: Option<String>,
    pub providers: Vec<ProviderDoctor>,
}

#[derive(Debug, Serialize)]
pub struct ProviderDoctor {
    pub discovery: DiscoveryInfo,
    pub enabled: bool,
    pub status: String,
    pub message: Option<String>,
    pub files_scanned: u64,
    pub parse_errors: u64,
    pub last_data_at: Option<String>,
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) opencode: Option<OpenCodeDoctor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) antigravity: Option<AntigravityDoctor>,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct AntigravityDoctor {
    pub data_dir: Option<String>,
    pub found: bool,
    pub readable: bool,
    pub agy: Option<String>,
    pub version: Option<String>,
    pub conversations: usize,
    pub subagents: usize,
    pub run_states: BTreeMap<String, usize>,
    pub killed: Option<usize>,
    pub max_depth: Option<u32>,
    pub trajectories: Option<(u64, u64)>,
    pub skipped: usize,
    pub missing: usize,
    pub models: BTreeMap<String, usize>,
    pub unknown: Vec<u64>,
    pub other: Vec<String>,
    pub quota: String,
    pub log_hits: Option<usize>,
    pub log_errors: usize,
    pub last_hit: Option<String>,
}

impl AntigravityDoctor {
    fn render(&self, out: &mut String) {
        let state = if self.readable {
            "found, read-only OK"
        } else if self.found {
            "found"
        } else {
            "not found"
        };
        out.push_str(&format!(
            "  data dir:          {} ({state})\n  agy:               {} (version {})\n",
            self.data_dir.as_deref().unwrap_or("unavailable"),
            self.agy.as_deref().unwrap_or("unavailable"),
            self.version.as_deref().unwrap_or("unavailable")
        ));
        if self.found {
            out.push_str(&format!(
                "  conversations:     {} (subagents: {}, skipped/unreadable: {})\n",
                self.conversations, self.subagents, self.skipped
            ));
            if self.readable {
                let states = self
                    .run_states
                    .iter()
                    .map(|(state, n)| format!("{state} {n}"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let killed = self
                    .killed
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "unavailable".into());
                let depth = self
                    .max_depth
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "unavailable".into());
                out.push_str(&format!(
                    "  run states:        {} · killed {killed} · max depth {depth}\n",
                    if states.is_empty() {
                        "unavailable"
                    } else {
                        &states
                    }
                ));
                let links = self
                    .trajectories
                    .map(|(linked, total)| format!("{linked}/{total} linked to their conversation"))
                    .unwrap_or_else(|| "unavailable".into());
                out.push_str(&format!("  trajectories:      {links}\n"));
                out.push_str(&format!("  generations:       {} counted in retention · {} response steps without usage\n", self.models.values().sum::<usize>(),self.missing));
                let models = self
                    .models
                    .iter()
                    .map(|(id, n)| format!("{id} {n}"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                out.push_str(&format!(
                    "  models:            {}\n",
                    if models.is_empty() { "none" } else { &models }
                ));
                let unknown = self
                    .unknown
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!(
                    "  unknown enums:     {}\n",
                    if unknown.is_empty() { "none" } else { &unknown }
                ));
                if !self.other.is_empty() {
                    out.push_str(&format!(
                        "  unknown counters:  {} (excluded from totals)\n",
                        self.other.join(", ")
                    ));
                }
            }
        }
        out.push_str("  cache writes:      not reported by agy (counted as 0)\n");
        out.push_str(&format!("  live quota:        {}\n", self.quota));
        let count = self
            .log_hits
            .map(|n| n.to_string())
            .unwrap_or_else(|| "unavailable".into());
        out.push_str(&format!("  quota 429s (7 d):  {count}"));
        if self.log_errors > 0 {
            out.push_str(" (incomplete, log read failed)");
        }
        if let Some(hit) = &self.last_hit {
            out.push_str(&format!(" · {hit}"));
        }
        out.push('\n');
    }
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct OpenCodeDoctor {
    pub database: Option<String>,
    pub found: bool,
    pub readable: bool,
    pub version: Option<String>,
    pub migration: Option<String>,
    pub usage: Option<OpenCodeUsageDoctor>,
    pub shared_plans: Vec<SharedPlan>,
    pub hints: Vec<&'static str>,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct OpenCodeUsageDoctor {
    pub sessions: u64,
    pub archived: u64,
    pub counted: BTreeMap<String, MessageTally>,
    pub skipped: BTreeMap<String, MessageTally>,
    pub failed_messages: usize,
    pub auxiliary_counted: u128,
    pub auxiliary_skipped: u128,
    pub auxiliary_unknown: u128,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct MessageTally {
    pub messages: usize,
    pub tokens: u128,
}

impl OpenCodeDoctor {
    fn render(&self, out: &mut String) {
        let state = match (self.found, self.readable) {
            (true, true) => "found, read-only OK",
            (true, false) => "found, not read",
            (false, _) => "not found",
        };
        out.push_str(&format!(
            "  database:         {} ({state})\n  opencode version: {}   schema: {}\n",
            self.database.as_deref().unwrap_or("none"),
            self.version.as_deref().unwrap_or("unavailable"),
            self.migration.as_deref().unwrap_or("unavailable"),
        ));
        if let Some(usage) = &self.usage {
            out.push_str(&format!(
                "  sessions (48 h):  {} ({} archived)\n",
                usage.sessions, usage.archived,
            ));
            for (label, tallies) in [("counted", &usage.counted), ("skipped", &usage.skipped)] {
                let total = tallies.values().map(|t| t.messages).sum::<usize>();
                let by_upstream = tallies
                    .iter()
                    .map(|(upstream, tally)| {
                        let mirrored = if label == "skipped" && upstream == "claude-agent" {
                            ", mirrored in Claude Code transcripts"
                        } else {
                            ""
                        };
                        format!(
                            "{upstream}: {}, {} tokens{mirrored}",
                            tally.messages, tally.tokens
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                let details = if by_upstream.is_empty() {
                    String::new()
                } else {
                    format!(" ({by_upstream})")
                };
                out.push_str(&format!("  messages {label}: {total}{details}\n"));
            }
            out.push_str(&format!("  failed messages:  {}\n", usage.failed_messages));
            out.push_str(&format!(
                "  auxiliary tokens: counted {} · not counted {} (skipped upstream: {}, unknown upstream: {})\n",
                usage.auxiliary_counted,
                usage.auxiliary_skipped + usage.auxiliary_unknown,
                usage.auxiliary_skipped,
                usage.auxiliary_unknown,
            ));
        }
        out.push_str("  quota:            none");
        if !self.shared_plans.is_empty() {
            let pointers = self
                .shared_plans
                .iter()
                .map(|p| format!("see {} panel for {} plan", p.panel(), p.name()))
                .collect::<Vec<_>>()
                .join("; ");
            out.push_str(&format!(" ({pointers})"));
        }
        out.push('\n');
        for hint in &self.hints {
            out.push_str(&format!("  hint:             {hint}\n"));
        }
    }
}

impl ProviderDoctor {
    pub fn from_snapshot(
        discovery: DiscoveryInfo,
        enabled: bool,
        snapshot: &ProviderSnapshot,
    ) -> Self {
        let last_data_at = snapshot
            .sessions
            .first()
            .and_then(|s| s.last_activity)
            .map(|t| t.to_rfc3339());
        ProviderDoctor {
            discovery,
            enabled,
            status: format!("{:?}", snapshot.health.status).to_lowercase(),
            message: snapshot.health.message.clone(),
            files_scanned: snapshot.health.files_scanned,
            parse_errors: snapshot.health.parse_errors,
            last_data_at,
            capabilities: snapshot
                .capabilities
                .iter()
                .map(|c| c.label().to_string())
                .collect(),
            opencode: None,
            antigravity: None,
        }
    }
}

impl DoctorReport {
    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("{} {}\n", crate::branding::APP_NAME, self.version));
        out.push_str(&format!(
            "config: {}\n\n",
            self.config_path.as_deref().unwrap_or("(defaults, no file)")
        ));
        for p in &self.providers {
            let d = &p.discovery;
            out.push_str(&format!("[{}]\n", d.provider.display_name()));
            out.push_str(&format!("  enabled:        {}\n", p.enabled));
            out.push_str(&format!("  installed:      {}\n", d.installed));
            if let Some(details) = &p.opencode {
                details.render(&mut out);
            } else if let Some(details) = &p.antigravity {
                details.render(&mut out);
            } else {
                if let Some(v) = &d.cli_version {
                    out.push_str(&format!("  cli version:    {v}\n"));
                }
                if d.session_dirs.is_empty() {
                    out.push_str("  session dirs:   none found\n");
                } else {
                    for dir in &d.session_dirs {
                        out.push_str(&format!("  session dir:    {dir}\n"));
                    }
                }
                out.push_str(&format!("  session files:  {}\n", d.session_files));
                out.push_str(&format!(
                    "  auth:           {}\n",
                    if d.auth_present {
                        "present (not read)"
                    } else {
                        "not found"
                    }
                ));
            }
            out.push_str(&format!("  status:         {}\n", p.status));
            if let Some(m) = &p.message {
                out.push_str(&format!("  note:           {m}\n"));
            }
            out.push_str(&format!(
                "  parse health:   {} files scanned, {} parse errors\n",
                p.files_scanned, p.parse_errors
            ));
            out.push_str(&format!(
                "  last data:      {}\n",
                p.last_data_at.as_deref().unwrap_or("none")
            ));
            out.push_str(&format!(
                "  capabilities:   {}\n\n",
                if p.capabilities.is_empty() {
                    "none".to_string()
                } else {
                    p.capabilities.join(", ")
                }
            ));
        }
        out
    }
}

/// All capabilities as label strings, for reporting.
pub fn capability_labels(caps: &[Capability]) -> Vec<String> {
    caps.iter().map(|c| c.label().to_string()).collect()
}

/// Redacted display form of a directory list.
pub fn redacted_dirs(dirs: &[PathBuf]) -> Vec<String> {
    dirs.iter()
        .map(|d| redact_path(&d.display().to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_home_directory() {
        let home = std::env::var("HOME").unwrap();
        let input = format!("{home}/.codex/sessions");
        assert_eq!(redact_path(&input), "~/.codex/sessions");
        assert!(!redact_path(&input).contains(&home));
    }

    #[test]
    fn leaves_other_paths_alone() {
        assert_eq!(redact_path("/var/log/thing"), "/var/log/thing");
    }
}

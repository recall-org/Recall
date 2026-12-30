use std::collections::HashSet;
use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};

use crate::adapters;
use crate::db::search::TimeRange;
use crate::db::store::Store;
use crate::session::related::{
    UnresolvedReason, UnresolvedRelatedRef, expand_downward, expand_downward_with_confer_path,
    map_confer_agent_to_source,
};
use crate::types::Session;

use super::{UsageReport, UsageReportAccumulator};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SessionSeedInput {
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[serde(default)]
    pub(crate) source: Option<String>,
    #[serde(default)]
    pub(crate) source_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SessionSetCoverage {
    pub(crate) seed_count: usize,
    pub(crate) resolved_sessions: usize,
    pub(crate) expanded_related_sessions: usize,
    pub(crate) sessions_with_usage: usize,
    pub(crate) sessions_without_usage: usize,
    pub(crate) unresolved_count: usize,
    pub(crate) unresolved_references: Vec<UnresolvedRelatedRef>,
    pub(crate) shared_with_external_events: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) earliest_started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) latest_updated_at: Option<i64>,
}

pub(crate) fn read_session_seeds(path: &str) -> Result<Vec<SessionSeedInput>> {
    let raw = if path == "-" {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf).context("read session selectors from stdin")?;
        buf
    } else {
        fs::read_to_string(path).with_context(|| format!("read session selectors from {path}"))?
    };
    parse_session_seeds(&raw)
}

pub(crate) fn parse_session_seeds(raw: &str) -> Result<Vec<SessionSeedInput>> {
    let mut seeds = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let item: SessionSeedInput = serde_json::from_str(trimmed)
            .with_context(|| format!("invalid JSONL session selector at line {}", idx + 1))?;
        let has_id = item.id.as_deref().is_some_and(|s| !s.trim().is_empty());
        let has_source = item.source.as_deref().is_some_and(|s| !s.trim().is_empty());
        let has_source_id = item.source_id.as_deref().is_some_and(|s| !s.trim().is_empty());
        if !has_id && !(has_source && has_source_id) {
            bail!(
                "session selector at line {} requires either id or both source and source_id",
                idx + 1
            );
        }
        seeds.push(item);
    }
    Ok(seeds)
}

pub(crate) fn build_session_set_usage_report(
    store: &Store,
    seeds: &[SessionSeedInput],
    related: bool,
    sources: Option<&[String]>,
    time_range: TimeRange,
) -> Result<UsageReport> {
    build_session_set_usage_report_inner(store, seeds, related, sources, time_range, None, false)
}

#[cfg(test)]
pub(crate) fn build_session_set_usage_report_with_confer_path(
    store: &Store,
    seeds: &[SessionSeedInput],
    related: bool,
    sources: Option<&[String]>,
    time_range: TimeRange,
    confer_rooms_path: Option<&Path>,
) -> Result<UsageReport> {
    build_session_set_usage_report_inner(
        store,
        seeds,
        related,
        sources,
        time_range,
        confer_rooms_path,
        true,
    )
}

fn build_session_set_usage_report_inner(
    store: &Store,
    seeds: &[SessionSeedInput],
    related: bool,
    sources: Option<&[String]>,
    time_range: TimeRange,
    confer_rooms_path: Option<&Path>,
    override_confer_path: bool,
) -> Result<UsageReport> {
    let mut resolved_seeds: Vec<Session> = Vec::new();
    let mut seen_seed_ids: HashSet<String> = HashSet::new();
    let mut unresolved: Vec<UnresolvedRelatedRef> = Vec::new();
    let mut seen_unresolved: HashSet<UnresolvedRelatedRef> = HashSet::new();

    for seed in seeds {
        if let Some(id) = seed.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match store.get_session_by_id(id)? {
                Some(session) => {
                    if seen_seed_ids.insert(session.id.clone()) {
                        resolved_seeds.push(session);
                    }
                }
                None => push_unresolved(
                    &mut unresolved,
                    &mut seen_unresolved,
                    UnresolvedRelatedRef {
                        reason: UnresolvedReason::NotIndexed,
                        via: Some("seed".to_string()),
                        source: None,
                        source_id: Some(id.to_string()),
                        role_label: None,
                        room_id: None,
                    },
                ),
            }
            continue;
        }

        let raw_source = seed.source.as_deref().unwrap_or("").trim();
        let source = normalize_seed_source(raw_source);
        let source_id = seed.source_id.as_deref().unwrap_or("").trim();

        if let Some(session) = store.get_native_session(&source, source_id)? {
            if seen_seed_ids.insert(session.id.clone()) {
                resolved_seeds.push(session);
            }
            continue;
        }

        match store.get_session_by_source_id(&source, source_id) {
            Ok(Some(session)) => {
                if seen_seed_ids.insert(session.id.clone()) {
                    resolved_seeds.push(session);
                }
            }
            Ok(None) => push_unresolved(
                &mut unresolved,
                &mut seen_unresolved,
                UnresolvedRelatedRef {
                    reason: UnresolvedReason::NotIndexed,
                    via: Some("seed".to_string()),
                    source: Some(source),
                    source_id: Some(source_id.to_string()),
                    role_label: None,
                    room_id: None,
                },
            ),
            Err(err) if err.to_string().contains("ambiguous") => push_unresolved(
                &mut unresolved,
                &mut seen_unresolved,
                UnresolvedRelatedRef {
                    reason: UnresolvedReason::Ambiguous,
                    via: Some("seed".to_string()),
                    source: Some(source),
                    source_id: Some(source_id.to_string()),
                    role_label: None,
                    room_id: None,
                },
            ),
            Err(err) => return Err(err),
        }
    }

    let seed_resolved_count = resolved_seeds.len();
    let final_sessions = if related {
        let expansion = if override_confer_path {
            expand_downward_with_confer_path(store, &resolved_seeds, confer_rooms_path)?
        } else {
            expand_downward(store, &resolved_seeds)?
        };
        for item in expansion.unresolved {
            push_unresolved(&mut unresolved, &mut seen_unresolved, item);
        }
        expansion.sessions
    } else {
        resolved_seeds
    };

    let included_ids: HashSet<String> = final_sessions.iter().map(|s| s.id.clone()).collect();
    let now = ZonedDateTime::now();
    let cutoff = time_range.cutoff_millis_at(&now);
    let mut acc = UsageReportAccumulator::new(now.date());

    if !included_ids.is_empty() {
        store.fold_usage_slices_after(sources, cutoff, (), |(), slice| {
            if included_ids.contains(&slice.session_id) {
                acc.add_slice(&slice);
            }
        })?;
    }

    let mut earliest_started_at: Option<i64> = None;
    let mut latest_updated_at: Option<i64> = None;
    for session in &final_sessions {
        let active_ts = session.updated_at.unwrap_or(session.started_at);
        if cutoff.is_none_or(|c| active_ts >= c) {
            acc.add_zero_event_session(&session.id, active_ts);
        }
        if session.started_at > 0 {
            earliest_started_at = Some(
                earliest_started_at.map_or(session.started_at, |cur| cur.min(session.started_at)),
            );
        }
        if active_ts > 0 {
            latest_updated_at = Some(latest_updated_at.map_or(active_ts, |cur| cur.max(active_ts)));
        }
    }

    let shared_with_external_events =
        store.shared_external_usage_event_count(sources, cutoff, &included_ids)?;
    let mut report = acc.finish();
    let resolved_sessions = included_ids.len();
    let sessions_with_usage = report.summary.sessions;
    let sessions_without_usage = resolved_sessions.saturating_sub(sessions_with_usage);

    report.coverage = Some(SessionSetCoverage {
        seed_count: seeds.len(),
        resolved_sessions,
        expanded_related_sessions: resolved_sessions.saturating_sub(seed_resolved_count),
        sessions_with_usage,
        sessions_without_usage,
        unresolved_count: unresolved.len(),
        unresolved_references: unresolved,
        shared_with_external_events,
        earliest_started_at,
        latest_updated_at,
    });
    Ok(report)
}

fn push_unresolved(
    list: &mut Vec<UnresolvedRelatedRef>,
    seen: &mut HashSet<UnresolvedRelatedRef>,
    item: UnresolvedRelatedRef,
) {
    if seen.insert(item.clone()) {
        list.push(item);
    }
}

fn normalize_seed_source(raw: &str) -> String {
    let trimmed = raw.trim();
    for adapter in adapters::all_adapters() {
        if adapter.id().eq_ignore_ascii_case(trimmed)
            || adapter.label().eq_ignore_ascii_case(trimmed)
        {
            return adapter.id().to_string();
        }
    }
    map_confer_agent_to_source(trimmed).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::store::SessionTopologyWrite;
    use crate::types::{Message, ParentLink, ParentRelation, Role, ThreadRole};

    fn make_session(id: &str, source: &str, source_id: &str, started_at: i64) -> Session {
        Session {
            id: id.to_string(),
            source: source.to_string(),
            source_id: source_id.to_string(),
            title: id.to_string(),
            started_at,
            updated_at: Some(started_at + 1000),
            message_count: 1,
            ..crate::types::test_support::session(id)
        }
    }

    #[test]
    fn session_set_usage_expands_downward_preserves_global_ownership_and_reports_coverage() {
        let store = Store::open_in_memory().unwrap();
        let external = make_session("ext", "claude-code", "ext-src", 1_000);
        let seed_a = make_session("seed-a", "claude-code", "seed-a-src", 2_000);
        let child_b = make_session("child-b", "claude-code", "child-b-src", 3_000);
        let empty_c = make_session("empty-c", "claude-code", "empty-c-src", 4_000);

        let shared_ev = crate::types::test_support::usage_event("assistant:req-shared:msg-1");
        let own_ev = crate::types::test_support::usage_event("assistant:req-own:msg-2");
        let child_ev = crate::types::test_support::usage_event("assistant:req-child:msg-3");
        let msg = |sid: &str| {
            vec![Message {
                session_id: sid.to_string(),
                role: Role::User,
                content: "hi".to_string(),
                timestamp: Some(1_000),
                seq: 0,
                ..Default::default()
            }]
        };

        store
            .persist_session_with_usage(
                &external,
                &msg("ext"),
                std::slice::from_ref(&shared_ev),
                Some(1),
            )
            .unwrap();
        store
            .persist_session_with_usage(&seed_a, &msg("seed-a"), &[shared_ev, own_ev], Some(1))
            .unwrap();
        store
            .persist_session_with_usage_and_events_with_topology(
                &child_b,
                &msg("child-b"),
                &[child_ev],
                Some(1),
                &[],
                None,
                &SessionTopologyWrite {
                    thread_role: Some(ThreadRole::Subagent),
                    parents: &[ParentLink {
                        relation: ParentRelation::Spawn,
                        source: "claude-code".into(),
                        source_id: "seed-a-src".into(),
                        parent_action_id: None,
                    }],
                    parser_version: Some(1),
                },
            )
            .unwrap();
        store.persist_session_with_usage(&empty_c, &msg("empty-c"), &[], Some(1)).unwrap();

        let seeds = parse_session_seeds(
            r#"{"source":"claude","source_id":"seed-a-src"}
{"source":"claude-code","source_id":"empty-c-src"}
{"source":"codex","source_id":"missing-seed"}"#,
        )
        .unwrap();

        let report = build_session_set_usage_report_with_confer_path(
            &store,
            &seeds,
            true,
            None,
            TimeRange::All,
            None,
        )
        .unwrap();

        assert_eq!(report.summary.sessions, 2);
        assert_eq!(report.summary.events, 2);
        let cov = report.coverage.expect("coverage present");
        assert_eq!(cov.seed_count, 3);
        assert_eq!(cov.resolved_sessions, 3);
        assert_eq!(cov.expanded_related_sessions, 1);
        assert_eq!(cov.sessions_with_usage, 2);
        assert_eq!(cov.sessions_without_usage, 1);
        assert_eq!(cov.unresolved_count, 1);
        assert_eq!(cov.shared_with_external_events, 1);
        assert_eq!(cov.earliest_started_at, Some(2_000));
        assert_eq!(cov.latest_updated_at, Some(5_000));
    }
}

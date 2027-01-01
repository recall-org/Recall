use super::FileHistoryHit;
use crate::types::FileEvidenceKind;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileOutcome {
    pub(crate) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) event_ref: Option<String>,
}

pub(super) fn lookup(
    tx: &rusqlite::Transaction<'_>,
    row: &FileHistoryHit,
) -> anyhow::Result<Option<FileOutcome>> {
    if !matches!(
        row.hit.kind.as_str(),
        "file_read" | "file_write" | "tool_call" | "command" | "search"
    ) || !row.evidence.files.iter().any(|file| {
        matches!(file.evidence.kind, FileEvidenceKind::Call | FileEvidenceKind::Command)
    }) {
        return Ok(None);
    }
    let unknown = Some(FileOutcome { status: "unknown".into(), event_ref: None });
    let Some(key) = row.evidence.tool_call_id.as_deref().filter(|id| !id.trim().is_empty()) else {
        return Ok(unknown);
    };
    if row.evidence.visibility.as_deref().is_some_and(|v| v != "visible") {
        return Ok(unknown);
    }
    let mut stmt = tx.prepare_cached(
        "SELECT id, CASE WHEN kind = 'tool_result' AND event_seq > ?3
                     AND COALESCE(visibility, 'visible') = 'visible'
                     AND status IN ('success', 'error') THEN status END
         FROM session_events
         WHERE session_id = ?1 AND tool_call_id = ?2 AND id != ?4
         LIMIT 2",
    )?;
    let mut peers =
        stmt.query(rusqlite::params![row.hit.session.id, key, row.hit.event_seq, row.event_id])?;
    let Some(peer) = peers.next()? else {
        return Ok(unknown);
    };
    let id = peer.get(0)?;
    let Some(status) = peer.get::<_, Option<String>>(1)? else {
        return Ok(unknown);
    };
    if peers.next()?.is_some() {
        return Ok(unknown);
    }
    let reference = crate::db::event_store::event_reference(tx, id)?;
    Ok(Some(FileOutcome { status, event_ref: Some(serde_json::to_string(&reference)?) }))
}

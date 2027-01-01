use super::*;

pub(super) fn eligible(filters: &SearchFilters, tokens: &[String], limit: usize) -> bool {
    filters.per_session_limit == Some(1)
        && filters.excluded_session_id.is_none()
        && limit == 10
        && matches!(tokens, [token] if token.bytes().all(|b| b.is_ascii_alphanumeric()))
}

impl SearchEngine<'_> {
    pub(super) fn ranked_message_window(
        &self,
        query: &str,
        limit: usize,
    ) -> anyhow::Result<Option<Vec<MessageRow>>> {
        let mut stmt = self.conn.prepare(
            "WITH candidates AS MATERIALIZED (
                SELECT rowid AS id, rank AS score FROM messages_fts
                WHERE messages_fts MATCH ?1 ORDER BY rank, rowid LIMIT ?2
             )
             SELECT c.id, s.id, c.score,
                    (SELECT CASE WHEN COUNT(*) = ?2 THEN MAX(score) END FROM candidates)
             FROM candidates c LEFT JOIN messages m ON m.id=c.id
             LEFT JOIN sessions s ON s.id=m.session_id
             ORDER BY c.score, COALESCE(m.timestamp, s.updated_at, s.started_at) DESC,
                      m.session_id ASC, m.seq DESC, m.id DESC",
        )?;
        let mut rows = stmt.query(rusqlite::params![query, RANK_WINDOW])?;
        let mut sessions = HashSet::new();
        let mut ids = Vec::with_capacity(limit);
        while let Some(row) = rows.next()? {
            let score: f64 = row.get(2)?;
            let cutoff: Option<f64> = row.get(3)?;
            if cutoff.is_some_and(|bound| score >= bound) {
                return Ok(None);
            }
            let Some(session_id) = row.get::<_, Option<String>>(1)? else {
                continue;
            };
            if sessions.insert(session_id) {
                ids.push(row.get::<_, i64>(0)?);
                if ids.len() == limit {
                    break;
                }
            }
        }
        if ids.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let hits = self.message_rows(
            "SELECT m.id, m.session_id, s.source_id, s.source, s.title, m.seq, m.role, m.timestamp,
                    (SELECT snippet(messages_fts, 0, char(1), char(2), '…', 48)
                     FROM messages_fts WHERE messages_fts.rowid=m.id AND messages_fts MATCH ?1),
                    s.directory
             FROM json_each(?2) h CROSS JOIN messages m ON m.id=h.value
             JOIN sessions s ON s.id=m.session_id ORDER BY h.key",
            &[Box::new(query.to_owned()), Box::new(serde_json::to_string(&ids)?)],
            ExcerptSource::Marked(&[]),
        )?;
        Ok(Some(hits))
    }
}

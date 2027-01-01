use super::*;
use crate::types::{FileEvidence, FileOperation};

#[test]
fn file_outcomes_require_a_unique_visible_pair_across_pages() {
    let store = setup();
    store.insert_session(&session("s1", "codex", "edits", 5000)).unwrap();
    let path = "/work/invoice.py";
    let mut events = Vec::new();
    for key in ["a", "b", "duplicate", "duplicate", "hidden"] {
        let mut call = event(
            u32::try_from(events.len()).unwrap(),
            "file_write",
            Some(path),
            None,
            None,
            Some("Edit"),
        );
        call.files.push(FileEvidence::call(path.into(), FileOperation::Write, None));
        call.tool_call_id = Some(key.into());
        events.push(call);
    }
    for (key, status) in
        [("b", "error"), ("a", "success"), ("duplicate", "success"), ("hidden", "error")]
    {
        let mut result =
            event(u32::try_from(events.len()).unwrap(), "tool_result", None, None, None, None);
        result.tool_call_id = Some(key.into());
        result.status = Some(status.into());
        if key == "hidden" {
            result.visibility = Some(EvidenceVisibility::Hidden);
        }
        events.push(result);
    }
    persist_events(&store, "codex", "s1", &events);
    let index = ready(store);
    let mut args = FileHistoryArgs {
        target_project: Some("https://github.com/example/project.git".into()),
        limit: Some(1),
        ..file_history_args(path)
    };
    let page = file_history(&index, &args).unwrap();
    assert!(serde_json::json!(page.events[0])["evidence"].get("outcome").is_none());
    args.include_outcome = Some(true);
    for expected in ["unknown", "unknown", "unknown", "error", "success"] {
        let page = file_history(&index, &args).unwrap();
        let row = serde_json::json!(page.events[0]);
        let outcome = &row["evidence"]["outcome"];
        assert_eq!(outcome["status"], expected);
        assert_eq!(outcome.get("event_ref").is_some(), expected != "unknown");
        args.cursor = page.next_cursor;
    }
    assert!(args.cursor.is_none());
}

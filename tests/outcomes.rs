//! What a call without an answer sends back: a refusal is told from a fault.

use anyhow::Context;
use forma::tools::{call, no_answer};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

#[test]
fn a_refusal_says_so_beside_the_text_the_agent_reads() {
    let here = env!("CARGO_MANIFEST_DIR");
    for (tool, args, text) in [
        ("grep", json!({ "path": here }), "pattern is missing"),
        ("grep", json!({ "path": here, "pattern": "(" }), ""),
        ("grep", json!({ "path": format!("{here}/gone"), "pattern": "a" }), "There is no file or folder"),
        ("grep", json!({ "path": here, "patern": "a" }), "grep has no argument 'patern'"),
    ] {
        let why = call(tool, args.as_object().unwrap(), &AtomicBool::new(false)).unwrap_err();
        let sent: Value = serde_json::to_value(no_answer(&why).unwrap()).unwrap();
        assert_eq!(sent["content"], json!([{ "type": "text", "text": format!("{why:#}") }]));
        assert!(format!("{why:#}").starts_with(text), "{why:#}");
        assert_eq!((&sent["isError"], &sent["_meta"]), (&json!(true), &json!({ "outcome": "refused" })));
    }
}

#[test]
fn what_broke_in_forma_is_an_error_of_the_protocol() {
    let no_git = std::io::Error::from(std::io::ErrorKind::NotFound);
    let no_git = Err::<(), _>(no_git).context("starting git").unwrap_err();
    let error = no_answer(&no_git).unwrap_err();
    assert_eq!(error.code, rmcp::model::ErrorCode::INTERNAL_ERROR);
    assert!(error.message.starts_with("starting git: "));
    assert!(no_answer(&rusqlite::Error::InvalidQuery.into()).is_err());
}

//! On-demand MCP resources:
//! - `forlite://case/summary`
//! - `forlite://case/triage/latest`
//! - `forlite://case/notes`

use std::path::Path;

use rmcp::model::Resource;
use serde_json::{json, Map, Value};

use crate::transport::{self, Client, ToolError, READ_TIMEOUT};

pub const URI_SUMMARY: &str = "forlite://case/summary";
pub const URI_TRIAGE: &str = "forlite://case/triage/latest";
pub const URI_NOTES: &str = "forlite://case/notes";

pub fn definitions() -> Vec<Resource> {
    vec![
        Resource::new(URI_SUMMARY, "case_summary")
            .with_title("Open case summary")
            .with_description("Compact case state, totals, sources and volumes (no top lists).")
            .with_mime_type("application/json"),
        Resource::new(URI_TRIAGE, "latest_triage")
            .with_title("Latest triage")
            .with_description("Summary of the last triage run: counts, top 3 per category, notes.")
            .with_mime_type("application/json"),
        Resource::new(URI_NOTES, "case_notes")
            .with_title("Analyst notes")
            .with_description("The 20 most recent analyst notes in the case.")
            .with_mime_type("application/json"),
    ]
}

pub fn known_uri(uri: &str) -> bool {
    matches!(uri, URI_SUMMARY | URI_TRIAGE | URI_NOTES)
}

pub async fn read(uri: &str, state_file: &Path) -> Result<String, ToolError> {
    let state = transport::load_state(state_file)?;
    let client = Client::from_state(&state);
    let value = match uri {
        URI_SUMMARY => {
            let st = client.get("/api/mcp/state", &[], READ_TIMEOUT).await?;
            let ov = client.get("/api/mcp/overview", &[], READ_TIMEOUT).await?;
            let mut out = Map::new();
            for key in [
                "version",
                "schema_version",
                "case_id",
                "case_title",
                "case_path",
                "indexing",
                "counts",
                "triage_at",
            ] {
                if let Some(v) = st.get(key) {
                    out.insert(key.to_string(), v.clone());
                }
            }
            if let Some(t) = ov.get("totals") {
                out.insert("totals".into(), t.clone());
            }
            if let Some(l) = ov.get("locked_volumes") {
                out.insert("locked_volumes".into(), l.clone());
            }
            if let Some(s) = st.get("sources") {
                out.insert("sources".into(), s.clone());
            }
            Value::Object(out)
        }
        URI_TRIAGE => client.get("/api/mcp/triage/latest", &[], READ_TIMEOUT).await?,
        URI_NOTES => {
            let q = vec![("kind", "note".to_string()), ("limit", "20".to_string())];
            client.get("/api/mcp/annotations", &q, READ_TIMEOUT).await?
        }
        other => {
            return Err(ToolError::not_found(format!("unknown resource `{other}`")));
        }
    };
    Ok(serde_json::to_string(&value).unwrap_or_else(|_| json!({}).to_string()))
}

pub fn summary_json_fallback() -> Value {
    json!({})
}

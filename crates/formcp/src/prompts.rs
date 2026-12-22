//! Short MCP prompts that only guide the tool order; no case data embedded.

use rmcp::model::{ContentBlock, GetPromptResult, Prompt, PromptMessage, Role};

pub const PROMPT_NAMES: &[&str] = &["triage_case", "timeline_summary", "artifact_review"];

pub fn definitions() -> Vec<Prompt> {
    vec![
        Prompt::new(
            "triage_case",
            Some("Guided workflow to triage the open case with summary-first tools."),
            None,
        ),
        Prompt::new(
            "timeline_summary",
            Some("Guided workflow to summarize case activity over time."),
            None,
        ),
        Prompt::new(
            "artifact_review",
            Some("Guided workflow to review email, web, deleted, and carved artifacts."),
            None,
        ),
    ]
}

pub fn get(name: &str) -> Option<GetPromptResult> {
    let text = match name {
        "triage_case" => {
            "Start with case_state to see counts and locked volumes. If no triage was run yet, call run_triage with quick=true. Review counts and the top items, then use triage_findings with type=flags (check confidence), suspicious, mismatch, encrypted, interesting, or deleted and paginate with cursor. For promising items, read_file (text/hex/strings) to inspect content, then record findings with add_tag and add_note. Keep arguments small and follow next_cursor only when needed."
        }
        "timeline_summary" => {
            "Call case_state first. Use timeline with from/to and deleted=false (or true for deleted files) to page through modified-time events. Pick notable paths, inspect them with read_file, and annotate important files with add_tag or add_note. Use get_overview only when a coarse histogram is enough."
        }
        "artifact_review" => {
            "Call case_state, then list_artifacts with type=email, type=web (subtype history, downloads, bookmarks, or search), type=deleted, or type=carved. Filter with q and source_id and page with cursor. Open source files with read_file and mode=email for EML/MBOX content, then record findings with add_tag and add_note."
        }
        _ => return None,
    };
    Some(
        GetPromptResult::new(vec![PromptMessage::new(
            Role::User,
            ContentBlock::text(text),
        )])
        .with_description("Forlite MCP guided workflow"),
    )
}

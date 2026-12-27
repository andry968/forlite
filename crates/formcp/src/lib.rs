//! forlite-mcp: stdio MCP bridge for the running forlite server.

pub mod audit;
pub mod install;
pub mod paths;
pub mod prompts;
pub mod resources;
pub mod tools;
pub mod transport;

use std::path::PathBuf;
use std::time::Instant;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    GetPromptRequestParams, GetPromptResponse, Implementation, InitializeResult, ListPromptsResult,
    ListResourcesResult, ListToolsResult, ReadResourceRequestParams,
    ReadResourceResponse, ReadResourceResult, ResourceContents, ServerCapabilities,
};
use rmcp::ErrorData as McpError;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::ServerHandler;
use serde_json::{Map, Value};

use crate::transport::{ToolError};

#[derive(Clone)]
pub struct ForliteMcp {
    state_file: PathBuf,
}

impl ForliteMcp {
    pub fn new(state_file: PathBuf) -> Self {
        Self { state_file }
    }

    pub fn state_file(&self) -> &PathBuf {
        &self.state_file
    }
}

fn error_result(err: &ToolError) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(
        err.error_json().to_string(),
    )])
}

impl ServerHandler for ForliteMcp {
    fn get_info(&self) -> rmcp::model::ServerConfig {
        InitializeResult::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_prompts()
                .build(),
        )
        .with_server_info(Implementation::new(
            "forlite-mcp",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "Read-mostly forensic bridge to an open forlite case. Call case_state first; paginate list results with next_cursor and keep responses small.",
        )
    }

    fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListToolsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(ListToolsResult::with_all_items(tools::definitions())))
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        tools::definitions().into_iter().find(|t| t.name == name)
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<CallToolResponse, McpError>> + Send + '_ {
        async move {
            if !tools::is_known(&request.name) {
                return Err(McpError::invalid_params(
                    format!("unknown tool `{}`", request.name),
                    None,
                ));
            }
            let args: Map<String, Value> = request.arguments.unwrap_or_default();
            let name = request.name.to_string();
            let started = Instant::now();
            let state_file = self.state_file.clone();

            let loaded = transport::load_state(&state_file);
            let state = match loaded {
                Ok(s) => s,
                Err(e) => {
                    let result = error_result(&e);
                    return Ok(CallToolResponse::Complete(result));
                }
            };

            let res = tools::execute(&name, &args, &state).await;
            let duration_ms = started.elapsed().as_millis() as u64;
            match res {
                Ok(value) => {
                    let text = value.to_string();
                    let entry = audit::audit_entry(
                        &name,
                        &args,
                        text.len(),
                        duration_ms,
                        "ok",
                        None,
                    );
                    audit::append(std::path::Path::new(&state.case_path), &entry);
                    Ok(CallToolResponse::Complete(CallToolResult::success(
                        vec![ContentBlock::text(text)],
                    )))
                }
                Err(e) => {
                    let payload = e.error_json().to_string();
                    let entry = audit::audit_entry(
                        &name,
                        &args,
                        payload.len(),
                        duration_ms,
                        "error",
                        Some(&e.code),
                    );
                    audit::append(std::path::Path::new(&state.case_path), &entry);
                    Ok(CallToolResponse::Complete(CallToolResult::error(
                        vec![ContentBlock::text(payload)],
                    )))
                }
            }
        }
    }

    fn list_resources(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListResourcesResult, McpError>> + Send + '_ {
        std::future::ready(Ok(ListResourcesResult::with_all_items(
            resources::definitions(),
        )))
    }

    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ReadResourceResponse, McpError>> + Send + '_ {
        async move {
            let uri = request.uri.clone();
            match resources::read(&uri, &self.state_file).await {
                Ok(text) => {
                    let contents =
                        ResourceContents::text(text, uri).with_mime_type("application/json");
                    Ok(ReadResourceResponse::Complete(ReadResourceResult::new(
                        vec![contents],
                    )))
                }
                Err(e) if e.code == "NOT_FOUND" => {
                    Err(ErrorData::resource_not_found(e.message, None))
                }
                Err(e) => {
                    let data = e.error_json();
                    Err(ErrorData::internal_error(e.message, Some(data)))
                }
            }
        }
    }

    fn list_prompts(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListPromptsResult, McpError>> + Send + '_ {
        std::future::ready(Ok(ListPromptsResult::with_all_items(prompts::definitions())))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<GetPromptResponse, McpError>> + Send + '_ {
        std::future::ready(match prompts::get(&request.name) {
            Some(r) => Ok(GetPromptResponse::Complete(r)),
            None => Err(McpError::invalid_params(
                format!("unknown prompt `{}`", request.name),
                None,
            )),
        })
    }
}

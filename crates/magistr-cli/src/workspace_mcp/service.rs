use std::{borrow::Cow, sync::Arc};

use magistr_workspace::{
    contracts::{ErrorKind, WorkspaceError},
    follow_up_sync::{ExternalReadInput, FollowUpSyncInput, OutsideChangesInput},
    response::ResponseAdapter,
    service::{IndexBuildTask, WorkspaceService, WorkspaceSession},
};
use rmcp::{
    ErrorData, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CustomRequest, CustomResult, ErrorCode,
        GetTaskParams, GetTaskResult, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ServerConfig,
    },
    service::{RequestContext, RoleServer},
};
use serde_json::json;

use super::{
    capability::Capability, dispatch, session_lifetime::SessionLifetime, tasks, tool_surface,
};

/// The rmcp server over one admitted workspace. Cheap by design and
/// carries one fallback identity per connection. Explicit request `_meta`
/// identities are admitted against the same workspace owner. Construct a new
/// handler for each connection; clones belong to the same connection identity.
#[derive(Clone)]
pub struct WorkspaceMcpService {
    service: Arc<WorkspaceService>,
    session: WorkspaceSession,
    // Last field: completion signals only after this handler's service reference drops.
    lifetime: Arc<SessionLifetime>,
}

impl WorkspaceMcpService {
    pub fn new(service: Arc<WorkspaceService>) -> Result<Self, WorkspaceError> {
        let session = service.new_session()?;
        Ok(Self {
            service,
            session,
            lifetime: Arc::default(),
        })
    }

    /// Completes after the final handler clone and every rmcp request task
    /// has released this connection, beyond the service loop's bounded drain.
    pub(super) fn completion(&self) -> tokio_util::sync::CancellationToken {
        self.lifetime.completion()
    }

    /// The composed workspace this server serves.
    #[must_use]
    pub fn workspace(&self) -> &Arc<WorkspaceService> {
        &self.service
    }
}

impl ServerHandler for WorkspaceMcpService {
    /// The shared capability definition; the bridge answers `initialize`
    /// from the same one while no owner is reachable.
    fn get_info(&self) -> ServerConfig {
        Capability::server_info()
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Capability::supported_protocol_versions()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        // Core tools first, plugin tools appended under their derived
        // namespaces. A broken manifest drops its plugin from the list,
        // never the list itself.
        let mut tools = tool_surface::core_tools(self.service.offers_script());
        let (plugins, _notes) = self.service.plugin_tools();
        tools.extend(plugins.into_iter().map(tool_surface::plugin_tool));
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // Run must finish its existing cancellation path to kill and reap its
        // owned process group; search likewise settles its worker cancellation.
        let joins_cleanup = matches!(request.name.as_ref(), "command" | "search");
        let response = dispatch::call(&self.service, &self.session, request, &context);
        if joins_cleanup {
            return response.await.map(Into::into);
        }
        tokio::select! {
            biased;
            _ = context.ct.cancelled() => Err(ErrorData::internal_error("workspace request cancelled before completion", None)),
            response = response => response.map(Into::into),
        }
    }

    async fn get_task(
        &self,
        request: GetTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, ErrorData> {
        let task = self
            .service
            .index_task()
            .filter(|_| request.task_id == IndexBuildTask::ID)
            .ok_or_else(|| {
                ErrorData::invalid_params("Failed to retrieve task: Task not found", None)
            })?;
        Ok(GetTaskResult::new(tasks::detailed(&task)))
    }

    /// The retained `tasks/list` and internal follow-up observation requests.
    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        match request.method.as_str() {
            "tasks/list" => {
                let tasks: Vec<_> = self
                    .service
                    .index_task()
                    .iter()
                    .map(tasks::listing)
                    .collect();
                Ok(CustomResult::new(json!({ "tasks": tasks })))
            }
            "magistr/followUpSync" => {
                let params = request.params.ok_or_else(|| {
                    ErrorData::invalid_params("Missing follow-up sync payload", None)
                })?;
                let mut input: FollowUpSyncInput = serde_json::from_value(params)
                    .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
                if input.session_id.trim().is_empty() {
                    let meta_session = ResponseAdapter::session_meta(Some(&context.meta));
                    input.session_id = if meta_session.is_empty() {
                        self.session.id().to_owned()
                    } else {
                        meta_session
                    };
                }
                let out = self
                    .service
                    .observe_follow_ups(&input)
                    .await
                    .map_err(map_custom_workspace_error)?;
                serialize_custom_result(out)
            }
            "magistr/recordExternalRead" => {
                let params = request.params.ok_or_else(|| {
                    ErrorData::invalid_params("Missing external read payload", None)
                })?;
                let input: ExternalReadInput = serde_json::from_value(params)
                    .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
                let out = self
                    .service
                    .record_external_read(&input)
                    .map_err(map_custom_workspace_error)?;
                serialize_custom_result(out)
            }
            "magistr/observeOutsideChanges" => {
                let input: OutsideChangesInput = match request.params {
                    Some(params) if !params.is_null() => serde_json::from_value(params)
                        .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?,
                    _ => OutsideChangesInput::default(),
                };
                let out = self
                    .service
                    .observe_outside_changes(&input)
                    .await
                    .map_err(map_custom_workspace_error)?;
                serialize_custom_result(out)
            }
            _ => Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                request.method,
                None,
            )),
        }
    }
}

fn map_custom_workspace_error(err: WorkspaceError) -> ErrorData {
    let data = Some(json!({ "code": err.kind.code() }));
    match err.kind {
        ErrorKind::PatternInvalid | ErrorKind::PathOutsideWorkspace => {
            ErrorData::invalid_params(err.message, data)
        }
        _ => ErrorData::internal_error(err.message, data),
    }
}

fn serialize_custom_result<T: serde::Serialize>(value: T) -> Result<CustomResult, ErrorData> {
    let value = serde_json::to_value(value)
        .map_err(|err| ErrorData::internal_error(err.to_string(), None))?;
    Ok(CustomResult::new(value))
}

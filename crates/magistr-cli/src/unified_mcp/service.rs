//! Public transport composition. Each native bridge keeps its own owner admission
//! and reconnects only on the next request, never by replaying an in-flight effect.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use color_eyre::eyre;
use magistr_workflow::mcp::AppViews;
use rmcp::{
    ErrorData, Peer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskParams, ContentBlock,
        GetTaskParams, GetTaskResult, Implementation, ListResourceTemplatesResult,
        ListResourcesResult, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
        ReadResourceRequestParams, ReadResourceResponse, RequestMetaObject, ServerConfig,
        UpdateTaskParams,
    },
    service::{RequestContext, RoleClient, RoleServer, RunningService},
};
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{
    catalog::{Catalog, Operation, Owner},
    client::{self, ForwardClient},
    composition, follow_ups,
};

#[derive(Clone)]
pub(super) struct Service {
    pub workflow: Peer<RoleClient>,
    pub workspace: Peer<RoleClient>,
    pub catalog: Arc<tokio::sync::RwLock<Catalog>>,
    pub session_id: String,
    pub follow_up_sync_lock: Arc<tokio::sync::Mutex<()>>,
    /// Where each session's follow-up observation stopped while no run is open.
    pub fallback_cursors:
        Arc<tokio::sync::Mutex<BTreeMap<String, super::follow_ups::SessionCursor>>>,
    pub(super) access: super::Access,
    pub(super) forward: ForwardClient,
    pub(super) info: ServerConfig,
}

pub(crate) struct NativeConnection {
    client: RunningService<RoleClient, ForwardClient>,
    bridge: JoinHandle<eyre::Result<()>>,
}

impl NativeConnection {
    pub(crate) async fn open_owner(root: PathBuf, owner: Owner) -> eyre::Result<Self> {
        Self::open(root, owner, ForwardClient::default(), Vec::new()).await
    }

    pub(crate) async fn open(
        root: PathBuf,
        owner: Owner,
        forward: ForwardClient,
        flags: Vec<String>,
    ) -> eyre::Result<Self> {
        let (client_transport, server_transport) = tokio::io::duplex(256 * 1024);
        let (input, output) = tokio::io::split(server_transport);
        let bridge = tokio::spawn(async move {
            match owner {
                Owner::Workflow => crate::mcp_tools::run_transport(root, input, output).await,
                Owner::Workspace => {
                    let inputs = crate::config::inputs::ProjectInputs::from_env(&root);
                    crate::workspace_mcp::run_transport(&inputs, &flags, input, output).await
                }
            }
        });
        match forward.serve(client_transport).await {
            Ok(client) => Ok(Self { client, bridge }),
            Err(error) => match bridge.await {
                Ok(Err(cause)) => Err(cause),
                Err(cause) => Err(cause.into()),
                Ok(Ok(())) => Err(error.into()),
            },
        }
    }

    pub(crate) fn peer(&self) -> &Peer<RoleClient> {
        self.client.peer()
    }

    pub(crate) async fn close(self) -> eyre::Result<()> {
        self.client.cancel().await?;
        self.bridge.await?
    }
}

/// Serve the public endpoint after recognized upgrades. Full scaffold repair is explicit.
pub async fn run_stdio_server(
    root: PathBuf,
    flags: &[String],
    access: super::Access,
) -> eyre::Result<()> {
    let root = crate::mcp_target::project_root(&root)?;
    crate::scaffold::project_upgrade::ProjectUpgrade::apply(&root)?;
    let forward = ForwardClient::default();
    let workflow =
        NativeConnection::open(root.clone(), Owner::Workflow, forward.clone(), Vec::new()).await?;
    let workspace = match NativeConnection::open(
        root.clone(),
        Owner::Workspace,
        forward.clone(),
        flags.to_vec(),
    )
    .await
    {
        Ok(connection) => connection,
        Err(error) => {
            workflow.close().await?;
            return Err(error);
        }
    };
    let result = serve(&root, &workflow, &workspace, forward, access).await;
    // Both owners must be settled even if either shutdown reports an error.
    let (workflow_closed, workspace_closed) = tokio::join!(workflow.close(), workspace.close());
    result?;
    workflow_closed?;
    workspace_closed
}

async fn serve(
    root: &Path,
    workflow: &NativeConnection,
    workspace: &NativeConnection,
    forward: ForwardClient,
    access: super::Access,
) -> eyre::Result<()> {
    let inputs = crate::config::inputs::ProjectInputs::from_env(root);
    let session_id = match inputs
        .workspace_session_id()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(named) => named.to_owned(),
        None => magistr_workspace::service::mint_session_identity("mcp")
            .map_err(|error| eyre::eyre!("{error}"))?,
    };
    let catalog = Catalog::new(
        workflow.client.list_all_tools().await?,
        workspace.client.list_all_tools().await?,
    )?;
    let native_info = workflow
        .client
        .peer_info()
        .ok_or_else(|| eyre::eyre!("Workflow connection did not initialize"))?;
    let mut info = ServerConfig::new(native_info.capabilities.clone());
    info.protocol_version = ProtocolVersion::V_2025_06_18;
    info.server_info = Implementation::new("magistr", env!("CARGO_PKG_VERSION"));
    info.instructions = Some("Use context to resume work and search/read/edit/write for source. Use discover to find advanced workflow and workspace operations and their schemas; execute composes them with magistr.call(name,args). Every operation uses native authorization. Failed compositions stop and report completed effects; inspect receipts before continuing.".into());
    let handler = Service {
        workflow: workflow.client.peer().clone(),
        workspace: workspace.client.peer().clone(),
        catalog: Arc::new(tokio::sync::RwLock::new(catalog)),
        session_id,
        follow_up_sync_lock: Arc::new(tokio::sync::Mutex::new(())),
        fallback_cursors: Arc::default(),
        access,
        forward,
        info,
    };
    let (input, output) = crate::mcp_bridge::stdio()?;
    let transport = crate::mcp_tools::protocol_cap::ProtocolCap::new(
        &handler,
        rmcp::transport::IntoTransport::<RoleServer, std::io::Error, _>::into_transport((
            input, output,
        )),
    );
    match handler.serve(transport).await {
        Ok(running) => {
            running.waiting().await?;
            Ok(())
        }
        Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

impl Service {
    async fn refresh_catalog(&self) -> Result<(), ErrorData> {
        let workflow = self
            .workflow
            .list_all_tools()
            .await
            .map_err(client::error)?;
        let workspace = self
            .workspace
            .list_all_tools()
            .await
            .map_err(client::error)?;
        *self.catalog.write().await = Catalog::new(workflow, workspace)?;
        Ok(())
    }
    pub(super) async fn invoke_with_delivery(
        &self,
        name: &str,
        args: Value,
        context: &RequestContext<RoleServer>,
        tracker: &mut follow_ups::DeliveryTracker,
    ) -> Result<CallToolResult, ErrorData> {
        if !self.access.permits(name, &args) {
            return Err(ErrorData::invalid_params(
                format!(
                    "Operation {name} is not allowed in this {:?} connection",
                    self.access
                ),
                None,
            ));
        }
        let operation = self.catalog.read().await.operation(name)?.clone();
        follow_ups::call_with_sync(self, &operation, args, context, tracker).await
    }

    pub(super) fn forwarded_meta(&self, context: &RequestContext<RoleServer>) -> RequestMetaObject {
        let mut forwarded_meta = context.meta.clone();
        if forwarded_meta.client_capabilities().is_none()
            && let Some(caps) = context.client_capabilities()
        {
            forwarded_meta.set_client_capabilities(caps);
        }
        if !forwarded_meta.contains_key("magistr/sessionId") {
            forwarded_meta.insert(
                "magistr/sessionId".to_owned(),
                Value::String(self.session_id.clone()),
            );
        }
        forwarded_meta
    }

    pub(super) async fn call_native(
        &self,
        operation: &Operation,
        args: Value,
        forwarded_meta: RequestMetaObject,
        cancel: CancellationToken,
    ) -> Result<CallToolResult, ErrorData> {
        let peer = match operation.owner {
            Owner::Workflow => &self.workflow,
            Owner::Workspace => &self.workspace,
        };
        client::call(peer, &operation.native_name, args, forwarded_meta, cancel).await
    }
}

pub(super) fn response(value: Value, failed: bool) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(value.to_string())]);
    result.structured_content = Some(value);
    result.is_error = Some(failed);
    result
}

impl ServerHandler for Service {
    fn get_info(&self) -> ServerConfig {
        self.info.clone()
    }
    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        std::borrow::Cow::Borrowed(&[
            ProtocolVersion::V_2024_11_05,
            ProtocolVersion::V_2025_03_26,
            ProtocolVersion::V_2025_06_18,
        ])
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let supports_apps = AppViews::request_supports_mcp_apps(&context);
        let _ = self.forward.outer.set(context.peer);
        self.refresh_catalog().await?;
        let mut tools = {
            let catalog = self.catalog.read().await;
            let mut tools = catalog.direct_tools();
            if supports_apps {
                AppViews::append_app_entrypoint_tools(&mut tools, |name| {
                    catalog.operation(name).ok().map(|op| op.tool.clone())
                });
            }
            tools
        };
        if supports_apps {
            AppViews::decorate_tools(&mut tools);
        }
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let _ = self.forward.outer.set(context.peer.clone());
        let args = Value::Object(request.arguments.unwrap_or_default());
        let mut tracker = follow_ups::DeliveryTracker::default();
        let mut result = match request.name.as_ref() {
            "discover" => {
                self.refresh_catalog().await?;
                response(self.catalog.read().await.discover(&args)?, false)
            }
            "execute" => composition::execute(self, &args, &context, &mut tracker).await?,
            name => {
                let allow_app_entrypoint = AppViews::request_supports_mcp_apps(&context)
                    && AppViews::is_app_entrypoint_tool(name);
                let direct = self.catalog.read().await.operation(name)?.direct;
                if !direct && !allow_app_entrypoint {
                    return Err(ErrorData::invalid_params(
                        "Use execute to call discovered operations.",
                        None,
                    ));
                }
                self.invoke_with_delivery(name, args, &context, &mut tracker)
                    .await?
            }
        };
        follow_ups::finalize_reply(self, &context, &tracker, &mut result).await;
        Ok(result.into())
    }
    async fn list_resources(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let mut result = self
            .workflow
            .list_resources(request)
            .await
            .map_err(client::error)?;
        if AppViews::request_supports_mcp_apps(&context) {
            result.resources.extend(AppViews::list_ui_resources());
        }
        Ok(result)
    }
    async fn list_resource_templates(
        &self,
        request: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        self.workflow
            .list_resource_templates(request)
            .await
            .map_err(client::error)
    }
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if AppViews::is_ui_uri(&request.uri) {
            if AppViews::request_supports_mcp_apps(&context)
                && let Some(result) = AppViews::read_ui_resource(&request.uri)
            {
                return Ok(result.into());
            }
            return Err(ErrorData::resource_not_found(
                format!("unknown resource '{}'", request.uri),
                None,
            ));
        }
        self.workflow
            .read_resource(request)
            .await
            .map(Into::into)
            .map_err(client::error)
    }
    async fn get_task(
        &self,
        request: GetTaskParams,
        _: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, ErrorData> {
        let peer = if request.task_id == "index/build" {
            &self.workspace
        } else {
            &self.workflow
        };
        peer.get_task(request).await.map_err(client::error)
    }
    async fn on_custom_request(
        &self,
        request: rmcp::model::CustomRequest,
        _: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CustomResult, ErrorData> {
        if request.method != "tasks/list" {
            return Err(ErrorData::new(
                rmcp::model::ErrorCode::METHOD_NOT_FOUND,
                request.method,
                None,
            ));
        }
        match self
            .workspace
            .send_request(rmcp::model::ClientRequest::CustomRequest(request))
            .await
            .map_err(client::error)?
        {
            rmcp::model::ServerResult::CustomResult(result) => Ok(result),
            _ => Err(ErrorData::internal_error(
                "Unexpected workspace task listing",
                None,
            )),
        }
    }
    async fn update_task(
        &self,
        request: UpdateTaskParams,
        _: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        if self.access != super::Access::Full {
            return Err(ErrorData::invalid_params(
                "This connection cannot change task state",
                None,
            ));
        }
        self.workflow
            .update_task(request)
            .await
            .map_err(client::error)
    }
    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        _: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        if self.access != super::Access::Full {
            return Err(ErrorData::invalid_params(
                "This connection cannot change task state",
                None,
            ));
        }
        self.workflow
            .cancel_task(request)
            .await
            .map_err(client::error)
    }
}

#[cfg(test)]
#[path = "service.tests.rs"]
mod tests;

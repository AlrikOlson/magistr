//! Interactive MCP Apps views served conditionally to capable clients.
//!
//! Clients that declare the `io.modelcontextprotocol/ui` extension receive
//! `ui://` view resources and tool `_meta` links to them; every other client
//! sees the plain text surface unchanged.

use rmcp::{
    RoleServer,
    model::{ClientCapabilities, MetaObject, ReadResourceResult, Resource, ResourceContents, Tool},
    service::RequestContext,
};

/// Owns capability detection, tool metadata decoration, and `ui://` HTML view
/// resources for MCP Apps hosts.
pub struct AppViews;

impl AppViews {
    /// MCP Apps extension identifier declared in client capabilities.
    pub const EXTENSION_ID: &str = "io.modelcontextprotocol/ui";
    /// MIME type for MCP App HTML resources.
    pub const MIME_TYPE: &str = "text/html;profile=mcp-app";
    /// Antigravity host UI metadata key on decorated tools.
    pub const ANTIGRAVITY_META_KEY: &str = "com.google.antigravity/ui";
    /// Maximum allowed byte size for an embedded HTML view.
    pub const MAX_HTML_BYTES: usize = 10 * 1024 * 1024;
    /// Resource URI for the primary Magistr overview view.
    pub const OVERVIEW_URI: &str = "ui://magistr/overview.html";

    /// Returns `true` when client capabilities advertise MCP Apps support.
    #[must_use]
    pub fn supports_mcp_apps(capabilities: Option<&ClientCapabilities>) -> bool {
        capabilities
            .and_then(|caps| caps.extensions.as_ref())
            .is_some_and(|extensions| extensions.contains_key(Self::EXTENSION_ID))
    }

    /// Returns `true` when the requesting session supports MCP Apps.
    #[must_use]
    pub fn request_supports_mcp_apps(context: &RequestContext<RoleServer>) -> bool {
        Self::supports_mcp_apps(context.client_capabilities().as_ref())
    }

    /// Returns `true` for `ui://` resource URIs owned by [`AppViews`].
    #[must_use]
    pub fn is_ui_uri(uri: &str) -> bool {
        uri.starts_with("ui://")
    }

    /// Attach MCP App view metadata to `context` and `magistr_context` tools,
    /// leaving all other tools untouched.
    pub fn decorate_tools(tools: &mut [Tool]) {
        for tool in tools {
            if matches!(tool.name.as_ref(), "context" | "magistr_context") {
                let meta = tool.meta.get_or_insert_with(MetaObject::new);
                merge_meta_object(
                    meta,
                    "ui",
                    serde_json::json!({ "resourceUri": Self::OVERVIEW_URI }),
                );
                merge_meta_object(
                    meta,
                    Self::ANTIGRAVITY_META_KEY,
                    serde_json::json!({
                        "entrypoints": [{ "type": "aux_pane", "title": "Magistr" }]
                    }),
                );
            }
        }
    }

    /// List the MCP App UI resources served to capable clients.
    #[must_use]
    pub fn list_ui_resources() -> Vec<Resource> {
        vec![
            Resource::new(Self::OVERVIEW_URI, "Magistr Overview")
                .with_description("Current project context, active step, and checks.")
                .with_mime_type(Self::MIME_TYPE)
                .with_meta(ui_resource_meta()),
        ]
    }

    /// Read a registered `ui://` resource if `uri` matches a known view.
    #[must_use]
    pub fn read_ui_resource(uri: &str) -> Option<ReadResourceResult> {
        Self::registered_html()
            .iter()
            .find(|(registered_uri, _)| *registered_uri == uri)
            .map(|(_, html)| {
                ReadResourceResult::new(vec![ResourceContents::TextResourceContents {
                    uri: uri.into(),
                    mime_type: Some(Self::MIME_TYPE.into()),
                    text: (*html).into(),
                    meta: Some(ui_resource_meta()),
                }])
            })
    }

    /// Static `(uri, html)` pairs for every embedded MCP App view.
    #[must_use]
    pub fn registered_html() -> &'static [(&'static str, &'static str)] {
        &[(Self::OVERVIEW_URI, include_str!("views/overview.html"))]
    }
}

fn ui_resource_meta() -> MetaObject {
    let mut meta = MetaObject::new();
    meta.insert(
        "ui".to_string(),
        serde_json::json!({ "prefersBorder": false }),
    );
    meta
}

fn merge_meta_object(meta: &mut MetaObject, key: &str, entries: serde_json::Value) {
    if let Some(serde_json::Value::Object(existing)) = meta.get_mut(key)
        && let serde_json::Value::Object(new_entries) = entries
    {
        for (entry_key, entry_value) in new_entries {
            existing.insert(entry_key, entry_value);
        }
        return;
    }
    meta.insert(key.to_string(), entries);
}

#[cfg(test)]
#[path = "app_views.tests.rs"]
mod tests;

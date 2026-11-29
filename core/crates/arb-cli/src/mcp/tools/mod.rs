use super::{Failure, McpServer, ToolOutput};
use serde_json::{Map, Value};
pub(in crate::mcp) mod capture;
mod export;
pub(in crate::mcp) mod inspect;
mod library;
pub(in crate::mcp) mod save;
impl McpServer {
    /// The ten non-interfering tools. Recording control, device selection, settings, bundle
    /// deletion and save-job recovery stay with the human surfaces (see [`super::boundary`]).
    pub(in crate::mcp) fn dispatch_tool(
        &mut self,
        name: &str,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        match name {
            "arb_status" => self.tool_status(args),
            "arb_save_and_inspect" => self.save_and_inspect(args),
            "arb_save" => self.tool_save(save::save_method(args), args),
            "arb_screenshot" => self.tool_screenshot(args),
            "arb_list_bundles" => self.list_bundles(args),
            "arb_timeline_overview" => self.tool_timeline_overview(args),
            "arb_query_logs" => self.tool_query_logs(args),
            "arb_inspect_frames" => self.tool_inspect_frames(args),
            "arb_export_trim" => self.tool_export_trim(args),
            "arb_export_frame_png" => self.tool_export_frame_png(args),
            other => Err(Failure::invalid(format!("unknown tool `{other}`"))),
        }
    }
}

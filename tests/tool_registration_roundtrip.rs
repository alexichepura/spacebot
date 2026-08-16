//! Regression tests for the per-turn channel tool registration leak.
//!
//! Rig's `ToolServer` keeps two structures: a `HashMap` keyed by tool name
//! (which deduplicates) and a `Vec<String> static_tool_names` that is appended
//! on every `add_tool` and only cleaned by `remove_tool` (which retains every
//! name except the removed one). The tool definitions sent to a provider are
//! derived from that vec, so any tool registered per turn but missing from the
//! matching remove function accumulates a duplicate definition on every turn.
//!
//! Providers reject that with `400 Tool names must be unique`, which surfaced
//! as: the first message in a channel works, every later one fails until the
//! process restarts.
//!
//! These tests pin the contract: every name the per-turn add functions can
//! register must be cleared by the matching remove function. A tool that
//! registers per-turn but skips its removal will fail here.

use rig::completion::ToolDefinition;
use rig::tool::server::ToolServer;
use rig::tool::{Tool as _, ToolDyn};
use std::future::Future;
use std::pin::Pin;

/// A probe tool whose only identity is its name, so a test can register a name
/// without needing the real tool's dependencies.
#[derive(Clone)]
struct NamedProbe(&'static str);

impl ToolDyn for NamedProbe {
    fn name(&self) -> String {
        self.0.to_string()
    }

    fn definition<'a>(
        &'a self,
        _prompt: String,
    ) -> Pin<Box<dyn Future<Output = ToolDefinition> + Send + 'a>> {
        Box::pin(async move {
            ToolDefinition {
                name: self.0.to_string(),
                description: "probe tool".to_string(),
                parameters: serde_json::json!({}),
            }
        })
    }

    fn call<'a>(
        &'a self,
        _args: String,
    ) -> Pin<Box<dyn Future<Output = Result<String, rig::tool::ToolError>> + Send + 'a>> {
        Box::pin(async move { Ok("ok".into()) })
    }
}

fn tool_names(defs: &[ToolDefinition]) -> Vec<String> {
    defs.iter()
        .map(|definition| definition.name.clone())
        .collect()
}

/// Reproduces the reported bug: `set_home_channel` is registered on every
/// authority user turn but was missing from `remove_channel_tools`, so a
/// second turn produced a duplicate definition. After the fix, removal clears
/// it and a re-registered turn stays unique.
#[tokio::test]
async fn remove_channel_tools_clears_set_home_channel() {
    use spacebot::tools::SetHomeChannelTool;

    let server = ToolServer::new().run();

    // Turn 1: registered on an authority user turn.
    server
        .add_tool(NamedProbe(SetHomeChannelTool::NAME))
        .await
        .unwrap();

    // Turn 2: registered again because turn 1's registration was never
    // removed. Rig accumulates the name, so the request would carry two
    // identical definitions — the exact shape the provider rejected.
    server
        .add_tool(NamedProbe(SetHomeChannelTool::NAME))
        .await
        .unwrap();
    assert_eq!(
        tool_names(&server.get_tool_defs(None).await.unwrap()),
        vec![SetHomeChannelTool::NAME, SetHomeChannelTool::NAME],
        "rig accumulates duplicate names across add_tool calls"
    );

    // The end-of-turn cleanup must remove the tool despite the duplicate.
    spacebot::tools::remove_channel_tools(&server, false)
        .await
        .unwrap();

    let remaining = tool_names(&server.get_tool_defs(None).await.unwrap());
    assert!(
        !remaining.contains(&SetHomeChannelTool::NAME.to_string()),
        "remove_channel_tools must remove set_home_channel; remaining: {remaining:?}"
    );
}

/// Direct delegation mode has the same shape: `spacebot_docs` is registered
/// per turn by `add_direct_mode_tools` and must be cleared by
/// `remove_direct_mode_tools`.
#[tokio::test]
async fn remove_direct_mode_tools_clears_spacebot_docs() {
    use spacebot::tools::SpacebotDocsTool;

    let server = ToolServer::new().run();
    server
        .add_tool(NamedProbe(SpacebotDocsTool::NAME))
        .await
        .unwrap();
    server
        .add_tool(NamedProbe(SpacebotDocsTool::NAME))
        .await
        .unwrap();

    spacebot::tools::remove_direct_mode_tools(&server, false)
        .await
        .unwrap();

    let remaining = tool_names(&server.get_tool_defs(None).await.unwrap());
    assert!(
        !remaining.contains(&SpacebotDocsTool::NAME.to_string()),
        "remove_direct_mode_tools must remove spacebot_docs; remaining: {remaining:?}"
    );
}

/// Every name `add_channel_tools` can register must be cleared by
/// `remove_channel_tools`. This is the umbrella guard against the leak class
/// reappearing for any other channel tool.
#[tokio::test]
async fn channel_tool_registrations_all_removed() {
    use spacebot::tools::{
        AskTool, AttachmentRecallTool, AutonomyCompleteTool, BranchTool, CancelTool, ChronicleTool,
        CronTool, GoalListTool, InstallSkillTool, ProjectManageTool, ReactTool, ReplyTool,
        RestartTool, RouteTool, SendAgentMessageTool, SendFileTool, SendMessageTool,
        SetHomeChannelTool, SetOutcomeTool, SkillsSearchTool, SkipTool, SpawnWorkerTool,
    };

    let names: &[&str] = &[
        ReplyTool::NAME,
        AskTool::NAME,
        SetHomeChannelTool::NAME,
        BranchTool::NAME,
        SpawnWorkerTool::NAME,
        RouteTool::NAME,
        SendMessageTool::NAME,
        SendFileTool::NAME,
        ProjectManageTool::NAME,
        GoalListTool::NAME,
        AttachmentRecallTool::NAME,
        SkillsSearchTool::NAME,
        InstallSkillTool::NAME,
        RestartTool::NAME,
        CancelTool::NAME,
        SkipTool::NAME,
        ReactTool::NAME,
        CronTool::NAME,
        SendAgentMessageTool::NAME,
        SetOutcomeTool::NAME,
        AutonomyCompleteTool::NAME,
        ChronicleTool::NAME,
    ];

    let server = ToolServer::new().run();
    for name in names {
        // Register twice: one registration from this turn, one leaked from the
        // previous turn. Removal must clear both.
        server.add_tool(NamedProbe(name)).await.unwrap();
        server.add_tool(NamedProbe(name)).await.unwrap();
    }

    spacebot::tools::remove_channel_tools(&server, true)
        .await
        .unwrap();

    let remaining = tool_names(&server.get_tool_defs(None).await.unwrap());
    assert!(
        remaining.is_empty(),
        "remove_channel_tools left tools registered: {remaining:?}"
    );
}

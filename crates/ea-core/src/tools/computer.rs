use super::*;
use ea_computer::{Intent, Status};
pub type ComputerFn = Arc<
    dyn Fn(String, Intent, ApprovalWaiterFn) -> futures::future::BoxFuture<'static, Value>
        + Send
        + Sync,
>;
pub fn safe_calls(calls: &[ToolCallSpec]) -> Vec<ToolCallSpec> {
    let mut copy = calls.to_vec();
    for call in &mut copy {
        if crate::context::requires_explicit_capability(&call.name) {
            call.arguments = "{}".into()
        }
    }
    copy
}
pub async fn execute(env: &ToolExecEnv, call: &ToolCallSpec) -> Value {
    let deny = json!({"status":Status::Denied});
    let (Ok(action), Some(handler), Some(run)) = (
        serde_json::from_str::<Intent>(&call.arguments),
        env.computer.as_ref(),
        ea_llm::Run::current(),
    ) else {
        return deny;
    };
    if action.validate(&call.name).is_err()
        || env.mode != AgentMode::Execute
        || !env
            .allowed_tool_names
            .as_ref()
            .is_some_and(|set| set.contains(&call.name))
        || env.pending_input_check.as_ref().is_some_and(|f| f())
        || env.cancel.is_cancelled()
    {
        return deny;
    }
    (env.emit)(EventMsg::ToolCallStarted {
        call_id: call.id.clone(),
        tool_name: call.name.clone(),
        args_summary: "{}".into(),
        is_mutating: action.op != "inspect" && action.op != "read",
        speaker: env.default_speaker.clone(),
    });
    tokio::select! {biased;
    _=env.cancel.cancelled()=>json!({"status":Status::Interrupted}),
    result=handler(run.context.run_id.to_string(),action,env.request_approval.clone())=>result}
}

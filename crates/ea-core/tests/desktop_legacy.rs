use ea_core::context::*;
#[test]
fn legacy_projection_is_byte_stable() {
    for mode in ["plan", "execute"] {
        let meta: ea_protocol::SessionMeta = serde_json::from_value(serde_json::json!({
            "session_id":"old","title":"legacy","cwd":"/tmp","mode":mode,
            "security":"full_auto","provider":ea_protocol::ProviderConfig::default(),
            "created_at_ms":1,"updated_at_ms":1,"last_seq":0
        }))
        .unwrap();
        let tools = select_tool_definitions(meta.pinned_tool_ids.as_deref());
        let prompt = system_prompt_for_tools(&tools, "legacy_full");
        assert!(!tools.iter().any(|t| matches!(
            t.name.as_str(),
            "browser_task" | "computer_act" | "computer_observe"
        )));
        assert_eq!(
            compute_tool_schema_hash("fixture", "legacy_full", &tools, &prompt),
            "a34e8bfa857edb309b0ffe23f96c21f86a446527218deef1c5a64659fc735b3b"
        );
        assert!(select_tool_definitions(Some(&[])).is_empty());
    }
}

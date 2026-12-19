mod reliability_support;
use reliability_support::*;

#[tokio::test]
async fn eighty_files_three_segments_one_turn() {
    let (end, requests) = run_series("Review files", 5, 1, 4, |n, _| {
        if n == 80 {
            frame(json!({"content":"all reviewed"}), Some("stop"), true)
        } else {
            next_file(n, true).replace("\"completion_tokens\":10", "\"completion_tokens\":1500")
        }
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(requests.len(), 81);
    for (i, request) in requests[1..].iter().enumerate() {
        let last = request["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "tool");
        assert!(last.to_string().contains(&format!("item{i} vvvvv")));
    }
}

#[tokio::test]
async fn no_progress_is_bounded() {
    let (end, calls) = probe("inspect", 1, |n, _| read(n, true)).await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error=="no_progress"));
    assert_eq!(calls.len(), 4);
    assert!(calls[3].to_string().contains("Change strategy"));
}
#[tokio::test]
async fn tool_failure_cannot_be_declared_done() {
    let (end, _) = probe("inspect", 1, |n, _| {
        if n == 0 {
            read(n, true).replace("status.txt", "missing.txt")
        } else {
            frame(json!({"content":"done"}), Some("stop"), true)
        }
    })
    .await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error=="tool_verification_failed"));
}
#[tokio::test]
async fn truncated_draft_continues_once() {
    let (end, calls) = probe("report", 1, |n, _| {
        if n == 0 {
            frame(json!({"content":"start"}), Some("length"), true)
        } else {
            frame(json!({"content":"end"}), Some("stop"), true)
        }
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(calls.len(), 2);
    assert!(calls[1].to_string().contains("incomplete draft"));
}

#[tokio::test]
async fn malformed_action_never_executes() {
    for args in ["", "{", "[]"] {
        let (end,calls)=probe("inspect",1,move|_,_|frame(json!({"tool_calls":[{"index":0,"id":"half","type":"function","function":{"name":"read_file","arguments":args}}]}),Some("tool_calls"),true)).await;
        assert!(matches!(end,TurnEndStatus::Failed{error} if error.contains("invalid_generation")));
        assert_eq!(calls.len(), 1);
    }
}

#[tokio::test]
async fn reasoning_exhaustion_after_tool_recovers_without_replaying_actions() {
    let (end, requests) = probe("美化一下这个ppt", 8, |n, _| match n {
        0 => read(0, true),
        1 => frame(
            json!({"reasoning_content":"private analysis".repeat(800)}),
            Some("length"),
            true,
        ),
        2 => next_file(0, true),
        _ => frame(json!({"content":"done"}), Some("stop"), true),
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(requests.len(), 4);
    let retry = requests[2].to_string();
    assert!(retry.contains("美化一下这个ppt") && retry.contains("next small concrete step"));
    assert!(!retry.contains("private analysis"));
    assert_eq!(requests[2]["max_tokens"], 4096);
    assert!(!requests[3].to_string().contains("next small concrete step"));
}

#[tokio::test]
async fn truncated_tool_arguments_are_regenerated_not_dispatched() {
    let (end, calls) = probe("inspect", 1, |n, _| match n {
        0 => frame(json!({"tool_calls":[{"index":0,"id":"not_sent","function":{"name":"read_file","arguments":"{\"path\":\"missing"}}]}),Some("length"),true),
        1 => read(1, true),
        _ => frame(json!({"content":"done"}), Some("stop"), true),
    }).await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(calls.len(), 3);
    assert!(calls[1].to_string().contains("NOT executed"));
    assert!(!calls[1].to_string().contains("not_sent"));
}

#[tokio::test]
async fn repeated_reasoning_exhaustion_has_one_terminal_failure() {
    let (end, calls) = probe("report", 1, |_, _| {
        frame(json!({"reasoning_content":"plan"}), Some("length"), true)
    })
    .await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error.contains("output_truncated")));
    assert_eq!(calls.len(), 3);
}

#[tokio::test]
async fn incomplete_stream_continues_without_persisting_retry_instructions() {
    let (end, calls) = series("report", 1, 2, |n, _| match n {
        0 => "data: {\"choices\":[{\"delta\":{\"content\":\"the first paragraph\"}}]}\n\n".into(),
        1 => frame(
            json!({"content":"first paragraph and second"}),
            Some("stop"),
            true,
        ),
        _ => frame(json!({"content":"ok"}), Some("stop"), true),
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(calls.len(), 3);
    assert!(
        calls[2]
            .to_string()
            .contains("the first paragraph and second")
    );
    assert!(!calls[2].to_string().contains("incomplete draft"));
}

#[tokio::test]
async fn provider_rejection_does_not_commit_partial_text_or_retry() {
    let (end, calls) = probe("report", 1, |_, _| {
        "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: {\"error\":{\"message\":\"rejected\"}}\n\ndata: [DONE]\n\n".into()
    }).await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error.contains("provider_stream_error")));
    assert_eq!(calls.len(), 1);
}

#[tokio::test]
async fn empty_response_retries_once() {
    let (end, calls) = probe("report", 1, |_, _| frame(json!({}), Some("stop"), true)).await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error.contains("empty_response")));
    assert_eq!(calls.len(), 2);
}

#[tokio::test]
async fn reasoning_only_stop_recovers_without_a_false_length_diagnosis() {
    let (end, calls) = probe("report", 1, |_, _| {
        frame(json!({"reasoning_content":"plan"}), Some("stop"), true)
    })
    .await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error.contains("empty_response")));
    assert_eq!(calls.len(), 2);
}

#[tokio::test]
async fn configured_task_output_cannot_exceed_the_model_cap() {
    let (end, calls) = with_policy(
        "report",
        1,
        1,
        ea_protocol::InferenceConfig {
            task_context_tokens: 65536,
            task_output_tokens: 16384,
            ..Default::default()
        },
        |_, _| frame(json!({"content":"done"}), Some("stop"), true),
    )
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(calls[0]["max_tokens"], 8192);
}

#[tokio::test]
async fn default_segment_survives_thirty_two_steps_and_exhausted_summaries() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let step = AtomicUsize::new(0);
    let (end, requests) = probe("preserve-deck-goal", 8000, move |_, body| {
        if body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Summarize the ongoing")
        {
            return frame(json!({"content":""}), Some("stop"), true);
        }
        let n = step.fetch_add(1, Ordering::Relaxed);
        let tool = |name: &str, args: Value| {
            frame(
                json!({"tool_calls":[{"index":0,"id":format!("tool{n}"),"type":"function",
                    "function":{"name":name,"arguments":args.to_string()}}]}),
                Some("tool_calls"), true,
            )
        };
        match n {
            0..=35 => next_file(n, true),
            36 => tool("office_edit", json!({
                "operation":"ppt_compose_from_template",
                "template_id":"slate_executive",
                "output_path":"reports/review.pptx",
                "slides":[{"layout":"cover","title":"Continuity check"},{"layout":"closing","title":"Verified"}]
            })),
            37 => tool("office_inspect", json!({"path":"reports/review.pptx","slide_number":1})),
            38 => tool("deliver_file", json!({"path":"reports/review.pptx"})),
            _ => frame(json!({"content":"verified"}), Some("stop"), true),
        }
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    let main: Vec<_> = requests
        .iter()
        .filter(|r| r.get("tools").is_some())
        .collect();
    assert_eq!(main.len(), 40);
    assert_eq!(requests.len() - main.len(), 8);
    assert!(main[36].to_string().contains("item35 vvv"));
    let last = main.last().unwrap().to_string();
    assert!(last.contains("preserve-deck-goal"));
    assert!(last.contains("Remaining in this segment"));
    assert!(last.contains("attachment_id") && last.contains("review.pptx"));
}

#[tokio::test]
async fn alternating_observations_stop_and_prompt_a_change_of_strategy() {
    let (end, requests) = probe("inspect", 5, |n, _| next_file(n % 2, true)).await;
    assert!(matches!(end,TurnEndStatus::Failed{error} if error=="no_progress"));
    assert_eq!(requests.len(), 10);
    assert!(requests[6].to_string().contains("Change strategy"));
}

#[tokio::test]
async fn failed_patch_requires_correction_then_the_task_can_finish() {
    for repair in [false, true] {
        let (end, _) = probe("write a short report", 1, move |n, _| {
            if n == 0 || (n == 1 && repair) {
                let patch = if n == 0 {"broken"} else {"*** Begin Patch\n*** Add File: done.txt\n+ready\n*** End Patch"};
                frame(json!({"tool_calls":[{"index":0,"id":format!("patch{n}"),"type":"function","function":{
                    "name":"apply_patch","arguments":json!({"patch":patch}).to_string()
                }}]}),Some("tool_calls"),true)
            } else {
                frame(json!({"content":"done"}),Some("stop"),true)
            }
        }).await;
        if repair {
            assert_eq!(end, TurnEndStatus::Completed);
        } else {
            assert!(
                matches!(end,TurnEndStatus::Failed{error} if error=="tool_verification_failed")
            );
        }
    }
}

#[tokio::test]
async fn final_segment_warns_before_the_cap_and_guidance_is_not_persisted() {
    let (end, calls) = series("audit items", 1, 2, |n, _| {
        if n < 53 {
            next_file(n, true)
        } else {
            frame(json!({"content":"done"}), Some("stop"), true)
        }
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(calls.len(), 55);
    assert!(calls[53].to_string().contains("11 calls"));
    assert!(!calls[54].to_string().contains("Remaining in this segment"));
}

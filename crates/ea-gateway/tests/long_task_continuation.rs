mod reliability_support;
use reliability_support::*;

#[tokio::test]
async fn eighty_files_three_segments_one_turn() {
    let (end, requests) = run_series("Review files", 5, 1, 4, |n, _| {
        if n == 80 {
            frame(json!({"content":"all reviewed"}), Some("stop"), true)
        } else {
            next_file(n, true).replace("\"completion_tokens\":10", "\"completion_tokens\":1000")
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

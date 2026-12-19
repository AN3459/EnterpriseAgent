mod reliability_support;
use reliability_support::*;
#[tokio::test]
async fn eof_is_not_completion() {
    let (end, requests) = probe("report", 1, |_, _| {
        "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n".into()
    })
    .await;
    assert!(matches!(end, TurnEndStatus::Failed { .. }), "{end:?}");
    assert_eq!(requests.len(), 2, "one bounded attempt to finish the interrupted text");
}
#[tokio::test]
async fn length_is_not_completion() {
    let (end, requests) = probe("report", 1, |_, _| {
        frame(json!({"content":"partial"}), Some("length"), true)
    })
    .await;
    assert!(matches!(end, TurnEndStatus::Failed { .. }), "{end:?}");
    assert!((1..=3).contains(&requests.len()));
}
#[tokio::test]
async fn budget_boundaries() {
    for usage in [false, true] {
        let (end, requests) = probe("read status", 5, move |n, _| next_file(n, usage)).await;
        assert!(
            matches!(end,TurnEndStatus::Failed{ref error} if error.contains("budget_exceeded: calls")),
            "{end:?} {}",
            requests.len()
        );
        assert_eq!(requests.len(), 64);
        assert!(requests.last().unwrap().to_string().contains("Remaining in this segment"));
    }
}
#[tokio::test]
async fn context_boundary() {
    for (text, size) in [("x".repeat(120000), 0), ("read status".into(), 110000)] {
        let (end, requests) = probe(&text, size, move |n, _| {
            if size > 0 && n == 0 {
                read(n, true)
            } else {
                frame(json!({"content":"complete"}), Some("stop"), true)
            }
        })
        .await;
        assert_eq!(end, TurnEndStatus::Completed);
        let last = requests.last().unwrap().to_string();
        assert!(last.contains("context://"));
        if size > 0 {
            assert!(last.contains("partial tool output"));
            assert_eq!(requests.len(), 2);
        } else {
            let parts = requests[..requests.len() - 1]
                .iter()
                .map(|v| v["messages"][1]["content"].as_str().unwrap())
                .collect::<String>();
            assert_eq!(parts, text);
        }
    }
}

#[tokio::test]
async fn disable_automatic_compaction_preserves_hard_window() {
    let old: ea_protocol::InferenceConfig = serde_json::from_str("{}").unwrap();
    assert!(old.automatic_compaction && old.conversation_memory_writes);
    assert_eq!(old.max_task_segments, 1);
    let (end, requests) = with_policy("read status", 8000, 1, ea_protocol::InferenceConfig {
        automatic_compaction: false,
        ..old
    }, |n, _| next_file(n, true)).await;
    assert!(matches!(end, TurnEndStatus::Failed {ref error} if error.contains("context")), "{end:?}");
    assert!(!requests.is_empty() && requests.len() < 28);
    assert!(requests.iter().all(|r| !r["messages"][0]["content"].to_string()
        .contains("Summarize the ongoing")));
}

#[tokio::test]
async fn summary_endpoint_matrix() {
    for summary in ["brief".to_owned(), String::new(), "x".repeat(8000)] {
        let empty = summary.is_empty();
        let (end, requests) = probe("read status", 8000, move |n, body| {
            if body["messages"][0]["content"]
                .as_str()
                .unwrap_or("")
                .contains("Summarize the ongoing")
            {
                frame(json!({"content":summary}), Some("stop"), true)
            } else if n >= 12 {
                frame(json!({"content":"complete"}), Some("stop"), true)
            } else {
                next_file(n, true)
            }
        })
        .await;
        let summaries = requests
            .iter()
            .filter(|b| {
                b["messages"][0]["content"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Summarize the ongoing")
            })
            .count();
        assert!(summaries > 0 && summaries <= 8, "{end:?}, {summaries}");
        assert_eq!(end, TurnEndStatus::Completed);
        if empty {
            assert!(
                requests
                    .last()
                    .unwrap()
                    .to_string()
                    .contains("local fallback")
            );
        }
    }
}

#[tokio::test]
async fn hundred_turns_in_one_session() {
    let (end, requests) = series(&"测试日本語".repeat(32), 0, 100, |_, _| {
        frame(json!({"content":"ok"}), Some("stop"), true)
    })
    .await;
    assert_eq!(end, TurnEndStatus::Completed);
    let replies = requests
        .iter()
        .filter(|v| {
            !v["messages"][0]["content"]
                .to_string()
                .contains("Summarize the ongoing")
        })
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 100);
    for (i, r) in replies.iter().enumerate() {
        assert!(
            r["messages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .to_string()
                .contains(&format!("turn-{i:03}"))
        );
    }
}

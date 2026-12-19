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

#[tokio::test]
async fn revision_keeps_verified_source_after_summary_budget_exhaustion() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let step = AtomicUsize::new(0);
    let (end, requests) = series("换一个模板重新做", 8000, 2, move |_, body| {
        if body["messages"][0]["content"].as_str().unwrap().contains("Summarize the ongoing") {
            // A fluent summary can omit the target and surface an unrelated example.
            return frame(json!({"content":"Example in directory: PineDisk.pptx"}), Some("stop"), true);
        }
        let n = step.fetch_add(1, Ordering::Relaxed);
        let tool = |name: &str, args: Value| {
            frame(json!({"tool_calls":[{"index":0,"id":format!("tool{n}"),"type":"function",
                "function":{"name":name,"arguments":args.to_string()}}]}), Some("tool_calls"), true)
        };
        match n {
            0 | 1 => tool("office_edit", json!({
                "operation":"ppt_compose_from_template","template_id":"corporate_cobalt",
                "output_path":"reports/capacity.pptx",
                "slides":[{"layout":if n == 0 {"invalid"} else {"cover"},"title":"Enterprise capacity"}]
            })),
            2 => tool("deliver_file", json!({"path":"reports/capacity.pptx","label":"算力平台建设方案"})),
            3 => frame(json!({"content":"delivered"}), Some("stop"), true),
            4..=39 => next_file(n, true),
            _ => frame(json!({"content":"verified"}), Some("stop"), true),
        }
    }).await;
    assert_eq!(end, TurnEndStatus::Completed);
    let main: Vec<_> = requests
        .iter()
        .filter(|r| r.get("tools").is_some())
        .collect();
    assert_eq!(main.len(), 41);
    assert!(main[1].to_string().contains("Office edit failed"));
    let mut projected = 0;
    for request in &main[4..] {
        let messages = request["messages"].as_array().unwrap();
        if !messages[2]["content"]
            .as_str()
            .is_some_and(|s| s.starts_with("<compacted_context>"))
        {
            continue;
        }
        projected += 1;
        let reference = messages[3]["content"].as_str().unwrap();
        assert_eq!(messages[3]["role"], "user");
        for text in [
            "turn-001 换一个模板重新做",
            "reports/capacity.pptx",
            "算力平台建设方案",
        ] {
            assert!(reference.contains(text), "{reference}");
        }
        assert!(!reference.contains("PineDisk"));
        assert_eq!(
            request
                .to_string()
                .matches("<conversation_reference>")
                .count(),
            1
        );
        assert_eq!(messages.last().unwrap()["role"], "tool");
    }
    assert!(projected > 20);
    assert!(main.last().unwrap().to_string().contains("local fallback"));
}

#[tokio::test]
async fn missing_document_needs_inspection_of_the_same_recreated_path() {
    for same in [true, false] {
        let (end, _) = probe("recover document", 1, move |n, _| {
            let (name, args) = match n {
                0 => ("read_file", json!({"path":"report.pptx"})),
                1 => (
                    "office_edit",
                    json!({
                        "operation":"ppt_compose_from_template","template_id":"corporate_cobalt",
                        "output_path":"report.pptx","slides":[{"layout":"cover","title":"Capacity"}]
                    }),
                ),
                2 => (
                    "office_edit",
                    json!({
                        "operation":"ppt_compose_from_template","template_id":"sand_editorial",
                        "output_path":"other.pptx","slides":[{"layout":"cover","title":"Other"}]
                    }),
                ),
                3 => (
                    "office_inspect",
                    json!({"path":if same {"report.pptx"} else {"other.pptx"}}),
                ),
                _ => return frame(json!({"content":"done"}), Some("stop"), true),
            };
            frame(
                json!({"tool_calls":[{"index":0,"id":format!("tool{n}"),"type":"function",
                "function":{"name":name,"arguments":args.to_string()}}]}),
                Some("tool_calls"),
                true,
            )
        })
        .await;
        assert_eq!(
            end,
            if same {
                TurnEndStatus::Completed
            } else {
                TurnEndStatus::Failed {
                    error: "tool_verification_failed".into(),
                }
            }
        );
    }
}

#[tokio::test]
async fn plan_and_delivery_survive_across_provider_calls_without_archiving_private_results() {
    let (end,requests)=series("继续核验",1,2,|n,body|{
        let send=|name:&str,args:Value| frame(json!({"tool_calls":[{"index":0,"id":format!("job{n}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]}),Some("tool_calls"),true);
        match n {
            0=>send("task_state",json!({"action":"get"})),
            1=>send("task_state",json!({"action":"update","revision":0,"plan":{
                "constraints":["keep numbers"],"steps":[{"text":"check contents","status":"in_progress"}],"acceptance":["contains v"]}})),
            2=>send("deliver_file",json!({"path":"status.txt"})),
            4=> {
                let source=body["messages"].as_array().unwrap().iter()
                  .filter_map(|m|m["content"].as_str()).find(|s|s.starts_with("<conversation_reference>")).unwrap_or("");
                let id=source.split("task://att_").nth(1).unwrap_or("").split('"').next().unwrap_or("");
                send("read_file",json!({"path":format!("task://att_{id}")}))
            }
            _=>frame(json!({"content":"done"}),Some("stop"),true)
        }
    }).await;
    assert_eq!(end,TurnEndStatus::Completed);
    assert_eq!(requests.len(),6);
    assert!(requests[1].to_string().contains("objective_chars"));
    let second=requests[4].to_string();
    assert!(!second.contains("objective_chars"));
    for phrase in ["check contents","keep numbers","contains v","task://att_","status.txt"] {
        assert!(second.contains(phrase),"{phrase}");
    }
    assert_eq!(second.matches("<conversation_reference>").count(),1);
    let answer=requests[5]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(answer["role"],"tool");
    assert!(answer["content"].as_str().unwrap().contains('v'));
}

#[tokio::test]
async fn refused_memory_save_can_be_explained_without_verification_failure() {
    let (end, requests) = probe("我习惯晚上看书", 1, |n, _| {
        if n == 0 {
            frame(
                json!({"tool_calls":[{"index":0,"id":"m","type":"function","function":{
                    "name":"memory_save","arguments":json!({"scope":"user","key":"reading","content":"reading"}).to_string()
                }}]}),
                Some("tool_calls"),
                true,
            )
        } else {
            frame(json!({"content":"No long-term memory saved."}), Some("stop"), true)
        }
    }).await;
    assert_eq!(end, TurnEndStatus::Completed);
    assert_eq!(requests.len(), 2);
    assert!(requests[1]["messages"].to_string().contains("MEMORY_LOCKED"));
}

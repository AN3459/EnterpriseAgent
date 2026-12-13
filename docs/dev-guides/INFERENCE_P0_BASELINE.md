# P0 推理计量与兼容性基线

2026-12-13 · 开发基点 `4f57413` · macOS arm64 · Rust 1.91.1 · 本地隔离数据

本轮按[开发指南第 3 节](DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md#phase-0)验收。P0 未实施推理准入或企业执行授权，不能据此开放企业写入、估算 TPS 或承诺支持人数。

## 复测

```sh
cargo test --workspace --test inference_accounting -- --nocapture
cargo test --workspace inference_accounting
cargo test --workspace
cargo build -p ea-daemon
cd apps/desktop
npm test
npm run smoke
```

[固定样本](../../crates/ea-gateway/tests/fixtures/inference-p0.json)与[执行器](../../crates/ea-gateway/tests/inference_accounting.rs)共同定义输入。每次建立空会话，读取临时工作区的 `status.txt`，检查工具结果及模型最终文本。计时从提交到 Session 确认结束，包含模型 HTTP 往返和工具执行，不含建会话。单进程串行 20 次，复用客户端，首个样本计入分布。使用 axum 回环 SSE 模拟器 `scripted-sse-v1`，无量化，模型上下文 32768，单次输出上限 1024。缓存命中由脚本给出，真实预填充时间不可测。

首轮原始耗时（微秒，按提交顺序）为

```text
138791 114123 190420 109913 109054 140910 102205 110079 102137 129670
114872 112392 132045 105686 114108 121767 108192 120852 110324 108398
```

按升序第 10 和第 19 个样本取最近秩，P50 为 112.392 ms，P95 为 140.910 ms，成功率 20/20。每次 2 个逻辑调用，第一次只有工具请求，第二次输出文本。两步输入 100 + 240，缓存命中 30 + 80，输出 20 + 40。累计 340、110、60，最后一步 240、80、40。缓存是输入的子集。P8 保留该模拟回归，另用相同任务、制品和验收条件记录真实模型版本、量化、后端、冷热缓存与拓扑，分开报告。

## 如何核查一次任务

- 使用 daemon 的 tracing 或可选 OTLP，按 `root_run_id` 对齐各个 `run_id`。用 `call_id` 关联发送尝试与最终调用记录。只加总唯一的叶子调用，勿再加回合、分支或根任务汇总。临时 ID 只用于本次进程内跟踪。
- `inference HTTP send` 逐次记录发送时间。`inference call` 提供重试数、首推理、首可见文本、首工具、结束时间、图片数量、使用量来源和状态。未出现的首片段留空。P0 尚无模型调度队列，`model_queue_ms` 为 0。传输失败、取消及缺失 usage 通过缺失计数区分。模拟用量与真实报告分开标记。
- `inference stage` 给出 Bot 排队、工具、审批、回合的结束时刻和耗时。工具等待可能包含审批。并行区间可重叠，根任务总耗时看 `inference task settled`，包含异步回调持有的时间。回合事件只显示当时已完成的调用，后续异步活动查根跟踪。日志仅供授权运维查看。
- `TurnUsage` 的 token 数为已知部分，`missing_usage_calls` 和 `missing_cache_calls` 分别标识缺失，`last_step` 保留最近主调用快照，`estimated_context_pct` 仍按当前上下文估算。旧事件不补造历史调用数。

## 配置与桌面

旧配置默认 legacy。桌面登录及恢复会话使用员工令牌请求 `GET /api/capabilities`，声明 `X-EA-Protocol-Version: 2`。旧服务返回 404 时兼容，426 时提示升级。未携带版本按 1 处理。P0 沿用旧事件类型，只添加可忽略字段。部门可见范围暂限本人原有部门名称，稳定 ID 留给 P2。

管理员可在 `config.toml` 的 `[inference.mac_studio_preset]` 下填写实际核准的 `kind = "open_ai_compat"`、`base_url`、`model`、`context_window` 和 `max_output_tokens`，可选 `temperature`。不得在预设中放入密钥。未配置时按钮禁用。任务预算单独位于 `[inference]`，由 P1 执行。[企业模板](../../deploy/enterprise.example.toml)仅供后续部署准备。P0 对尚无法执行的策略拒绝启动或保存，避免降级到 legacy。

[桌面视觉检查截图](evidence/inference-p0-desktop.png)来自 Electron 隔离渲染的设置页及缺失用量消息，覆盖中、英、日三语言，浅色和深色，1440 × 900 与 1080 × 700。检查预设、端点提示、模型限制与用量插值。未改动通知展示。烟测使用临时目录和当前 debug daemon，保留现有个人连接器及群聊检查。企业禁个人分支需等 P2 引入组织模型后接入。

## 2026-12-13 验收记录

执行人 Codex，分支 `main`。桌面端 `npm test` 通过类型检查、64 项 Node 测试、106 项 Vitest 测试及构建。`cargo build -p ea-daemon` 通过。首次烟测等待本机 daemon 冷启动超时。同一构建完成加载后，原有超时限制下重新执行 `npm run smoke` 得到 `ELECTRON_SMOKE_OK`，渲染器仍有 WebGL 警告。设置和用量卡片的 12 种组合未见内容截断。

默认 `cargo test --workspace` 未全绿。在独立临时目录重跑，macOS FSEvents 仍有超时。堆栈样本显示线程在 `FSEventStreamStart` 等待系统注册返回。曾失败的文件监听测试包括 `ea-workspace` 的 `watcher_detects_soul_markdown_update`，以及 `xai-fsnotify` 的 `project_dir_nested_worktrees_cost_no_extra_watches`、`test_handle_drop_stops_watcher` 和 `test_per_dir_watch_count_excludes_ignored_and_git_internals`。前者默认后端单独复测已通过，后者仍有超时。Mermaid 模拟进程与采样器回环连接的超时已在专项复测中通过。

按本轮确认的验收方式，使用 `notify` 的 macOS kqueue 后端运行同一套工作区测试。未关闭测试、调整断言、延长用例超时或更改生产默认监听后端。以下环境变量只对本次测试生效。

```sh
SSL_CERT_FILE=/etc/ssl/cert.pem NO_PROXY=localhost,127.0.0.1,::1 \
  cargo test --workspace --features notify/macos_kqueue --locked
```

本轮 kqueue 全量验证退出码为 0，4248 项通过，0 项失败，12 项由原有测试标记忽略。

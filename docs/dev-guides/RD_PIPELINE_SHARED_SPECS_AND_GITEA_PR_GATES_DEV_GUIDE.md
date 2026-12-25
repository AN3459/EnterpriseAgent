# EnterpriseAgent 企业研发落地第二阶段：结构化规格交接契约与 Gitea Webhook/PR 门禁闭环开发指南

基线分支：`main`（承接第一阶段五大内置研发岗位与结构化主动询问 `ask_user_question` 基线 `86bd180` / `34b047a`）。

本指南记录企业研发落地第二阶段（跨岗位结构化交付流水线与真实 Gitea Webhook/PR 门禁闭环）的完整架构设计、数据模型、安全边界、客户端交互看板与端到端回归验收规范。本阶段严格保持 `full-v1`（`legacy_full`）与 `full-v2` 静态工具协议字节摘要冻结，不触碰个人 Boro 隐私与记忆隔离边界。

---

## 1. 核心目标与解决的工程问题

在第一阶段落地五大标准研发岗位（`@req-analyst`、`@dev-engineer`、`@qa-verifier`、`@secops`、`@sre-ops`）与代码优先的多轮结构化澄清（`ask_user_question`）之后，跨岗位协作仍存在两个关键断点：

1. **需求定版易漂移、缺乏版本锁定契约**：`@req-analyst` 在会话中完成多轮澄清后，若仅停留在聊天文本中，后续会话继续讨论或迭代第二版草案时，`@dev-engineer` 与 `@qa-verifier` 容易读取到不一致的上下文，无法针对同一份不可变基线执行编码与独立验收。
2. **分支提交后缺乏强制的“独立测试 + 安全审计”自动化门禁闭环**：`@dev-engineer` 在隔离分支完成代码提交或发起 Gitea Pull Request 后，缺少自动触发独立 `@qa-verifier`（对照锁定规格执行实测）与 `@secops`（依赖漏洞可达性扫描 + 增量密钥/鉴权审计）并自动将门禁结论回写至 Gitea 提交状态与 PR Review 的标准部门流水线及桌面可视化看板。

---

## 2. 结构化研发产物交接契约（`shared/specs/*` + `task_state` 双向绑定）

### 2.1 双通道沉淀入口（模型自动发布 + 桌面端一键锁定）

定版需求规格统一沉淀在部门级不可变共享空间 `shared/specs/<slug>.md` 下，每次发布生成递增版本号 `v1, v2, ...` 与 SHA-256 内容摘要，底层存储于 `<data_dir>/shared_blobs/<entry_id>/v<N>.blob`，并通过明文凭证扫描器（`scan_artifact_for_secrets`）阻断私钥或 Token 混入共享规格：

1. **模型工具侧自动沉淀**：
   - `@req-analyst`（绑定 `builtin_ba` 工具集）在完成多轮 `ask_user_question` 澄清定版后，可直接调用 `shared_publish(path="shared/specs/<feature>.md", content="...")` 发布不可变版本。
   - [bot_collab.rs](../../crates/ea-core/src/tools/bot_collab.rs) 在调用 `shared_publish` 与 `bot_message_send` 时，若参数未显式携带 `task_id`，自动注入当前会话 `TaskSession::active_task_id()`。
   - [task_state.rs](../../crates/ea-core/src/task_state.rs) 的 `TaskSession::observe` 自动捕获 `shared_publish` 成功回执，解析 Markdown 中的三大标准段落标签：
     - `impact_map`（影响面清单）
     - `exception_matrix`（异常系矩阵）
     - `acceptance_criteria`（`Given / When / Then` 验收标准）
   - 将 `{ entry_id, path, version, digest, sections, pinned_at_ms }` 写入当前任务的 `Task.shared_specs`，并在任务尚未手工录入 `plan.acceptance` 时自动提取结构化 `Given/When/Then` 验收条目写入 `Task.plan.acceptance`。
2. **桌面端 / HTTP 一键沉淀（`POST /api/sessions/{session_id}/rd-specs/publish`）**：
   - 仅允许该会话所属员工调用（跨员工访问返回 `403 Forbidden`，非 `shared/specs/` 路径返回 `400 Bad Request`）。
   - 支持直接传入编辑后的 Markdown，或省略 `content` 由服务端从会话 `rollout.jsonl` 自动提取最新一轮已完成的需求规格回复。
   - 自动向当前研发部门内所有活跃岗位（`dev`、`qa`、`secops`、`sre`、`ba`）授予该版本的只读 `shared_grants`，同时调用 `pin_shared_spec_in_session_dir` 原子更新 `<session_dir>/tasks.sqlite3` 与 `rd_pinned_specs` 索引表。

### 2.2 固定版本消费与防漂移保证

- `TaskSession::handoff()` 与 `TaskSession::reference()` 在 `shared_specs` 非空时输出 `pinned_specs` 元组（`entry_id`、`path`、`version`、`sha256` 前缀）；当 `shared_specs` 为空时保持与历史输出字节级一致。
- 下游 `@dev-engineer`、`@qa-verifier` 与门禁工作流通过 `shared_read(path, version=pinned_version)` 按固定版本号读取规格快照。即使后续 `@req-analyst` 在同一路径发布了 `v2` 草案，绑定在 `v1` 上的开发分支与 PR 门禁依然精确消费 `v1` 原文。

---

## 3. 研发 → 独立测试 → 安全审计门禁流水线与 Gitea Webhook/PR 闭环

### 3.1 标准五岗研发部门引导与内置门禁 Workflow

为保持未启用部门治理时（`!departments.has_jobs()`）的历史单机与测试语义不变，系统不在进程启动时隐式改写 `departments` 表，而是提供显式幂等引导接口 `POST /api/rd-pipeline/bootstrap`（仅 `SystemAdmin` 或目标部门管理员可调用）：

- 按 `organization_v1.sql` 约束以 `draft` 创建或复用研发部门，绑定五大内置研发岗位（`@req-analyst`=`ba`、`@dev-engineer`=`dev`、`@qa-verifier`=`qa`、`@secops`=`secops`、`@sre-ops`=`sre`），设置部门 Leader 后切换为 `active`。
- 在 `WorkflowStore` 中自动注册并发布标准 Rhai 门禁工作流 `rd_branch_delivery_gate__<department_id>`（`v1`）：
  1. `dev_delivery`（可选阶段，`skip_dev=false` 时执行）：`@dev-engineer` 按锁定 `shared/specs/*@vN` 在隔离分支完成实现与自测。
  2. `qa_gate`（强制独立岗位）：由 `GatewayWorkflowHost` 通过 `resolve_independent_qa_job` 强制解析与 `dev` 不同的活跃 `@qa-verifier`（即使 `skip_dev=true` 亦通过 `initial_dev_agent` 排除开发 Bot 自审），读取锁定版本 `shared/specs/*@vN` 并通过 `run_shell` 实跑验收与负例测试。
  3. `secops_gate`（强制安全审计）：`@secops` 调用 `scan_oss_vulnerabilities` 执行依赖漏洞与调用链可达性核查，并审计增量变更是否存在硬编码密钥或 RBAC 鉴权缺失。
  4. `verdict`（服务端账本实证裁决）：服务端 `hydrate_pipeline_run_view` 独立核查 `workflow_step_ledger` 中的 `evidence_json`：
     - **反口头自证（Anti-Self-Attestation）**：若 `@qa-verifier` 或 `@secops` 仅在模型文本中宣称 `{"approved": true}` 而账本无真实无错工具执行记录（或出现 `test_fail`），服务端强制拒绝放行并降级为 `needs_review`。
     - 任一门禁明确返回 `approved: false` 时，流水线裁决为 `changes_requested`（拦截合并）。
     - 仅当独立 `@qa-verifier` 与 `@secops` 均返回 `approved: true` 且双岗均具备无错工具执行实证时，裁决才进入 `ready_for_merge`（准予合并）。

### 3.2 真实 Gitea Webhook 接入与 PR Review / Commit Status 自动回写

| 接口 | 鉴权与安全边界 | 关键职责 |
| --- | --- | --- |
| `PUT /api/departments/{id}/rd-pipeline/webhook-config` | 签名员工会话 + 部门管理员 / `SystemAdmin` | 配置部门级 HMAC-SHA256 密钥、可选 Gitea 地址与访问令牌及 PR 自动评审开关 |
| `POST /api/webhooks/gitea/{id}` | `authz::employee_boundary` 豁免员工会话头，由 `rd_pipeline` 强制执行常量时间（`ConstantTimeEq`）HMAC-SHA256 `X-Gitea-Signature` / `X-Hub-Signature-256` 验签（失败返回 `401`） | 接收 Gitea `pull_request`（`opened` / `synchronized` / `reopened`）与隔离分支 `push` 事件；按 `(department_id, X-Gitea-Delivery)` 幂等去重；自动过滤受保护分支（`main`、`master`、`release/*`、`hotfix/*`、`refs/tags/*`）与零 SHA 删除事件；解析 PR 正文或提交说明中的 `shared/specs/<slug>.md@v<N>` 引用并触发门禁 |
| `POST /api/departments/{id}/rd-pipeline/runs` | 签名员工会话 + 活跃部门成员 | 从桌面看板或隔离分支提交直接触发门禁（向受保护分支直接发起门禁请求返回 `400 Bad Request`） |
| Gitea 出站门禁回写（`sync_verdict_to_gitea`） | 复用部门 Webhook 配置令牌或部门/岗位已绑定的 `BuiltinGitea` 连接器凭证 | 自动向 Gitea `POST /api/v1/repos/{owner}/{repo}/statuses/{sha}` 写入 `enterprise-agent/rd-gate` 状态（`success` / `failure` / `warning`），并在存在 `pr_number` 时向 `POST /api/v1/repos/{owner}/{repo}/pulls/{pr}/reviews` 提交结构化 Markdown 门禁报告（`APPROVED` / `REQUEST_CHANGES` / `COMMENT`） |

---

## 4. 桌面端交互看板与三语本地化

在右侧详情栏 [bot-details-pane.tsx](../../apps/desktop/src/renderer/views/bot-details-pane.tsx) 顶部集成独立的 [rd-pipeline-board.tsx](../../apps/desktop/src/renderer/components/rd-pipeline-board.tsx)（`data-testid="rd-pipeline-board"`）：

1. **五岗流水线就绪指示与一键启用**：未初始化时向系统管理员展示一键启用按钮；就绪后显示 `五岗门禁已就绪` 状态胶囊。
2. **版本化共享规格区（`shared/specs/*`）**：支持一键将当前 `@req-analyst` 定版规格（或自定义 Markdown）沉淀为新版本，直观展示段落完整性标签（`影响面清单`、`异常系矩阵`、`Given/When/Then`）、验收标准条数、关联 `task_state` 任务 ID、一键预览版本正文及设为当前门禁基准。
3. **五阶段门禁实时状态看板**：按 `规格锁定 → 隔离分支 → 独立 QA → 安全审计 → 合并门禁` 展示每次流水线运行的裁决胶囊（`准予合并` / `退回修改` / `待人工复核`）、`工具实证` 标记、Gitea PR 回写回执（如 `Gitea PR：APPROVED`）及阻塞缺陷明细。
4. **全量三语与零 Emoji 规范**：所有文案完整覆盖 `zh-CN`、`en-US`、`ja-JP` 且占位符严格对齐，界面与多语言词条零 Emoji，适配亮色/暗色主题及 `1280x880` 标准与 `960x640` 紧凑视口。

---

## 5. 关键文件索引与回归验收命令

- **协议与核心任务状态**：
  - [lib.rs](../../crates/ea-protocol/src/lib.rs)（`PinnedSharedSpecView`、`RdPipelineGateStageView`、`RdPipelineRunView`、`RdDepartmentStatusView`）
  - [task_state.rs](../../crates/ea-core/src/task_state.rs)（`PinnedSharedSpec`、`extract_rd_spec_sections_and_acceptance`、`pin_shared_spec_in_session_dir`、`observe` 自动捕获与 `handoff`/`reference` 注入）
  - [bot_collab.rs](../../crates/ea-core/src/tools/bot_collab.rs)（`shared_publish` / `bot_message_send` 自动关联活跃 `task_id`）
- **网关流水线与 Gitea Webhook 闭环**：
  - [rd_pipeline.sql](../../crates/ea-gateway/src/rd_pipeline.sql) & [rd_pipeline.rs](../../crates/ea-gateway/src/rd_pipeline.rs)
  - [workflow_host.rs](../../crates/ea-gateway/src/workflow_host.rs)（`skip_dev` 场景下 `initial_dev_agent` 独立 QA 排除保证）
  - [authz.rs](../../crates/ea-gateway/src/authz.rs)（`POST /api/webhooks/gitea/{department_id}` HMAC 验签边界分流）
  - [rd_pipeline_shared_specs_and_gitea_gates.rs](../../crates/ea-gateway/tests/rd_pipeline_shared_specs_and_gitea_gates.rs)（端到端集成测试）
- **桌面端看板与测试**：
  - [rd-pipeline-board.tsx](../../apps/desktop/src/renderer/components/rd-pipeline-board.tsx)
  - [rd-pipeline-board.test.tsx](../../apps/desktop/src/renderer/__tests__/rd-pipeline-board.test.tsx)

### 验证命令

```bash
# 1. 冻结工具摘要回归 + task_state 规格版本锁定单测
NO_PROXY=localhost,127.0.0.1,::1 cargo test --locked -p ea-core --lib task_state
NO_PROXY=localhost,127.0.0.1,::1 cargo test --locked -p ea-core --test desktop_legacy

# 2. 第二阶段端到端集成测试（shared/specs/* v1/v2 版本锁定 + Gitea HMAC Webhook + QA/SecOps 门禁闭环）
NO_PROXY=localhost,127.0.0.1,::1 cargo test --locked -p ea-gateway --test rd_pipeline_shared_specs_and_gitea_gates

# 3. Rust 全工作区测试
NO_PROXY=localhost,127.0.0.1,::1 cargo test --workspace --locked -j 4

# 4. 桌面端类型检查、三语单测/DOM 测试、打包构建与 Electron 冒烟测试
cd apps/desktop && npm test && npm run smoke
```

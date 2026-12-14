# 阶段 C 验收报告：工具配置、Skill 治理与上下文优化（§5）

> **依据指南**：[BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md) 第 5 节  
> **台账追踪**：[BOT_COLLAB_GUIDE_PROGRESS.md](BOT_COLLAB_GUIDE_PROGRESS.md)

---

## 1. 核心实现清单

### 1.1 协议层与上下文静态分析（`ea-protocol` / `ea-core` / `ea-extensions`）
- **[crates/ea-protocol/src/lib.rs](../../crates/ea-protocol/src/lib.rs)**
  - `SessionMeta` 新增持久化字段：`tool_template_version`、`tool_schema_hash`、`tool_policy_revision`、`pinned_tool_ids`（全带 `#[serde(default, skip_serializing_if = "...")]`，历史会话零破坏兼容）。
  - 新增工具治理与计费预测类型：`ToolSelectionMode`、`ToolRiskLevel`、`ToolCatalogEntry`、`ToolProfileRevision`、`ToolBinding`、`EffectiveToolItem`、`ToolDependencyWarning`、`EffectiveTools`、`ToolPromptBreakdown`、`ToolProfilePreviewRequest`、`ToolProfilePreviewResponse`、`ToolEnvMigrationEntry`、`ToolEnvMigrationPreview`。
- **[crates/ea-core/src/context.rs](../../crates/ea-core/src/context.rs)**
  - 基于 `static_tool_definitions()` 单一真源生成 `tool_catalog()`，导出分组、风险级别、审批提示、单工具 schema 字节数与 `cl100k_estimate` Token 估算及配对工具元数据。
  - 新增 `select_tool_definitions`（保持固定工具顺序，显式空集 `Some(&[])` 返回 `vec![]` 不回退全量）、`system_prompt_for_tools`（裁剪已移除工具说明且不注入用户/时间等易变前缀）、`compute_tool_schema_hash`（blake3 摘要）、`builtin_tool_profile_templates`、`estimate_text_tokens` 与 `assemble_messages_with_system_prompt`。
  - 保留原有 `STATIC_SYSTEM_PROMPT` 与 `static_tool_definitions()`，既有 Block 0 字节一致性单测 100% 通过。
- **[crates/ea-core/src/tools/mod.rs](../../crates/ea-core/src/tools/mod.rs) & [mcp_tools.rs](../../crates/ea-core/src/tools/mcp_tools.rs) & [session.rs](../../crates/ea-core/src/session.rs)**
  - `ToolExecEnv` 新增 `allowed_tool_names` 与运行时实时回调 `tool_authz_check`（`ToolAuthzFn`）。
  - `execute_single_tool_with_images` 与 `mcp_tools::execute_mcp_route` 在派发前强制实时校验；即使用户话术诱导模型发出未授权工具调用也会在执行层立即拦截并返回显式拒绝信息。
  - `session.rs` 将已钉住的 `pinned_tool_ids`、`tool_template_version`、`prompt_variant`、`tool_schema_hash`、`tool_policy_revision` 固化到 `SessionMeta`，并用与预览一致的 `prompt_variant` 计算 `schema_hash`。
- **[crates/ea-extensions/src/skills.rs](../../crates/ea-extensions/src/skills.rs)**
  - 新增 `write_skill_with_metadata`（解析并写入 YAML frontmatter 的 `version`、`allowed_job_codes`、`required_tools`）与 `restore_skill`（移除 `.revoked-skill` 标记）；`SkillRegistry::format_catalog_block_scoped` 按岗位筛选并跳过已吊销 Skill。

### 1.2 Gateway 持久化、RBAC、实时交集与预览 API（`ea-gateway`）
- **[crates/ea-gateway/src/tool_profiles.sql](../../crates/ea-gateway/src/tool_profiles.sql) & [tool_profiles.rs](../../crates/ea-gateway/src/tool_profiles.rs)**
  - 持久化四张 SQLite 表：`tool_profile_revisions`、`agent_tool_bindings`、`tool_policy_audit`、`tool_env_migrations`；策略 JSON 损坏时强制失败关闭（`Some(vec![])`）。
  - 实现接口：
    - `GET /api/tool-catalog`
    - `GET/POST /api/departments/{id}/tool-profiles`（支持 `expected_revision` 409 乐观锁、部门管理员/系统管理员 RBAC 校验、非破坏性追加新修订号实现回滚与 `parent_revision` 溯源）
    - `GET/PUT /api/agents/{id}/tool-binding`（阻止下属管理员突破部门岗位工具上限 `ceiling_tools` 返回 403；更新模板保留显式定制 Bot；旧 `PUT /api/agents/{id}` 保留原有 `tool_binding`）
    - `POST /api/tool-profiles/preview`（按 `openai_compat` 实际 wire `{"type":"function","function":...}` 格式准确计算当前/拟定 schema 字节差、估算 Token 差、提示词分项拆解及依赖缺失警告）
    - `GET /api/sessions/{id}/effective-tools`（返回会话固定权限、实时生效权限、被会话期间收紧吊销的 `revoked_since_session_start` 列表及逐工具 `blocked_reason`）
    - `GET /api/tool-profiles/env-migration-preview` & `POST /api/tool-profiles/env-migration-apply`（仅 SystemAdmin 可用，`EA_REVIEW_TOOL_AGENTS` 受控迁移到数据库策略）
- **[crates/ea-gateway/src/routes_ext.rs](../../crates/ea-gateway/src/routes_ext.rs) & [store.rs](../../crates/ea-gateway/src/store.rs) & [templates.rs](../../crates/ea-gateway/src/templates.rs) & [lib.rs](../../crates/ea-gateway/src/lib.rs)**
  - `POST /api/agents` 与 `/api/agents/from-template` 支持原子校验 `tool_binding`，拒绝越权配置且不留下孤儿 Bot 记录。
  - 新增 `POST /api/skills/{name}/revoke` 与 `POST /api/skills/{name}/restore` 路由。
  - `store.rs` 持久化 `SessionMeta` 新增 4 个工具策略字段，重启自动恢复。

### 1.3 Desktop UI 与三语国际化（`apps/desktop`）
- **Shared contracts / IPC / Runtime**：更新 [ea-types.ts](../../apps/desktop/src/shared/ea-types.ts)、[bots.ts](../../apps/desktop/src/shared/desktop-contracts/bots.ts)、[integrations.ts](../../apps/desktop/src/shared/desktop-contracts/integrations.ts)、[main/ipc-handlers/bots.ts](../../apps/desktop/src/main/ipc-handlers/bots.ts)、[main/ipc-handlers/integrations.ts](../../apps/desktop/src/main/ipc-handlers/integrations.ts)、[app-runtime/index.ts](../../apps/desktop/src/renderer/app-runtime/index.ts)、[link-registry/index.ts](../../apps/desktop/src/shared/link-registry/index.ts) 与 [bot-config-navigation/index.ts](../../apps/desktop/src/renderer/bot-config-navigation/index.ts)。
- **共用编辑器与视图**：
  - [tool-policy-editor.tsx](../../apps/desktop/src/renderer/components/tool-policy-editor.tsx)：支持名称/描述搜索、按分组/风险等级/启用状态筛选、分组折叠、继承/自定义切换、`Restore inherited`、`Clear optional (0 tools)`、`Discard changes`、`Save tool policy`（含审计备注输入与冲突错误显示）、实时 Schema 字节与 Token 变化预览、Skill 依赖缺失提示与显式一键补齐按钮（绝不静默代勾），以及普通员工只读视图。
  - [tools-tab.tsx](../../apps/desktop/src/renderer/views/tabs/tools-tab.tsx) & [bot-configure-dialog.tsx](../../apps/desktop/src/renderer/views/modals/bot-configure-dialog.tsx)：新增 `Tools & Permissions` 配置页。
  - [admin-console-panel.tsx](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx)：在 `Departments` 面板加入部门岗位工具模板编辑器（岗位切换、历史版本展示与 `Rollback to vN`）及 SystemAdmin `EA_REVIEW_TOOL_AGENTS` 迁移卡片。
  - [create-team-bot-modal.tsx](../../apps/desktop/src/renderer/views/modals/create-team-bot-modal.tsx)：默认勾选继承岗位默认工具，取消勾选可展开并随建 Bot 原子保存自定义 `tool_binding`。
  - [bot-details-pane.tsx](../../apps/desktop/src/renderer/views/bot-details-pane.tsx)：查询 `/api/sessions/{id}/effective-tools`，在 `revoked_since_session_start` 非空时展示明确横幅与 `Open new session` 操作。
  - [skills-tab.tsx](../../apps/desktop/src/renderer/views/tabs/skills-tab.tsx)：新增 `version`、`allowed_job_codes`、`required_tools` 录入以及 `Revoke` / `Restore` 操作。
- **三语本地化与主题样式**：补全 [en-US.ts](../../apps/desktop/src/shared/i18n/locales/en-US.ts)、[zh-CN.ts](../../apps/desktop/src/shared/i18n/locales/zh-CN.ts)、[ja-JP.ts](../../apps/desktop/src/shared/i18n/locales/ja-JP.ts) 全部键位（`toolsPolicy.*` 与 37 条 `toolsCatalog.tools.*`、零 emoji、`CatalogShape` 全键与占位符对等），并在 [components.css](../../apps/desktop/src/renderer/styles/components.css) 适配 Sand Dark / Sand Light 主题与紧缩窗口排版。

---

## 2. 自动化测试与视觉检查结果

1. **Rust 单元与集成测试（全通过）**
   - `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-core --lib --locked --jobs 4`：**26 passed, 0 failed**（15.05s），含既有 Block 0 字节稳定测试及 `scoped_tool_selection_preserves_order_allows_empty_and_omits_removed_tools_from_prompt`、`disallowed_tool_execution_is_blocked_at_runtime_even_if_called_directly`。
   - `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test inference_accounting --test stage_a_enterprise_foundation --test tool_profile_enforcement --locked --jobs 4`：
     - `inference_accounting`：**3 passed, 0 failed**（20.04s）
     - `stage_a_enterprise_foundation`：**5 passed, 0 failed**（24.94s）
     - `tool_profile_enforcement`：**2 passed, 0 failed**（14.11s），实测验证：
       - Mock HTTP LLM 收到的 wire `tools` 字节数与 `POST /api/tool-profiles/preview` 预测值严格一致（`review` 3 工具精简集合 **`1161 B == 1161 B`**）；
       - Session 与 Preview `schema_hash` 摘要完全一致；
       - 显式空集 `[]` 向模型下发 0 个工具；模板更新不覆盖显式定制；回滚追加 `version=3, parent_revision=1`；
       - `409 Conflict` 乐观锁、403 越权扩权、原子建 Bot 回滚无孤儿记录；
       - 未启用工具 `run_shell` 与会话期间刚被吊销的 `read_file` 均在 `ea-core` 运行时即时拦截，`effective-tools` 返回 `revoked_since_session_start`；
       - 旧 `PUT /api/agents/{id}` 保留 `tool_binding`；
       - `Skill` 版本/岗位作用域/依赖预警与吊销恢复、`EA_REVIEW_TOOL_AGENTS` 迁移预览与执行。
   - `cargo build -p ea-daemon --bin ea-daemon --locked --jobs 4`：构建成功（exit 0）。
2. **桌面端 TypeScript / Unit / DOM / Build（全通过）**
   - `cd apps/desktop && npm test`：
     - `tsc --noEmit`：0 错误（含 `CatalogShape` 强约束三语键与占位符一致）
     - `node tools/test-unit.mjs`：Node 原生测试 **65 passed, 0 failed**（含三语全键、占位符与 `BOT_CONFIG_TABS` 断言）
     - Vitest DOM suites：**18/18 文件通过，122/122 用例通过**（含新增 [stage-c-tool-skill-governance.test.tsx](../../apps/desktop/src/renderer/__tests__/stage-c-tool-skill-governance.test.tsx) 的 4 项组件与集成用例）
     - `node tools/build.mjs`：打包通过
3. **Electron 三模式端到端 Smoke（全通过）**
   - `cd apps/desktop && npm run smoke`：`default`、`personal_off`、`enterprise` 全部输出 `ELECTRON_SMOKE_OK`（exit 0）。
4. **实际 Electron 视觉检查与样式修复**
   - 使用真实构建的 Renderer 覆盖 `zh-CN` / `en-US` / `ja-JP` × `dark` / `light` × `1280x800` / `1080x700` 6 张截图，全部 `overflowX: false`、零控制台错误、无未翻译 key、无 emoji。
   - 视觉巡检中发现并修复了两处细节：① 将 `components.css` 中未定义的 `--sand-surface-*` / `--sand-border-subtle` 替换为 `tokens.css` 真实变量（`--sand-bg-secondary`、`--sand-bg-quaternary`、`--sand-border-secondary-translucent`、`--sand-success-soft`、`--sand-accent-bright`），修复深/浅色下状态标签与卡片边框可见度；② 将搜索栏设为整行跨 3 列置顶，消除英/日文 `placeholder` 截断，并重跑测试、Smoke 与复拍确认清晰无遮挡。

---

## 3. 真实企业环境待验收补充项

- 连接真实内网 Mac Studio（如 `qwen3.5-35b-a3b` / llama.cpp）验证不同工具裁剪集在连续多轮对话中的实际 KV Cache prefix 命中率与首 Token 延迟变化。
- 接入企业真实 MCP 连接器后端，在管理员页面端到端验证 `search_tool`/`use_tool` 依赖配对告警及连接器在线权限联动。

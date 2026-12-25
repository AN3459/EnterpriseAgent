# EnterpriseAgent 增量开发文档目录

本目录集中存放 `EnterpriseAgent` 历次架构设计与增量功能开发指南，后续新增的所有开发文档统一存放于此。自第 29 篇起，所有新增或修订的开发文档一律同步维护**中英文双份**：中文版存放于本目录（`docs/dev-guides/`），同名英文版存放于 [`docs/dev-guides/en/`](en/README.md) 子目录：

1. [GROK_BOT_DEV_GUIDE.md](GROK_BOT_DEV_GUIDE.md) — 基础 Grok Bot 架构、多 Bot 协同与群聊主责调度基线
2. [MULTI_USER_CONCURRENCY_DEV_GUIDE.md](MULTI_USER_CONCURRENCY_DEV_GUIDE.md) — 多员工并发会话、Worktree 隔离、文件上传单点托管与服务端工作区发现
3. [TEAM_BOT_COMPLETION_DEV_GUIDE.md](TEAM_BOT_COMPLETION_DEV_GUIDE.md) — Team Bot 完整能力（可见性分级、任务线程、后台工作胶囊、审批队列、外部渠道桥接）
4. [SOUL_AND_MEMORY_DEV_GUIDE.md](SOUL_AND_MEMORY_DEV_GUIDE.md) — Bot SOUL 模板初始化、三层记忆（Profile / Log / Journal）、Dream 合并与压缩前 Flush
5. [MULTI_USER_IDENTITY_FIX_DEV_GUIDE.md](MULTI_USER_IDENTITY_FIX_DEV_GUIDE.md) — 多员工登录身份强隔离、群聊发言人标签与左右气泡区分
6. [NOTIFICATION_SYSTEM_DEV_GUIDE.md](NOTIFICATION_SYSTEM_DEV_GUIDE.md) — 跨平台系统托盘、实时用户推送流（`/ws/user`）与通知中心
7. [GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md](GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md) — 群聊专属 Boro 演进记忆、Team Bot 管理员受控记忆锁与右侧 `SOUL.md` / `MEMORY.md` 档案卡片
8. [SYSTEM_ADMIN_CONSOLE_AND_RBAC_DEV_GUIDE.md](SYSTEM_ADMIN_CONSOLE_AND_RBAC_DEV_GUIDE.md) — 系统管理员全局总览台（全员/全虚拟员工/全群组）、任意拉人进群与双层级赋予 Bot 管理员
9. [REALTIME_BIDIRECTIONAL_STATE_SYNC_DEV_GUIDE.md](REALTIME_BIDIRECTIONAL_STATE_SYNC_DEV_GUIDE.md) — 对话侧与 UI 侧全状态实时双向同步及运行中会话尾部热感知
10. [BOT_OUTLOOK_GITEA_AND_EASY_MCP_DEV_GUIDE.md](BOT_OUTLOOK_GITEA_AND_EASY_MCP_DEV_GUIDE.md) — 个人 Boro 专属 Outlook、Team Bot 独立员工 Outlook & Gitea 连接器与极简 MCP 配置中心
11. [ROUTINE_MAIN_CHAT_AND_OS_NOTIFICATION_FIX_DEV_GUIDE.md](ROUTINE_MAIN_CHAT_AND_OS_NOTIFICATION_FIX_DEV_GUIDE.md) — 定时任务归并主会话（消除 `[Routine]` 会话堆积）与 macOS / Windows 系统级原生通知保障
12. [GROUP_CREATION_HUMAN_MEMBERS_FIX_DEV_GUIDE.md](GROUP_CREATION_HUMAN_MEMBERS_FIX_DEV_GUIDE.md) — 新建对话/群聊主入口支持添加系统内人类同事
13. [MAC_MINI_DAEMON_AND_CLIENT_INSTALLER_DEV_GUIDE.md](MAC_MINI_DAEMON_AND_CLIENT_INSTALLER_DEV_GUIDE.md) — Mac mini 独立守护进程部署与跨平台桌面客户端安装包（`.dmg` / `.exe`）一键构建
14. [ADMIN_PROFILE_MEMORY_AND_NOTIFICATION_I18N_FIX_DEV_GUIDE.md](ADMIN_PROFILE_MEMORY_AND_NOTIFICATION_I18N_FIX_DEV_GUIDE.md) — 代码审查问题修复指南（管理台员工资料与企业邮箱编辑、`MEMORY.md` 占位摘要防污染、系统通知三语本地化统一）
15. [SETTINGS_DEDUP_GFM_MARKDOWN_AND_MULTIMODAL_VISION_DEV_GUIDE.md](SETTINGS_DEDUP_GFM_MARKDOWN_AND_MULTIMODAL_VISION_DEV_GUIDE.md) — 设置去重（人设/记忆收敛至 `SOUL.md`/`MEMORY.md`、MCP 单点统一）、对话气泡 GFM 表格完整渲染与多模态图片视觉输入（Vision）开发指南
16. [TEAM_BOT_SHARED_WORKSPACE_AND_TASK_QUEUE_DEV_GUIDE.md](TEAM_BOT_SHARED_WORKSPACE_AND_TASK_QUEUE_DEV_GUIDE.md) — Team Bot 共通代码工作区、跨员工“同一任务”智能判重拦截、FIFO 串行任务队列与全员透明队列看板开发指南
17. [TEAM_BOT_CREATION_BULK_USER_IMPORT_AND_PASSWORD_CHANGE_DEV_GUIDE.md](TEAM_BOT_CREATION_BULK_USER_IMPORT_AND_PASSWORD_CHANGE_DEV_GUIDE.md) — 新建 Team Bot 完整入口（模板/自定义向导）、Excel/CSV 批量导入企业员工与全员自助修改密码开发指南
18. [ENTERPRISE_OFFICE_EXCEL_AND_PPT_CAPABILITIES_DEV_GUIDE.md](ENTERPRISE_OFFICE_EXCEL_AND_PPT_CAPABILITIES_DEV_GUIDE.md) — 企业级 Excel 与 PPT 深度理解（结构地图与公式透视）、100% 样式保真修改、受控 Python 沙盒、企业 `.pptx` 母版库、无头 LibreOffice 多模态视觉自检与客户端在线交互预览开发指南
19. [GROK_BUILD_CRATES_FULL_ADOPTION_REFACTOR_DEV_GUIDE.md](GROK_BUILD_CRATES_FULL_ADOPTION_REFACTOR_DEV_GUIDE.md) — `grok-build` 全量 107 个 Crates 解析、非 TUI 组件“应用尽用、去自研轮子”映射矩阵、Team Bot 忙碌态 `/btw` + `OperationSet` 重构与五阶段底座演进开发指南
20. [DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md](DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md) — 部门 Leader 与专业 Team Bot、部门服务身份与岗位授权、个人 Agent 下线、全局推理调度、持久任务、Skill 与 Workflow、主动聊天及双机试点验收指南
21. [BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md) — P0～P8 复核、桌面管理缺口、按岗位配置工具、单一发送入口与会话自动续接、跨岗位收件箱、版本化共享目录和沙盒 Git
22. [ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md](ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md) — 六阶段交付复核、桌面补验、Rust 测试分层与提速、磁盘治理和验收门槛
23. [MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md](MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md) — 专用 Mac mini 的岗位授权、Computer Use、隔离浏览器、多 Bot 桌面调度、人工接管、故障恢复与真机验收
24. [CONVERSATION_RELIABILITY_CONTEXT_AND_MEMORY_FIX_REPORT.md](CONVERSATION_RELIABILITY_CONTEXT_AND_MEMORY_FIX_REPORT.md) — 基础对话故障复现、长任务自动续跑、上下文自动压缩、记忆治理、断流与重启恢复修复方案
25. [STRUCTURED_TASK_STATE_DEV_GUIDE.md](STRUCTURED_TASK_STATE_DEV_GUIDE.md) — 跨轮任务、版本关系、协作与恢复
26. [FIVE_RD_TEAM_BOTS_AND_INTERACTIVE_CLARIFICATION_DEV_GUIDE.md](FIVE_RD_TEAM_BOTS_AND_INTERACTIVE_CLARIFICATION_DEV_GUIDE.md) — 五大标准研发内置 Team Bot（需求分析/开发/测试/安全/运维）、受管 Git 保护分支硬约束与代码库感知的多轮结构化主动询问（`ask_user_question`）开发指南
27. [MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md](MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md) — 多智能体协作第一、第二阶段的消息路由、首发幂等、执行对账、工作项认领、动作回执与根任务预算
28. [RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md](RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md) — 企业研发落地第二阶段：结构化需求规格版本锁定（`shared/specs/*` + `task_state`）、研发→独立测试→安全审计门禁流水线与真实 Gitea Webhook/PR 评审回写闭环开发指南
29. [LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md](LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md)（[English](en/LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md)） — 面向企业内网本地开源模型算力的多智能体治理与受控扩展开发指南（含 Phase 1/2 符号事务映射、零推理通知、确定性门禁预检与旧 SHA 抢占、防级联盲评信封、规则容量上限与 Sunset TTL、I/O–推理重叠并行、群聊单主责/轮值表与反官僚进展熔断）

## 开发指南交接

每次新增或修订开发指南后，在交付回复中附一段可直接复制到新会话的提示词。写明指南路径、实施范围、关键行为、验收要求和提交约定。若只推进一个阶段，明确该阶段及依赖，避免接手会话误做其他阶段。

# EnterpriseAgent 关键设计与变更约定

这份文档记录当前系统必须保持的行为，供每次增量设计、实现和评审时查阅。历史指南保留当时的背景和取舍。用户明确调整需求时，应在同一变更中更新本文件、实现和验证依据。

## 1. 改代码之前

1. 确定改动涉及的身份、会话、数据和外部操作。沿真实调用链核对桌面端、网关、会话执行、存储和恢复路径。
2. 对照下表确认哪一处保存原始事实、谁能写、谁能读、哪些内容允许进入模型上下文。优先复用已经承担该职责的组件。
3. 若新需求与已有约定冲突，先说明原约定、冲突点、要保留的行为、替代方案以及旧数据处理方式，再开发。涉及授权变化时逐一核对 HTTP、工具、后台任务、审批、缓存和已打开的会话。不得用前端隐藏按钮代替服务端授权。
4. 每项关键行为变更都要有能重现旧问题的回归用例，并验证负例。按 [开发规范](../../DEVELOPMENT_CONVENTIONS.md) 执行适用验证。在本文件对应小节就地更新结论、理由和入口，并注明被替代的旧设计。纯实现调整无需重复编写设计稿。

## 2. 系统边界

| 对象 | 负责的状态和入口 | 需要保持的边界 |
| --- | --- | --- |
| 身份与权限 | [AgentProfile](../../crates/ea-protocol/src/lib.rs)、[网关](../../crates/ea-gateway/src/lib.rs) | 网关解析实际主体并校验资源权限。可见、可调用、可管理、可审批、可更新记忆分别判断。模型生成的身份声明没有授权效力。 |
| 连续输入与恢复 | [continuous_chat](../../crates/ea-gateway/src/continuous_chat.rs)、[会话执行](../../crates/ea-core/src/session.rs)、[执行检查点](../../crates/ea-core/src/task_checkpoint.rs) | 用户使用同一输入框补充或纠正任务。最新直接指令优先，持久化输入和工具回执用于恢复。有副作用且结果未知的操作须先核对。已明确拒绝的操作不能显示为结果未知。 |
| 任务与交付 | [task_state](../../crates/ea-core/src/task_state.rs)、[跨轮任务指南](STRUCTURED_TASK_STATE_DEV_GUIDE.md) | 目标、约束、任务计划、产物版本与验证证据归属具体任务。换模板等局部调整保留原主题。压缩、重启、切换模型和分支需要保留任务关联。 |
| 模型与上下文 | [上下文规划](../../crates/ea-core/src/context_planner.rs)、[调度器](../../crates/ea-llm/src/scheduler.rs) | 根据可用窗口按需召回，保留输出空间。区分单次输出、整个任务预算和摘要开销。旧版工具和静态提示词有字节兼容约定，实时事实与策略放入动态上下文。 |
| 人设、长期记忆与技能 | [文档接口](../../crates/ea-gateway/src/soul_memory_docs.rs)、[MemoryStore](../../crates/ea-extensions/src/memory.rs) | SOUL.md 表达人设与职责，MEMORY.md 表达长期偏好和受控事实，Skill 提供可复用流程。学到偏好不代表获准执行动作、修改权限或创建例程。 |
| Bot 协作和共享文件 | [协作与沙盒指南](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md) | 显式交接任务和经授权的产物。文件路径、群聊和委派消息不授予其他 Bot 访问私人记录或宿主机任意路径的权限。 |
| 客户端 | [桌面运行时](../../apps/desktop/src/renderer/app-runtime/index.ts)、[文档组件](../../apps/desktop/src/renderer/components/bot-brain-docs.tsx) | 缓存按账号、Bot 和会话隔离。状态变更广播只传失效信息，正文由客户端按权限重新获取。回执与重连回放都指向同一条事实。 |

## 3. Bot 类型与记忆权限

个人 Boro、Team Bot 和群聊 Boro 各自独立。创建时确定类型。个人 Bot 不可发布、转交所有者、转为或复制成 Team Bot。需要团队协作时单独创建 Team Bot。现有 Team Bot 可正常发布、下架。单条事实分享须校验来源访问权限、私密标签和目标审批。

部门岗位在创建时被暂存为未发布且私有的 Team Bot。系统管理员或 Team Bot 管理员通过发布接口启用该岗位时，解除暂存的私有标记。会话调用仍须校验有效部门成员资格或受权服务身份。保留手工指定的部门和受限可见性，不能依赖个人助手的任何操作。回归见 [跨 Bot 协作验收](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs)。

| 会话 | MEMORY.md 来源 | 允许改变长期事实的人 |
| --- | --- | --- |
| 个人 Boro 私聊 | 本 Bot 的 Agent 记录，以及精确匹配本人和该 Bot 的 User 记录 | 仅本人。个人偏好可自动学习，也可显式保存、编辑、忘记和导入。其他员工和系统管理员都不能打开他人的私人档案。 |
| Team Bot 私聊 | 仅该 Bot 的已批准 Agent 记录 | 只有系统角色 SystemAdmin 或 TeamBotAdmin。普通成员、仅持有单 Bot 管理权的成员、审批人都没有直接教学权。提案获有权管理员批准后才生效。 |
| 群聊里的 Team Bot | 该 Team Bot 的已批准记录，只读 | 群聊发言不能修改 Team Bot 的长期记忆，包括管理员在群里的发言。 |
| 群聊 Boro | 以 `group_boro:<group_id>` 隔离的群内记录 | 群聊原有的共识更新与群管理权限独立生效。群内记录不能覆盖任何人的个人档案。 |

权限以 [can_edit_memory_by](../../crates/ea-protocol/src/lib.rs)、[会话教学复核](../../crates/ea-gateway/src/continuous_chat.rs) 和服务端 MemoryWritePolicy 为准。Team Bot 的显式指导走受控工具。仅当模型未尝试写入时才允许补充调用，仍须经过相同的权限和工具检查。文档编辑、增删、推广、审批、Dream 和隔离恢复也要检查权限。

## 4. MEMORY.md 的读写约定

**SQLite 的 memories 表是长期事实的唯一来源。** 桌面端的 MEMORY.md 是可以直接编辑的 Markdown 文档，读取和保存都操作同一批记录。禁止在共享项目中写第二份私人明文或通过定时复制来同步。工作区的 `.agent/MEMORY.md` 是单独的项目资料，不能充当私人档案。显式 workspace 记录仍绑定源仓库，便于隔离 worktree 共享项目规则。

- **个人学习**。在已认证的本人私聊执行模式中，成功完成后从本轮直接输入提取可长期使用的偏好。附件、历史摘要、工具输出、其他 Bot 和重放内容都不能成为自动学习的来源。优先用稳定主题识别常见偏好，其他符合条件的候选最多请求一次无工具分类，超时或不确定时跳过。分类器仅可选择原文片段和主题。管理员可在设置中关闭自动学习或全部对话记忆写入。
- **更新与忘记**。同一用户、Bot、主题沿用同一记录 ID。依据来源消息与接收时间防止重复、乱序和已删除事实复活。临时例外不覆盖日常偏好。聊天回执可核对当前值，按已读版本忘记，原聊天记录保留。
- **同步与查询**。[文档存储](../../crates/ea-extensions/src/memory/document.rs) 按作用域取得完整快照。个人文档在 Personal Preferences 段展示 User 记录。旧版导入的 Agent 记录保留原 ID、层级与私密标签。两个导入入口对新私人事实使用相同的用户范围和键。通配用户、工作区和全局记录不能混入此文档。
- **并发编辑**。新建 Team Bot 的预置指令和初始摘要合计为文档 v1。桌面保存时附上读取到的 memory_version。存储事务校验版本，按作用域和键更新差异，无变化则保留原时间和 ID。删除、修改和新增均影响版本。陈旧草稿返回 HTTP 409，客户端保留草稿。旧客户端省略个人段时只编辑 Bot 部分，无版本请求不能修改个人段的事实。文档版本和摘要版本用途不同，不能互换。
- **摘要与召回**。共享摘要只能基于已批准的 Agent 事实生成。压缩摘要、任务进度和模型推断不得自动写入长期记忆。上下文允许按预算择取部分事实，整篇编辑不能沿用召回条数上限。
- **回归入口**。[文档与群聊](../../crates/ea-gateway/tests/group_boro_and_brain_docs.rs) 覆盖角色、自动更新、版本冲突、忘记和禁止个人发布。[导入与审核](../../crates/ea-gateway/tests/soul_memory.rs) 覆盖导入、隔离和摘要。[桌面文档](../../apps/desktop/src/renderer/__tests__/settings-and-permission-layout.test.tsx) 覆盖刷新、保存和冲突时的草稿保护。

## 5. 已替代的历史约定

[早期记忆指南](SOUL_AND_MEMORY_DEV_GUIDE.md) 中的个人 Bot 转团队 Bot、记忆迁移、压缩前自动沉淀和 [群聊指南](GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md) 中按单 Bot Owner 或 Manager 身份授予团队记忆写权限的约定已经废止。历史报告里只允许明确说“记住”的规则仅适用于关闭自动学习且允许对话写入的场景。开发和验收以本文的权限矩阵与当前测试为准。

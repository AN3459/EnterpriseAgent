# 企业协作交付复核与 Rust 测试提速开发指南

> 复核日期为 2026-12-15。验收基线为 `be74b1b320ef4948014e48c01a4a12a4612abff1`，复核开始时本地 HEAD、origin/main 和远端 main 一致。本文承接[原开发指南](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md)、[进度台账](BOT_COLLAB_GUIDE_PROGRESS.md)及[阶段 F 报告](STAGE_F_WORKFLOW_PILOT_AND_FINAL_ACCEPTANCE.md)。遵守 [AGENTS.md](../../AGENTS.md) 和 [开发规范](../../DEVELOPMENT_CONVENTIONS.md)。
>
> **结论为部分通过。** 六个阶段均有提交。连续聊天、岗位工具、独立 Git、协作收件箱、知识审核等已有可测试实现。仍有可复现的队列回归、若干端到端缺口和现场签收项。F 报告记录了两个失败且全量回归在文档测试期间停止，不能据此签署“全部验收通过”。
>
> 本次交付文档、隔离复测及用户单独授权的本机调试产物清理。未改业务代码或构建配置。下文的脚本、命令入口、配置与目标值是后续实施要求。测试提速与产品修复分开提交、分开验收。任何加速都必须保留原失败，不得通过改断言、忽略套件或自动重跑到绿色来缩短耗时。

## 1. 六阶段验收判定

| 阶段与交付记录 | 已实现与证据 | 未通过或仍需证明的部分 |
| --- | --- | --- |
| [B 连续对话](CONTINUOUS_CHAT_STAGE_B_VALIDATION.md) · `8366465` | [桌面发送](../../apps/desktop/src/renderer/app-runtime/index.ts#L1612) 使用稳定消息 ID、同会话发送顺序、附件后台上传和重试。[网关](../../crates/ea-gateway/src/continuous_chat.rs) 已能在回合内消费输入。连续聊天 10 项本次通过 | 旧 Team Bot 判重测试在单测、组测均失败，见 §2。前端失败记录使用进程内 Map，补进程强退后未确认消息的恢复或明确持久化边界。验证迟到的 HTTP 重试与 WS 消息顺序 |
| [A 企业基础](STAGE_A_ENTERPRISE_FOUNDATION_VALIDATION.md) · `e9e20c1` | [启动校验](../../crates/ea-gateway/src/lib.rs#L2778) 已允许满足条件的企业配置，Smoke 增加企业场景。冷会话回复、终态通知和部门管理已有实现 | [沙盒能力](../../crates/ea-sandbox/src/lib.rs#L17) 可返回 `unavailable`，[运行校验](../../crates/ea-gateway/src/lib.rs#L2832) 未明确排除此值，且 [require_sandbox](../../crates/ea-gateway/src/lib.rs#L675) 取决于平台。需统一能力枚举、实际探测与拒绝规则，验证不可用时无法启动受限命令。真实身份提供方、轮换和恢复另验 |
| [C 工具与 Skill](STAGE_C_TOOL_SKILL_GOVERNANCE_VALIDATION.md) · `faadf1f` | 创建页、岗位模板及详情复用工具编辑器。[执行测试](../../crates/ea-gateway/tests/tool_profile_enforcement.rs#L775) 覆盖运行时撤权。已有继承、空集、恢复和模板版本 | [预览](../../crates/ea-gateway/src/tool_profiles.rs#L1444) 按 OpenAI 格式与估算器计算。补实际部署 Provider 的序列化差异、输入用量、缓存命中、任务质量和首响应对照。不得把估算 token 当作硬件实测 |
| [D 工作区与 Git](STAGE_D_MANAGED_GIT_WORKSPACE_VALIDATION.md) · `78067cb` | [仓库准备](../../crates/ea-gateway/src/workspace_provisioner.rs#L294) 已区分本地 Git、文档、项目与旧目录。具备变更预览、多文件发布和审批数据结构 | [部门会话](../../crates/ea-gateway/src/lib.rs#L600) 不注入旧 Hub，而 [Shell 的 Git 中继](../../crates/ea-core/src/tools/shell_pty.rs#L269) 仍从 Hub 取凭据。[测试](../../crates/ea-gateway/tests/managed_git_workspace.rs#L771) 手动组装中继和模拟上游。未证明部门真实 Shell 能完成推送。未见 `pinned_baseline_ref` 在准备项目副本时核验实际源提交。现有 [Seatbelt](../../crates/ea-sandbox/src/seatbelt.rs#L457) 仍广泛允许读取，仅封锁部分路径，不能声称宿主读边界完整 |
| [E 岗位协作](STAGE_E_BOT_COLLAB_SHARED_ARTIFACTS_VALIDATION.md) · `f2758fd` | [四消息联调](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L526) 覆盖工具、追问、版本、忙碌与重启。已实现收件表和定时消费 | [制品写入](../../crates/ea-gateway/src/bot_conversations.rs#L610) 和[会话写入](../../crates/ea-gateway/src/bot_conversations.rs#L1409) 均把项目写成 NULL。[路径查找](../../crates/ea-gateway/src/bot_conversations.rs#L567) 按部门和路径匹配。现有授权不能证明同部门多项目隔离。另有租约、维护排空、通知触发推理问题，见 §3 |
| [F 工作流](STAGE_F_WORKFLOW_PILOT_AND_FINAL_ACCEPTANCE.md) · `be74b1b` | 管理台可发布、运行、取消和重跑流程，支持知识四眼审批、运维指标和备份样例。专项 3 项通过 | [验证条件](../../crates/ea-gateway/src/workflow_host.rs#L983) 从模型输出读取 PR/提交字段和是否强制验证，后者默认关闭。[恢复](../../crates/ea-gateway/src/workflow_host.rs#L1551) 传入空运行 ID，产生新 run。[用例](../../crates/ea-gateway/tests/stage_f_workflow_pilot_e2e.rs#L265) 直接改库模拟运行中，并断言重跑 ID 变化。缺真实在途取消、外部动作去重、受控测试仓 PR 与独立 QA 回执 |

## 2. 先处理可稳定复现的失败

[team_bot_shared_workspace_and_queue.rs 第 437 行](../../crates/ea-gateway/tests/team_bot_shared_workspace_and_queue.rs#L437) 的 `team_bot_replies_to_duplicate_and_notifies_watcher_in_their_own_chat` 在原目录整组、原目录单跑和小目录连续三次单跑都在相同断言失败。小目录后两次墙钟时间约 0.90、0.83 秒。**五次均复现，单靠调整超时、并行度或重试无法解决。**

- 已观察到 Alice 再次提交同主题消息后，测试等到一个 `TurnCompleted`，接着检查 Bob 的快照还有没有活动任务。此时断言失败。[等待器](../../crates/ea-gateway/tests/team_bot_shared_workspace_and_queue.rs#L268) 只数完成事件。[提交助手](../../crates/ea-gateway/tests/team_bot_shared_workspace_and_queue.rs#L200) 发送裸 `user_turn`。[网关分流](../../crates/ea-gateway/src/lib.rs#L1747) 对部门和非部门 Team Bot 的裸消息走不同分支。
- 优先验证旧测试对重复任务独立回执的假设与新协议同会话续接是否冲突。记录原任务 ID、输入 ID、Turn ID、取消原因、订阅者、租约与最终状态，分辨是原任务提前结束、查询投影丢失，还是测试读到了另一条消息的完成事件。当前证据尚不能决定哪一处应改。
- 补三条独立契约。本人续发应进入同一会话，另一位员工提出重复任务应获得受权订阅且不读取私聊，另一位员工的独立请求应按规则等待并最终执行。用有界同步事件控制 HOLD 和放行，按目标 ID 等待。不可删除原有订阅、隐私、FIFO 和结果通知断言。修正后分别在默认、单线程及混合负载下连续复验，保存所有失败。
- [xai-fsnotify 监视器用例](../../vendor/grok-build/xai-fsnotify/src/watcher_tests.rs#L288) 在本机单独运行通过，整组也通过 114/114。原报告失败仍需在混合负载下采集实际 watch 数、初始化和等待时间。不能单凭一次成功判为已修复。

## 3. 上线前的补验与修复

1. **协作范围。** 从可信会话取得项目与任务，在创建、读写、收件、回复、重启、下载与再次分享时一致校验。新唯一键和历史数据升级要处理无项目与同路径冲突。旧记录未经确认不得扩大可见范围。用同一部门、同一员工、相同逻辑路径、两个项目和不同 SHA 验证版本隔离。QA 必须能通过真实工具读取被引用的版本。
2. **投递可靠性。** [收件租约](../../crates/ea-gateway/src/bot_conversations.rs#L37) 是 120 秒，[观察窗口](../../crates/ea-gateway/src/bot_conversations.rs#L1961) 为 300 秒，[重新认领](../../crates/ea-gateway/src/bot_conversations.rs#L2049) 允许过期 processing，提交键还包含租约代次。用稳定业务投递 ID 关联 run，租约独立续期，按目标回合过滤终态。重复认领先查旧结果。模拟执行超过 120 秒、回执前崩溃和排空，验证不会重复执行或误报完成。[后台循环](../../crates/ea-gateway/src/lib.rs#L306) 和 worker 认领前均检查排空。通知、已读和纯结果默认只投递，避免[每条消息都要求回复](../../crates/ea-gateway/src/bot_conversations.rs#L2248)。
3. **工作流。** 服务端按已批准定义指定证据要求，对接变更清单、受控测试、仓库回执和独立验收人。伪造 URL、错误 SHA、缺验证或审批过期均不得成功。区分恢复与重新运行。恢复应复用原日志或显式关联父 run，对已成功的步骤及副作用查账。暂停真实工作中的模拟工具，验证取消、断电、换任与恢复，已创建 PR 不得重复。
4. **Git 与环境。** 为部门身份提供独立的受控中继入口，落实岗位、仓库、动作、授权期限、审批和目标 SHA 校验。测试从桌面建 Bot 到真实工具发起、授权、受控测试仓回执全链路。沙盒不可用时保留安全只读能力，拒绝启动需隔离的进程。补宿主普通私有文件的临时哨兵测试，不能仅验证已列举的敏感目录。
5. **现场签收。** 按上一指南核验企业身份和轮换、双机同机对照、无人登录冷启动、真实远端和 CI、异机恢复 RPO/RTO、100 项样本、60 分钟峰值混合负载与 5～10 人试点。样例配置、模拟 Provider、单机复制数据库及图片记录仅在各自验证范围内有效。


## 4. 原指南第 4 节桌面端逐项复核

检查入口、合约、主进程、运行时和自动化用例。相关文件为 [管理台](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx)、[创建页](../../apps/desktop/src/renderer/views/modals/create-team-bot-modal.tsx)、[详情](../../apps/desktop/src/renderer/views/bot-details-pane.tsx)、[工具编辑器](../../apps/desktop/src/renderer/components/tool-policy-editor.tsx)、[设置](../../apps/desktop/src/renderer/views/modals/settings-modal.tsx)、[例程](../../apps/desktop/src/renderer/views/tabs/automations-tab.tsx)、[IPC](../../apps/desktop/src/main/ipc-handlers/bots.ts) 与[测试目录](../../apps/desktop/src/renderer/__tests__)。下表“补验”表示缺少完整证据，不能仅凭组件或字段存在认定通过。本次没有重做人工视觉矩阵。

| 原清单 | 查到的可用入口 | 后续必须完成的操作或补验 |
| --- | --- | --- |
| 迁移和部署 | 迁移预览、设置页模式与就绪信息 | 旧库升级、依赖不足时的恢复引导及重启生效核对 |
| 组织管理 | 部门、成员、换任及状态操作 | 两管理员同时保存、最后一名负责人、被移除员工缓存失效 |
| 创建与归档 | 创建向导已有 placement、工作区、工具，管理台有 retire | 模板与自定义路径都验证失败回滚、接班及在途任务交接 |
| 工具配置 | 部门、向导与 Bot 详情共享编辑器，已有搜索、继承、治理预览 | 核对每个实际模型请求、运行时收紧和不同权限下的只读原因 |
| Skill | 技能页有版本、岗位、依赖、撤销和恢复 | 结构化输入输出、来源、历史版本回滚及依赖缺失的真实执行 |
| 身份和资源 | 部门服务身份、连接授权及委托 | 实际轮换、有效期和审批影响，不能把连接测试视作真实业务动作 |
| 工作区与项目 | 项目选择、诊断、迁移、变更预览与发布 | [Git 审批 RPC](../../apps/desktop/src/renderer/app-runtime/index.ts#L2422) 已定义，未追到对应 TSX 列表和决定调用。补接发起、批准、撤回、失效和结果 |
| 制品与知识 | 共享版本预览、撤销，部门知识提议、审批与检索 | 共享 IPC 可列举、读版本和撤销，仍需员工发布、受众变更、版本对比、申请权限的完整入口 |
| Leader 与例程 | 详情分诊预览、管理台运行与取消、例程绑定流程 | 补跨时区下一次触发、预算、试运行、通知范围、真实路由和步骤证据联调 |
| 任务跟踪 | 详情能查 run、步骤、审批并取消或恢复 | 重连后定位父子任务和回执，区分工作流恢复与重新运行 |
| 主动通知 | 通知待办、逐项答复、设置页偏好 | 多端去重、过期待办、失效深链以及跨账号未读隔离 |
| 连续对话 | 单一发送入口、后台附件、接收与消费事件 | 修复 §2，补无 ACK 时连续发送与旧端组合 |
| 岗位协作 | 管理台协作策略、详情线程、投递重试和版本预览 | 用同部门不同项目复验收件、读取、撤权和 UI 缓存 |
| 运维 | 新增失败类型、协作统计、存储和磁盘数据 | 复核最老等待、部门口径、上次恢复演练、故障原因和非管理员可见范围 |

应对每行执行真实角色登录、进入、修改、落库、刷新、重启与拒绝路径。F 归档中 12 张截图覆盖不同页面，单一页面的语言、主题与尺寸未覆盖全部组合。后续交付应提供可重跑脚本及每个关键页面的实际组合、失败记录与遗留项。

## 5. 时间到底花在哪里

### 5.1 复测方法

本机为 macOS arm64、8 核、16 GiB，Rust/Cargo 1.91.1。通过 `cargo metadata --locked --no-deps --format-version 1` 统计 70 个成员、150 个标记 test 的 target 和 65 个标记 doctest 的 target。计数含重叠，不能当成已运行用例数。

复测开始时磁盘仅余约 4.5 GiB。为避免又生成一遍依赖，先从本地 Cargo 指纹定位当日已有测试程序，按对应包目录作为 cwd、设置本机回环 NO_PROXY、限制进程执行时间。对 B 和 F 执行“原目录 → 小目录 → 同一小目录 → 原目录”对照。小目录用 macOS `cp -c` 克隆单个二进制并用 `cmp` 核对，保留文件名和测试参数。下表记录从创建进程到退出，包含程序首次启动开销，不含编译、复制和核对。其余目标在小目录单跑用于功能核对。没有以这些历史二进制替代本提交的干净全量编译。正式工具应由 Cargo 返回本轮产物路径。

| 测试程序 | 原目录第一次 | 小目录第一次 | 小目录第二次 | 原目录第二次 | 结果 |
| --- | ---: | ---: | ---: | ---: | --- |
| `stage_f_workflow_pilot_e2e` | 10.45 s | 3.30 s | 1.32 s | 10.56 s | 每次 3/3 |
| `continuous_chat` | 56.27 s | 6.33 s | 1.93 s | 42.38 s | 每次 10/10 |

这证明两组程序在本机对执行位置敏感。并发的桌面复测、文件系统缓存和采样可能影响数值。小目录第二次没有首次启动成本，禁止用最快数字外推整个小时。F 归档记录了证书加载阶段的目录遍历。本次 B 采样命中了 [WorkspaceWatcher::start](../../crates/ea-gateway/src/lib.rs#L326) 等待 FSEvents 初始化。不能把不同等待都算成加密库开销或锁死。禁止通过停用 TLS、系统证书或真实监视器断言加速。

### 5.2 本轮结果及边界

- 六阶段对应的 `stage_a_enterprise_foundation / continuous_chat / tool_profile_enforcement / managed_git_workspace / bot_conversations_shared_artifacts / stage_f_workflow_pilot_e2e` 在小目录分别通过 5、10、2、6、4、3 项，共 30 项。另测工作流宿主 2、主动聊天 3、部门例程 2、持久恢复 13，共 20 项通过。原目录 C 套件额外对照达到 120 秒上限，期间有目录枚举，不能据此判为死锁。停止了后续重复原目录对照。共享队列和监视器结果见 §2。
- 桌面 `npm test` 类型检查、Node 65 项、Vitest 134 项和构建通过。三次 `npm run smoke` 中前两次 default 超时，第三次三个配置均通过。独立临时目录启动 debug daemon 轮询 `/api/health`，default 一次 13.70 秒、enterprise 一次 0.42 秒，均返回 200。样本不同且有冷热差异，不代表企业模式更快。
- [本机启动监督器](../../apps/desktop/src/main/local-exec-health/index.ts#L199) 轮询 40 次、间隔 150 ms。[daemon](../../crates/ea-daemon/src/main.rs#L278) 启动后台服务后才绑定监听端口。分别打点进程创建、数据库打开、监视器、端口、健康、业务就绪和渲染完成。保留真实超时并在失败时输出脱敏阶段和退出原因。若改为先提供健康探针，未就绪时仍须拒绝业务。不得仅延长超时或吞掉初次失败。


## 6. 磁盘基线与一次性清理

**项目目录显示约 175 GB，不代表源码或企业业务数据有这么大。** 本机长期复用同一工作区，`target/debug/deps` 单次枚举得到 635,403 个目录项，墙钟约 141 秒，现场同时有其他 I/O。F 报告当时为 625,666 项。编译特性组合、工具链、测试与样例、历史哈希产物和增量缓存均可能贡献占用。每次运行前再次全盘扫描会引入可观等待。

| 清理前本机目录 | 单独测量值 | 处置边界 |
| --- | ---: | --- |
| `crates`、`vendor`、`docs`、`.git` | 3.8 / 12 / 1.5 / 35 MiB | 源文件、文档与版本历史，保留 |
| `target/debug/incremental`、`target/debug/build` | 15 GiB / 597 MiB | 本地增量和构建脚本产物，属于调试目录 |
| `target/release`、两个 Windows 目标目录 | 3.2 GiB、822 / 72 MiB | 可能涉及发布和跨平台验证，保留 |
| `apps/desktop/node_modules`、`build`、`release` | 486 MiB / 14 MiB / 1.3 GiB | 本次保留 |
| `release`、附件、真实 daemon 数据、用户工作区、全局 Cargo 缓存 | 仓库根 release 约 12 MiB | 均不纳入 Rust 测试清理 |

表内采用 `du` 口径。增量目录和 deps 可能含硬链接，分开统计的数字不可相加。磁盘分配、APFS 共享块、打开的文件、快照和其他进程都会影响最终可用空间。空间报告同时给出单次去重统计、实际磁盘前后差和计量时间。

### 6.1 本轮一次性清理实绩

2026-12-15 经用户授权，核对本仓库真实路径、调试目录身份、Git 跟踪状态和进程占用后，在排他锁内将本仓库旧 `target/debug` 移入同盘隔离目录，用当前 Cargo 的 `clean --offline --locked --profile dev --target-dir <隔离目录>` 清理。独立夹具已先验证命令边界。没有运行整仓无条件清理。旧目录和临时隔离目录均已移除，未重新构建。

- Cargo 报告移除 **697,991** 个文件，累计文件大小 203.6 GiB。这是按路径累计的数值，含共享底层存储的文件，不能用作实际释放量。
- 清理前后同卷可用量分别为 4,928,520,192 和 172,333,936,640 字节。观测净增 **167,405,416,448 字节，约 167.4 GB 或 155.9 GiB**。清理前的深度遍历耗时过长，已中止，不提供虚构的清理前精确目录大小。清理后在根目录执行 `du -sh .` 为 **5.9 GiB**。
- 已核对 `target/release/ea-daemon`、两个 Windows 目标目录及两个 release 交付目录仍在且文件标识与修改时间不变。未清除用户数据、全局依赖缓存或桌面依赖。此前的 debug daemon 随调试产物一并清除。下一次测试需要冷编译，不应为本次文档复核立即重建全部缓存。

### 6.2 可重复的维护方式

1. 新增 `scripts/rust-cache-report.py`，动态读取 Cargo 元数据中的 workspace_root、target_directory、主机平台与活跃 profile。默认只读，快速模式用上次记录加磁盘余量，不在每个测试前遍历超大目录。深度统计仅显式运行或空闲时异步更新。按类型和体积列出前几项，记录 inode 去重、耗时与统计时点。
2. 当指标达到预算时提示并导出清理预览，展示绝对路径、用途、上次使用估计、清理影响、是否会移除桌面 smoke 依赖的 debug daemon。共享 target、自定义路径、目录跳转、符号链接、挂载点、活动构建和运行中的相关服务均要单独核实。拒绝清理源码、跟踪文件、业务数据和其他项目产物。勿按 mtime 逐个挑选 rlib 或哈希文件删除。
3. 普通本地工作区可先执行 `cargo clean --profile dev --locked --offline --dry-run` 评估，再按实际授权执行同一范围。大目录 dry-run 可能很慢，避免逐文件输出。先在当前 Cargo 版本的小型隔离夹具验证范围。参见 [Cargo clean](https://doc.rust-lang.org/cargo/commands/cargo-clean.html)。若需要隔离正在增长的历史目录，确认无构建后在锁内原子更名至同盘专用目录，仅清理已验证的旧目录。中途失败保留定位信息，绝不对新建的 debug 再执行清理。
4. 每次清理后，下次同配置会冷编译。要运行桌面 smoke 时先有计划地 `cargo build --locked -p ea-daemon` 并确认客户端选中它。不要误测旧 release。日常保留一套稳定的开发缓存，禁止每轮 `cargo clean`，不得为每个 Agent 或每次提交创建永久 target 副本。
5. 本机建议从调试产物 30 GiB 或 deps 10 万项预警、60 GiB 或剩余空间低于 15 GiB 时提示维护开始试行。首次干净全量编译后按实际峰值修正。预警仅提示，不自动删除，不降低测试要求。给外置盘或共享 CI 建立各自的预算，先记录磁盘、链路与冷编译开销。

## 7. 分阶段实施测试提速

### T0 先记录基线并隔离故障

**落点**　新增 `scripts/rust-test.py`，在 [Makefile](../../Makefile) 增加便捷入口，兼容现有 `test-rust` 和 PowerShell 下直接运行脚本。工具首次启动只做快速自检。使用标准库按参数数组拉起 Cargo，保留工作目录、环境、退出码和用户过滤参数。输出明文摘要和机器可读记录，不采集密钥、请求正文与企业项目内容。

- 记录提交与脏状态、工具链、平台、profile、特性、target、并行度、筛选范围、测试清单和冷暖状态。区分 Cargo 锁等待、依赖编译、链接、启动至首个用例、执行、退出、文档测试、桌面、重试与总墙钟。没有可靠来源的细分标未知，不得用相加的 CPU 时间冒充墙钟。
- 基线用实际常用的 `cargo test --workspace --locked --jobs 4 --no-fail-fast`。额外用 `--no-run --timings` 定位编译路径，记录产物复用率，单独关注 rustdoc。两次命令会共用缓存，不能将预编译后的第二次运行称为冷跑。参照 [cargo test](https://doc.rust-lang.org/cargo/commands/cargo-test.html)。
- 测试外部监督器监视心跳和最后进展。建议持续 30 秒无进展打印目标、运行时间与活动子进程，60 秒无进展采集一次受控栈和 I/O 摘要。按历史 P95 给进程设硬上限，先对普通定向套件试用 180 秒，耗时较长的 Office、恢复、编译和 doc 任务单独配置。超时仅终止本次进程树，保留日志，返回失败。区分锁等待、正在编译、等待文件事件、外部请求和同步死锁。不能依赖被阻塞线程中的 Tokio 定时器。
- 在测试夹具模拟断网、超时、无输出、非零退出和取消。中断或漏跑时报告 incomplete。工作区中已有失败需原样呈现，单项诊断通过不能覆盖初始结果。

### T1 缩短日常反馈回路

| 开发时点 | 命令示例 | 退出条件 |
| --- | --- | --- |
| 类型与接口迭代 | `cargo check --locked -p ea-gateway --tests -j 4` | 只证明可检查，未执行测试。若 check 未节省时间直接运行下一行 |
| 单一用例 | `cargo test --locked -p ea-gateway --test continuous_chat -- ws_receipts_http_retry_idempotency_and_409_conflict --exact` | 核对确实匹配 1 项，零命中失败 |
| 同时修改协作与队列 | `cargo test --locked -p ea-gateway --test continuous_chat --test team_bot_shared_workspace_and_queue --test bot_conversations_shared_artifacts` | 关联路径共同通过，重用产物 |
| 跨层联调 | 依据变更选择 `ea-protocol`、`ea-core`、`ea-gateway`、`ea-llm`、`ea-sandbox` 及依赖方。桌面执行对应单测 | 验证协议读写、消费者和旧端，不遗漏默认特性以外的必测组合 |
| 阶段交付、提交前及最终签收 | 按仓库规范运行工作区回归及适用的 `npm test`、`npm run smoke` 和视觉矩阵 | 有完整退出状态、测试计数和日志。任何失败、超时或缺失均不得签收 |

实现 `--scope case/related/workspace`。相关测试选择基于 `git diff`、未跟踪文件和 Cargo 反向依赖，补协议、数据库、桌面与 Rust 的显式映射。锁文件、构建脚本、共享配置、vendor 或无法识别的范围扩大验证。多个相关 target 合并成一次 Cargo 请求。避免两个会话同时对同一 target 反复争锁。编译并行度和单个测试二进制内的线程数分别实验，8 核 16 GiB 机器先比较编译 2/4、执行线程 2/4/默认。禁止全局单线程掩盖并发缺陷。阶段性快速反馈不能取代最终回归。


### T2 防止历史产物重新挤满磁盘

先用清理后的同配置建立冷、暖和单文件变更三条基线，再逐项做受控实验。禁止为了试一个编译参数在低剩余空间下复制整套历史 target。保持 Rust 版本、Cargo.lock、features 和测试集合一致。

1. **缩减调试信息。** 在临时环境比较默认值与 `CARGO_PROFILE_TEST_DEBUG=line-tables-only`、`CARGO_PROFILE_TEST_DEBUG=0`。再比较匹配的 dev 配置，确认 `cargo build` 与 `cargo test` 是否因配置分歧生成两套依赖。参考 [Cargo Profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)。保留 debug assertions、溢出检查、panic 和既有测试行为，不启用全局 release 优化。
2. **控制增量缓存。** 本地编辑优先保留增量。独立测一次 `CARGO_INCREMENTAL=0` 在全量验证与三轮典型修改下的空间、编译和链接差异。只在结果支持时为 CI 或专门的验证环境关闭增量。避免在同一开发目录反复切来切去。变更后记录首次重新编译的成本。
3. **统一命令和工具链。** 在根 Cargo.toml 或仓库局部配置落地测量胜出的最小改动。以下是候选，不能未经验证直接设为默认。保留通过环境变量临时恢复完整符号的排障说明。

```toml
[profile.dev]
debug = "line-tables-only"

[profile.test]
debug = "line-tables-only"
```

4. 将 `rust-cache-report`、`rust-test-case`、`rust-test-related` 和 `rust-test-workspace` 接入 Makefile，并在 Windows 给出等价命令。不要改全局 Cargo 配置。若迁移 target，桌面启动器、开发脚本及打包位置必须同时识别，避免运行旧 daemon。系统盘上简单换目录不能减少总容量。
5. **验收。** 清理后跑一次完整冷构建，连续三次无更改重跑，分别修改测试、核心 crate 和协议后还原。记录体积、deps 数、峰值内存、磁盘余量和耗时。无变化重跑不应持续大幅增容或重编大量依赖。候选默认需兼顾调试堆栈和开发反馈，输出选型理由及回退命令。

### T3 在干净基线后再决定是否隔离测试程序

优先验证干净 target 能否消除目录开销。若原位置与小目录已经相近，保留标准 Cargo 路径。若长期积累后差距重新出现，新增可选运行器并实测。不要让生产系统、发行包或普通 `cargo run` 依赖该运行器。

- **优先保留 Cargo 的环境。** 使用本次命令局部的 [Cargo target runner](https://doc.rust-lang.org/cargo/reference/config.html#targettriplerunner) 试点。只处理本机白名单中的测试二进制，其他调用原样透传。尊重用户已有 runner，不能叠加覆盖交叉编译环境。也可用 `cargo test --no-run --message-format=json` 建立实际产物清单，不得从 deps 目录按文件名和修改时间猜测。若手工调度，必须证明 cwd、动态库路径、环境、参数、过滤、输出捕获与退出码等价。
- **只复制程序。** 每次执行使用项目私有、可执行、低文件数的临时目录。优先同盘文件克隆，不支持时评估普通复制成本。保留原名，校验内容、权限与身份。隔离路径不能放回庞大 deps，也不能通过关闭平台安全校验提速。把复制、首次启动、清理时间都算入成本。测量硬链接时单独验证路径语义，不默认有效。失败时保留明确错误或在执行前回退，运行后禁止静默重跑。
- **兼容与清理。** 依赖 `current_exe()`、相对资源、同目录子程序、动态库、进程重启、签名或测试子进程的程序逐一验证。未验证目标沿用标准方式。文档测试单独计数，不可漏掉。临时目录按一次运行设置容量上限，在正常退出、失败、信号、子进程超时和下次启动时清理自身创建的文件，绝不递归删除用户提供的任意路径。
- **对照标准。** 同一提交、同一机器、同一测试集、相同 cwd 和参数，交替顺序运行至少 5 组，报告中位数和区间。分别测小目录首次和复用启动，不比较不同缓存状态的单次最优值。比较用例名、通过/失败/忽略数、退出码、证据和资源占用。选取原队列失败为负对照，修复前必须同样失败，修复后两个路径都要通过。
- **可选 nextest。** 仅在上述基线可复现后试验 [cargo-nextest](https://nexte.st/docs/running/) 的进程隔离和[超时策略](https://nexte.st/docs/features/slow-tests/)。本项目若每次启动都昂贵，独立进程可能放大成本。先比较执行时间、内存和进程数，再决定是否用于开发短测。保留 Cargo 全量和文档测试，默认零重试。远程编译缓存、sccache 仅在编译确为瓶颈且可信缓存条件成立时再评估。

### T4 缩短初始化与全量验证时间

1. 在 `crates/ea-gateway/tests` 用可复用的测试构造器拆分纯存储、注入 LLM、环回 HTTP、真实网络栈、系统文件监视、Git 和 Office 场景。每项测试仍使用自己的临时目录、数据库、身份和端口。复用不可变夹具，不能复用有状态网关污染隔离。用通知、屏障和可控时钟替代固定等待，保留进程外超时。
2. 记录每个用例初始化中系统证书、SQLite、种子数据、监视器注册与关闭的耗时。只需模拟 Provider 的纯逻辑测试不要启动完整后台服务。单独保留真实证书加载、FSEvents、重启和故障注入集成测试。缩减初始化不得改变真实安全策略。
3. 对多次链接相同重依赖的网关集成测试，按领域先合并一小组，核对进程隔离、环境变量、全局状态、同名测试、fixture 相对路径和子进程入口。共享进程会引入争用时保留原边界。变更 `--test` 名称时同步更新脚本与索引。
4. 可在不竞争磁盘和内存时并行运行纯前端验证与 Rust 编译。Electron smoke 必须等待正确 daemon 和客户端构建完成，独占自己的测试端口与临时 profile。在全量跑之前做预检，防止等待一小时才发现 daemon 缺失或旧端口被占。
5. 加入意外空测试集、桌面启动延迟、测试超时、故意失败和中断的负向用例。CI 报告必须同时保存第一次结果和复验结果。全量命令保留 `--no-fail-fast` 收集所有失败，开发短测可按需要尽早退出。

## 8. 如何判断真的提速

| 项目 | 候选目标，非本次实测承诺 |
| --- | --- |
| 单个已编译的常规业务测试 | 热态反馈中位数 ≤ 10 秒，超过时能定位启动或用例阶段 |
| 日常跨模块小改 | 相同任务的相关测试总墙钟中位数比清理前降低至少 50%，记录实际覆盖清单 |
| 完整暖回归 | 同机器同用例集，相对正式基线中位数降低至少 40%。若基线确为 60 分钟，对应 36 分钟以内。冷编译单独计量 |
| 空间 | 干净构建后至少三轮修改和验证，报告峰值、稳态、增长率和预警有效性。不得用每次清理换取容量指标 |
| 正确性 | 所有原必测用例、doc、故障注入和授权隔离仍有记录。无静默跳过、假通过、丢失退出码或残留进程 |
| 运维 | 在受控夹具验证清理预览、并发占用拒绝、权限不足、低磁盘、中断和恢复。工作区、真实数据、全局缓存和 release 不受影响 |

建议按 T0、T1、T2、T3、T4 顺序提交独立变更。T3 及额外工具未达到置信要求时保留实验记录并沿用标准执行。输出 `docs/dev-guides/RUST_TEST_PERFORMANCE_VALIDATION.md`，附硬件、工具版本、完整命令、时间分解、空间变化、失败清单、回退方式及原指南 §4 未闭环事项。不要把一次性清理释放的空间计入长期编译配置收益。


## 9. 新会话完整实施提示词

```text
请在 EnterpriseAgent 仓库完整实施 docs/dev-guides/ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md 全文，先读 AGENTS.md、DEVELOPMENT_CONVENTIONS.md、原协作指南及六阶段记录。按实际 HEAD 复核，保留他人的改动。

先记录测试和空间基线，复现队列第 437 行失败、监视器和桌面启动超时。逐项完成第 1～4 节的产品修复与 14 类桌面补验，覆盖连续对话和判重、企业沙盒、工具治理、部门 Git、按项目共享、消息恢复、工作流证据及防重复执行。再按第 5～8 节落实磁盘预算、只读盘点、T0～T4 分层测试、超时诊断、编译配置和实测选型。产品修复与测试优化分开提交。已有一次性清理授权不延续到新会话，不自动删除缓存、发布版或用户数据。

必须交付实际实现和验证记录。保持全量回归与文档测试，不得跳过失败、降低断言或仅延长超时。对同一测试集测冷暖耗时、空间、首次失败和退出码。按仓库要求跑 Rust、桌面、Smoke 和三语视觉检查。需要真实企业账号、受控远端或硬件的部分如实列为现场待验，不得伪造。按约定提交并推送，汇报各阶段证据、剩余风险和回退方法，交付文档时附覆盖全篇的下一会话提示词。
```

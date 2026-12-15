# Mac mini 专用执行机、Bot 权限与 Computer Use 增量开发指南

设计日期 2026-12-15 · EnterpriseAgent 基线 `c6e6a3f` · 本地 Codex 基线 `4e3df4509be64b0a549ad16947a1ee2636c601d7` · 状态为待实施、待真机验收。

## 1. 推荐决策和使用体验

**让管理员一次授权一类工作，让 Bot 自主完成其中的连续操作。整台 Mac 同一时刻只有一个前台操作者。** 把 Mac mini 作为部门的专用工作机，运行现有守护进程、本机应用、隔离浏览器和桌面执行器。Mac Studio 可继续只做局域网推理。员工在原来的聊天窗口交办任务，无需选机器、排队方式或点击模式。模型部署在同机时也用同一套接口。

以“取本周质量报表，整理成 PPT，交给 Leader 核对并通知团队”为首个贯通场景。

1. 开发 Bot 在工作区跑受控测试，数据 Bot 在隔离浏览器登录已绑定的报表站点下载数据。两个任务都不申请物理桌面。
2. 办公 Bot 复用 Office 工具生成草稿。遇到只能在 Keynote 中完成的排版时，自动取得桌面，打开本次任务的副本，调整、导出、核对页数和文件摘要，交还桌面。管理员在上岗时已授权这类操作，过程中没有逐次确认。
3. 另一个 QA Bot 如果同时要求操作原生应用，会看到等待状态，不能旁观上一个窗口。它仍能在独立任务里运行 API 测试。员工可以照常补发“只输出前三页”，旧动作在下一步前失效。
4. Leader 收到共享产物的项目、逻辑路径、版本和摘要，自行按权限读取。需要用部门身份发给外部人员时，展示收件范围和附件摘要并走审批。接收方不能继承发送方的登录态、屏幕或批准记录。

**容量假设**。一台 mini 先服务一个可信部门、一个专用标准用户和一个活动控制台。部门保留一个可对外的服务身份，Bot 继续是可增删的逻辑岗位。无需给每个 Bot 建 macOS、AD 或邮箱账号。应用能以登录用户身份读取或发送的数据属于该信任域，窗口过滤无法提供强租户隔离。不同密级、互不信任的部门、任意外来代码和需要真正并行的前台操作应分给独立虚拟机或其他 mini。不同显示器、不同 Space、多个桌面进程都不增加本机前台容量。

沿用[部门 Leader、服务身份与推理调度](DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md)、[连续对话、共享产物与 Git](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md)、[部署与安装](MAC_MINI_DAEMON_AND_CLIENT_INSTALLER_DEV_GUIDE.md)和[分层测试](ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md)。本次新增的是一个可调度的执行资源和与之配套的权限。个人 Agent 保持现有开关状态。以下新增模块、时限、接口均为开发目标，数值供试点校准。

## 2. 源码对照与适用边界

### 2.1 本地 Codex CLI

在 `/Users/zhangchenhao/Documents/Gemini/OSS/codex` 读取上述提交。下表相对路径从该目录的 `codex-rs/` 起算。复核版本用 `git -C ../OSS/codex rev-parse HEAD`。不要引入本机绝对路径依赖，也不要修改参考仓库。

| 已核对的文件和符号 | 观察结果 | 在本项目中的用法 |
| --- | --- | --- |
| `config/src/computer_use.rs`、`computer_use_tests.rs` | `ComputerUseConfigToml` 支持默认访问和 macOS bundle ID 映射。测试有默认 deny 加 Safari 例外的往返样例 | 区分未配置、明确禁止和例外。应用选择器存 bundle ID，并额外验证签名和当前进程 |
| `config/src/browser_computer_use_requirements.rs`、`config/src/requirements_layers/stack.rs` | 管理要求含全局开关、锁屏、持久批准和应用策略。浏览器独立区分 origin、上传、下载、CDP 和授权寿命，记录配置来源 | 把管理员上限与岗位选择分开，展示每条规则的来源。本期固定禁止锁屏操作和无限期的人工放行 |
| `core-plugins/src/discoverable.rs`、`app-server-protocol/src/protocol/v2/computer_use_config.rs` | 可发现插件含 `computer-use@openai-bundled`，配置有协议投影 | 客户端显示能力与状态，执行端独立安装、协商协议版本。插件名称不能证明驱动已安装 |
| `core/src/mcp_tool_call.rs` 的 `build_confirmation_policies_request_meta`、`with_mcp_tool_call_ids_meta` | 为适用的 REPL 连接器按发起步骤携带确认策略和调用标识 | 按步骤绑定请求、主体、动作和策略快照。服务端即时撤权仍优先 |
| `core/src/session/mcp.rs` 的 `user_cua_execution`、`GuardianScope::ComputerUse`，以及 `core/src/session/step_activation.rs` | 普通预检与敏感请求分开，按环境解析权限，模型切换检查审查要求 | 已准入的普通操作自动执行。越过数据边界的动作另行判定，不能从其他机器、模型或上游 Bot 继承授权 |
| `app-server-protocol/src/turn_metadata_extractors/tool_cards.rs`、`tui/src/history_cell/computer_activity.rs` 和同目录测试 | `computerUse` 表达应用上下文。`ComputerActivityCell` 按调用 ID 去重、保留顺序，支持完成事件回放和中断 | 在聊天中折叠连续操作，保留失败点、时序和可验证结果，重连只重放展示事件 |

在该版本的跟踪文件里检索了 `computer_use`、`computerUse`、`AXUIElement`、`SCContentFilter` 和 `CGEventPost`。可核查上述配置、调用、审批与展示，未找到可直接移植的一整套 macOS 原生执行器或跨 Bot 主机排他调度。后文的 Swift 驱动、主机租约与恢复协议由 EnterpriseAgent 自行实现。配置中存在某个字段也不能证明本机已具备对应的系统能力。

### 2.2 EnterpriseAgent 的修改起点

| 现状与证据 | 必须处理的具体缺口 |
| --- | --- |
| [部署脚本](../../deploy/mac-mini-daemon.sh) 当前用 `gui/$(id -u)` 注册用户 LaunchAgent，脚本也提示无人值守场景另设低权限 LaunchDaemon。[示例配置](../../deploy/enterprise.example.toml) 开启 `strict_ask`，推理并发为 1 | 分开报告后台可用、桌面已登录、应用可控和视觉模型可用。不得假定机器开机即可点击 |
| [协议](../../crates/ea-protocol/src/lib.rs) 的 `AgentMode`、`SecurityPreset` 与 [Sentinel](../../crates/ea-policy/src/lib.rs) 控制执行模式、文件、Shell、出站及连接器决策 | 保留既有预设含义。`FullAuto` 不能自动取得桌面，切到自主桌面也不能改变仓库或出站权限 |
| [工具模板](../../crates/ea-gateway/src/tool_profiles.rs) 的 `resolve_live_allowed_tools`、`resolve_session_tool_config`、`build_session_tool_authz` 组合固定列表与实时检查。[工具目录](../../crates/ea-core/src/context.rs) 中 `select_tool_definitions(None)` 返回全部，继承无上限也可能枚举整个目录 | 直接往静态表追加工具会让旧会话或无模板岗位意外看到新能力。引入需显式启用的工具组，补齐预览、恢复和调用路径 |
| [批处理](../../crates/ea-core/src/tools/mod.rs) 每批新建 `RwLock`，写调用执行前查 `pending_input_check`。[本地注册表](../../crates/ea-core/src/tools/registry.rs) 还可直接调 `execute_tool_dispatch`。[MCP](../../crates/ea-core/src/tools/mcp_tools.rs) 对 `use_tool` 有二次检查 | 批锁无法协调两批或两个 Bot。权威检查放到共享执行端，补本地 transport、MCP 和后台入口。截图也须独占 |
| [Bot 队列](../../crates/ea-gateway/src/team_bot_queue.rs) 按 Bot 组织。[执行表](../../crates/ea-gateway/src/execution.sql) 按 lane 唯一，[claim](../../crates/ea-gateway/src/execution_store.rs) 使用长任务租约。[推理调度](../../crates/ea-llm/src/scheduler.rs) 单独控制模型 | 新建短期主机租约，保留任务归属与推理配额，三者不可混用 |
| [审批](../../crates/ea-gateway/src/run_approvals.rs) 校验业务租约与作用域，[重启恢复](../../crates/ea-gateway/src/recovery.rs) 会重放可运行的队列项 | 审批释放屏幕但保留业务校验。重放任务前先对账外部副作用，禁止重放点击 |
| [会话执行](../../crates/ea-core/src/session.rs) 将工具图片聚合为 Office preview 写入 history，工具成功判断还依赖输出前缀 | 独立处理短期屏幕证据和显式状态码。避免截图、AX 文本、输入参数进入持久上下文或误报成功 |
| [工作区](../../crates/ea-gateway/src/workspace_provisioner.rs)、[Seatbelt](../../crates/ea-sandbox/src/seatbelt.rs)、[部门身份](../../crates/ea-gateway/src/identities.rs) 和 [Git 中继](../../crates/ea-sandbox/src/git_relay.rs) 已划分边界 | 增加授权应用和文件交接能力，防止 GUI 中的终端、打开文件、插件或浏览器绕开原有边界 |

## 3. 运行结构与能力选择

```text
员工客户端 / Leader / 定时任务 / Bot 收件箱
                 ↓ 已认证的业务请求
ea-gateway  权限解析 → ExecutionStore → 审批、调度、证据、撤销
                 ↓ 注入可信的运行上下文
ea-core     选择结构化工具 → 隔离浏览器 → 必要时申请原生桌面
             ↓                 ↓                    ↓
      现有工作区与连接器    独立浏览器进程        本机受认证 IPC
                                                      ↓
                                 EA Desktop Bridge.app  单一控制台执行器
                                     AX / 受限窗口截屏 / 有界输入
                 ↘ ea-llm  原有推理队列 → 已准入的本地或局域网模型
```

| 优先级 | 执行方式 | 并发与边界 |
| --- | --- | --- |
| 1 | 文件、Office、Git、部门连接器、已有 MCP 结构化动作 | 可并行，遵守原项目锁、身份、出站与审批。发送、发布和提交优先走能返回业务回执的接口 |
| 2 | 新增无头浏览器，适合内部站点、下载、表单和端到端验证 | 每个授权上下文独立进程、配置目录、下载暂存区和网络限制。默认全机 2 个槽，按资源调节。不连接员工现有浏览器或共享调试端口 |
| 3 | 原生应用，优先通过辅助功能树定位窗口、控件和动作 | 首版所有原生操作均受同一主机租约约束，包含启动应用、只读检查、移动窗口和模态框 |
| 4 | 窗口裁剪图加受控点击、滚动、拖动和文本输入 | 仅在目标可验证、允许视觉且输入监测正常时使用。首次试点限定可逆、低影响界面。不能识别结果时转人工 |

服务端按任务意图和可用性路由。接口因权限拒绝时返回统一原因，禁止改走 GUI 完成同一越权动作。只有能力缺失、格式不支持等可恢复原因允许换通道，换通道前重做目标、账号、数据流与风险检查。已发生动作先查回执。原生浏览器不能可靠验证当前站点、重定向或实际上传目标时禁用该路径。

**首批新增工程目录**。在根 `Cargo.toml` 注册 `crates/ea-computer`，依赖协议和通用库，提供 `DesktopDriver`、`BrowserDriver`、`FakeDesktop`、命令包及 IPC 客户端。网关拥有策略与数据库，向 core 注入可取消的调用接口，core 不依赖 gateway。新增 `apps/mac-bridge/` Swift 工程，产出独立签名的菜单栏应用和单测 target。新增 `workers/browser/` 固定版本的无头浏览器 worker，用 Playwright 的受限接口，由本地进程管道通讯。其他平台可构建 fake 和客户端，原生驱动报告 `unsupported_platform`。禁止将控制原语暴露为面向局域网的 HTTP、WebSocket 或通用 MCP 入口。

## 4. 权限模型与管理员配置

### 4.1 三个独立设置

| 面向管理员的设置 | 决定什么 | 默认值 |
| --- | --- | --- |
| 工作环境 | 允许在哪台设备、哪个部门账号、哪些项目和应用中工作 | 现有工作区。新机器必须由系统管理员登记、启用并指定信任域 |
| 可用能力 | 暴露哪些工具，哪些资源能读、改、导出、发送 | 继承岗位模板，新桌面能力显式开启。Bot 管理员只能在授权上限内收窄 |
| 自主程度 | 范围内的动作是否需要人工确认 | 原工具保留原预设。新环境提供“仅观察”“逐项确认”“专用 Mac 自主工作”，支持一键套用 |

“专用 Mac 自主工作”是试点推荐项。管理员在同一面板选机器、应用、工作目录、站点、身份与允许的业务动作。默认可自主启动已批准的应用、读写任务副本、制作草稿、预览、导出、执行批准的开发任务和测试。可按模板长期授权限定站点下载、指定测试环境写入或指定仓库创建草稿 PR。模板明确主体、目标、范围、有效期、额度和回执类型，可随时撤销。选择时展示与当前设置的差异，包括需要保留的人工节点。

旧的 `AutoSafe / StrictAsk / FullAuto` 继续作用于既有工具。桌面动作独立计算自主程度，企业级强制逐项确认优先。把同一次业务操作的多个审批原因合并展示，但各项约束仍需满足。只读观察限定已获准且可定位的任务窗口，不得为了观察而启动、聚焦、滚动或更改状态。Plan、Viewer、未认证来源及缺失业务归属的 run 都不得调用实时桌面，只能看有权访问的已有脱敏结果。

### 4.2 权限决策顺序

在 `crates/ea-policy/src/computer.rs` 新增无 I/O 的 `evaluate_computer_action(context, target, effect) -> Decision`。授权上下文由 gateway 从实时记录构造，包含人类请求者或例程服务主体、Bot、委派链、角色、部门、项目、会话、run、机器、账号、策略版本、输入版本和数据等级。模型只交目标别名、动作和参数。

1. 校验调用者操作权、Bot 在职及成员关系、任务归属、业务租约、取消标志、模式、预算和机器信任域。转交任务时重新解析接收方与原请求的授权交集。允许 Leader 通过预授权业务流程以部门身份执行指定动作，不能通过聊天文字扩大委派范围。
2. 按企业上限、主机上限、部门岗位、Bot 绑定、项目、会话固定工具及本次任务限制取交集。显式拒绝优先，缺失任何必需授权、策略解析失败或字段未知均关闭对应能力。未配置可选收窄项才继承。显式空列表代表零项。收窄立即生效，放宽等待新会话或明确重建工具快照。
3. 分别计算应用、目标账号、动作、来源文件、去向、数据等级、时间及额度。使用签名校验过的应用标识、可信适配器产生的业务对象 ID 或规范化 origin。应用名称、窗口标题、截图文案和模型自报的风险均不能单独授权。
4. 输出 `allow / ask / handoff / deny`，附 `reason_code, matched_rule_ids, effective_revision, allowed_alternatives`。服务端保存决策摘要。每次取证、执行、交付和恢复复核当前策略。设备健康状态单独返回，避免把缺少系统权限误判为员工无权。
5. 统一登记 `effect`，如读取任务文件、修改副本、下载、上传、对外发送、发布、破坏性变更。对相同目标应用同一业务规则。高影响动作必须由能识别对象、确认目标并读回结果的适配器执行。通用像素点击无法可靠推断业务语义，限定在测试应用或无发布能力的专用账号内。无法证明安全时交接给人。

| 动作 | 专用机自主模式下的默认行为 |
| --- | --- |
| 任务窗口检查、可逆编辑、导出至暂存区、受控测试 | 自动。每个业务步骤限时、限量，超限返回原因 |
| 读取或下载批准站点的数据 | 校验账号、origin、数据等级、文件类型和大小后自动。上传另设规则 |
| 部门内部发送或向测试系统提交 | 只有匹配已批准模板、范围和额度时自动，否则对确切目标申请一次批准 |
| 对外发送、生产发布、覆盖原件、删除、提交不可逆表单 | 默认逐次批准并要求可核实回执。未授权目标直接拒绝。无法可靠识别目标转人工 |
| 登录、MFA、密码、支付确认、系统隐私授权 | 暂停、停止观察、交给获授权的人。人完成后显式归还并重新定位 |
| 改系统权限、读钥匙串、控制其他用户、打开通用终端或脚本编辑器、擅改守护进程 | 禁止由桌面工具执行。软件安装和机器运维由独立的 IT 流程管理 |

### 4.3 实际落库与预览样例

沿用 `tool_profiles.rs/.sql` 的岗位版本和 Bot 绑定模式，新增不可变 `computer_policy_revisions` 与 `computer_policy_bindings`，存作用域、父版本、操作者、变更原因、时间、有效期和规则。用规范化组合摘要表示所有祖先版本，写入时带 `expected_revision`，冲突返回 409 和差异。工具和环境配置通过同一事务发布或先写不可见草案再切换单一激活版本，禁止出现短暂的超额权限。

以下为一个岗位草案示例，ID 和站点是占位值。Keynote 允许处理隔离的任务副本，实际应用签名从已登记的设备清单解析。

```json
{
  "scope": {"department_id":"design","job_code":"office","project_ids":["release"]},
  "host_pool":"design-mini",
  "mode":"dedicated_auto",
  "capabilities":["browser_task","computer_observe","computer_act"],
  "default_app_access":"deny",
  "apps":[{"bundle_id":"com.apple.iWork.Keynote","signing_rule_ref":"installed-keynote","actions":["open_copy","inspect","edit_copy","export"]}],
  "origins":[{"origin":"https://reports.example.test","identity_ref":"reports-reader","read":true,"download":true,"upload":false}],
  "file_scopes":["task_inbox","task_outbox"],
  "vision":"approved_lan_only",
  "external_send":"ask",
  "limits":{"max_steps":40,"max_foreground_seconds":180,"max_download_mib":50}
}
```

预览同一动作时显示“岗位允许导出 → 项目允许写入 release → 当前任务文件可写 → 自动执行”，或“机器未授权 PPT 应用，选择 Keynote 或联系系统管理员”。`external_send=ask` 仅定义命中授权后的门槛，不授予发送权限。严禁提供“管理员跳过全部规则”的隐藏开关。

### 4.4 旧工具与侧路

- 在 [context.rs](../../crates/ea-core/src/context.rs) 区分可供管理员选择的全量目录和默认会话工具。新增 `requires_explicit_capability` 元数据。修复 `None`、无模板继承、`legacy_full`、历史 pin、预览、环境迁移和恢复的投影。旧会话的 Block 0 顺序与字节保持，临时窗口和设备状态放动态部分。
- 在 `ea-core/src/tools/{mod,registry,mcp_tools,shell_pty}.rs` 共用最终授权调用。桌面工具使用严格参数解析，不用宽松字符串转型。检查间接工具真实 server 和 tool、继承来源和语义。未经准入的第三方插件不得操作本机桌面。例程、Workflow、Bot 消息、子任务也要有可追溯 run。
- 工作区里的 Shell、PTY、构建脚本和 MCP 子进程保持隔离，禁止连接 Bridge、使用用户桌面会话控制入口、读取浏览器配置、执行器密钥或调度库。验证 [Seatbelt](../../crates/ea-sandbox/src/seatbelt.rs) 和 [出站桥](../../crates/ea-sandbox/src/egress.rs) 的实际效果。隔离能力不足时禁用该组合或迁移到独立执行用户或 VM。专用机可通过签名工具链、预热依赖和限定构建目录扩大开发能力，无需把宿主登录用户的全部权限传给仓库代码。
- GUI 应用不自动继承 Shell 的文件、网络限制。应用可通过自身同步服务外发数据。首批只准入经过验证的应用和专用账号，清理个人云盘、全局同步、最近文件、通知预览、插件及自动运行宏。需要强制限制的网络必须在受管网络或隔离环境落实。无法限制的应用不得处理超出其可信等级的数据。

## 5. macOS 执行器、部署与机器生命周期

### 5.1 组件与安装

保留 [现有打包入口](../../deploy/pack-daemon-bundle.sh)、[安装脚本](../../deploy/mac-mini-daemon.sh) 和 [守护进程诊断](../../crates/ea-daemon/src/main.rs)。试点使用专用标准用户登录，守护进程沿用当前用户 LaunchAgent，独立的签名 `EA Desktop Bridge.app` 在该用户图形会话中运行。需要注销后仍服务 API 的部署，另提供低权限系统 LaunchDaemon 模式和专用用户 LaunchAgent，二者通过受认证的本机通道连接。系统服务与用户会话的职责划分见 [Apple 关于后台服务与用户代理的说明](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/DesigningDaemons.html)。

1. 新增 `deploy/mac-bridge.sh` 和独立的 LaunchAgent 描述。支持 `install/status/doctor/drain/upgrade/restart/uninstall`。打包校验签名、版本与协议，生产分发记录签名和公证验证。默认关闭，安装后由本机管理员配对并绑定唯一主机 ID、GUI 用户和部门。开发签名与生产注册分离。
2. 首选由受信服务发布 XPC 端点，Bridge 主动连接，双向校验签名、对端身份、UID 和活动会话。Rust 侧通过最小原生适配层通信。按目标系统版本验证 [NSXPCConnection 对端签名要求](https://developer.apple.com/documentation/foundation/nsxpcconnection/setcodesigningrequirement%28_%3A%29)。系统服务模式需实测跨登录域发现和鉴权，不能依赖用户域服务从系统域可见。拒绝未签名替代程序、旧协议和重复实例。
3. 设备注册密钥由受信任进程保管。连接挑战应答并协商临时密钥，命令包绑定连接随机数、机器、会话代次、单调序号、动作摘要与过期时间。更换主机、恢复备份、克隆磁盘、切换用户时重新登记或建立新代次。旧令牌不得恢复。
4. Bridge 仅接受结构化指令，内置应用清单、窗口绑定、输入守卫、急停、清理和最小本地回执日志。禁止任意代码、任意文件路径、可执行脚本及远程坐标流。安装包、配置、日志、IPC 和令牌均在任务工作区外。
5. 更新流程先停发租约，再等待短动作完成、核对未知结果、清空上下文、关停旧 Bridge、换包、重检权限和回归测试。卸载注销主机和服务，提示本机人员复核系统授权。保留业务库和审计，删除临时图像、临时浏览器资料及过期密钥。

### 5.2 权限与健康探测

只对实际调用系统 API 的稳定签名组件申请所需权限。禁止让员工 Electron、通用终端或所有 Bot 分别获得系统控制权。各授权项独立诊断，按 [Apple PPPC 管理项](https://support.apple.com/en-euro/guide/deployment/dep38df53c2a/1/web/1.0) 核实企业设备的可管理范围，不能承诺 MDM 可静默开启每一项。

| 能力 | 真机探测和处理 |
| --- | --- |
| 辅助功能 | 通过 [AXIsProcessTrustedWithOptions](https://developer.apple.com/documentation/applicationservices/1459186-axisprocesstrustedwithoptions?language=objc) 静默检查，再对自有测试窗口读取并执行无害动作。仅安装向导中的人工点击可触发请求 |
| 窗口取图 | 用 [ScreenCaptureKit 的 SCContentFilter](https://developer.apple.com/documentation/screencapturekit/sccontentfilter) 限定单个已授权窗口，实测目标窗口内容与遮挡。默认不抓音频和全屏。失败时退回能验证的 AX 操作 |
| 受控输入与人工检测 | 用 [Quartz Event Services](https://developer.apple.com/documentation/coregraphics/quartz-event-services) 实测事件投递与监听可用性。只识别输入来源和活动时间，不保存按键。监测失效时立即停止自动交互 |
| 应用自动化 | 特定适配器确需 Apple Events 才按发送方与目标逐项申请，默认关闭。无全盘访问依赖，不发起系统安全设置操作 |

`doctor` 输出版本、主机 ID、活动图形会话、锁定状态可信度、显示器和坐标映射、应用签名与账号、各项权限实测、输入监测、网络策略、受信视觉端点、最近心跳和恢复建议。状态包括 `offline / no_console / locked / no_display / permission_missing / ready / busy / human_owned / draining / quarantined`。锁屏、切换用户、注销、睡眠、显示拓扑改变、TCC 撤回或心跳丢失立即停止相关动作。无法判定会话安全状态时停用前台能力。

无显示器的 mini 须先在目标系统验证可用显示环境、分辨率和唤醒行为。若无法创建稳定 GUI，继续提供可用的后台能力，报告需要运维处理。重启或 FileVault 解锁需要本机人员时明确提示。不要保存登录密码、自动解除锁屏、关闭系统安全设置或保证无人干预即可恢复 GUI。

## 6. 多 Bot 调度、接管与恢复

### 6.1 资源归属

在 `ea-gateway/src/desktop_scheduler.rs` 实现持久等待队列，在 `apps/mac-bridge/Sources/ConsoleOwner.swift` 实现唯一的本机前台执行者。系统按注册的物理 `host_id` 排他，控制台会话是失效条件，不能作为新增并发槽。Bridge 还需持有全机唯一的本地执行权，绑定允许的 UID 和活动图形会话，跨进程重复启动也不能有第二个输入源。多机优先选有目标应用、身份和上次检查点的健康机器，不能把进行中的窗口句柄迁往其他主机。

| 资源 | 谁负责 | 释放时点 |
| --- | --- | --- |
| 业务 lane | 现有 ExecutionStore，校验 run、owner、lease_epoch 和截止时间 | 沿用状态机。等待桌面是 running 下的子状态，限定最长等待，不占数据库事务、线程、模型票据或工作区互斥锁 |
| 推理票据 | 现有 ScheduledLlmClient | 模型调用完成即还。排桌面或等审批时不得占用 |
| 浏览器槽位 | 浏览器池，按主机与授权上下文隔离 | 空闲、超时、撤权、切换账号或任务结束即销毁。需要系统弹窗则先保存检查点、释放槽位，再申请桌面 |
| 前台租约 | 网关负责排队，Bridge 负责实际排他与本地截止 | 观察和短动作结束尽快交还，切换 Bot、等待人工、子任务、长计算、超时或异常时必须释放或隔离 |
| 文档与账号写权 | 单对象版本、预期摘要、服务回执与提交时的短事务 | 工作副本分开，最终写回比较版本。即使两个浏览器完全隔离，也不能同时覆盖同一对象 |

首版不新增全局业务 `RunState`。按 [执行表触发器](../../crates/ea-gateway/src/execution.sql) 的实际行为，`waiting_approval` 保留业务租约，`waiting_input` 会释放它。保持现有审批语义，不因归还桌面清空 `queue_entries.lease_epoch`。人工接管需长时间等待时保存业务检查点，走 `WaitingInput`，明确实现重新入队、重新 claim 与授权复核。达到 run 截止或业务租约失效就结束旧请求，不能靠续桌面租约延长任务。禁止持有桌面等待另一个 Bot 或子 run。

### 6.2 表、状态及发放协议

在 `ea-gateway/src/desktop.sql` 增加下列表，由 `ExecutionStore` 在同一 SQLite 库执行带版本的迁移。与其他数据库的读取通过版本重验协调，不假设跨库原子事务。时间戳用于恢复和观测，本机强制截止用单调时钟，睡眠唤醒直接作废。

| 表 | 最少列和约束 |
| --- | --- |
| `desktop_hosts` | `host_id PK, trust_domain, registration_id UNIQUE, bridge_instance, console_generation, epoch, state, policy_digest, last_seen_ms, revision` |
| `desktop_requests` | `request_id PK, run_id FK, business_epoch, segment_id, agent_id, principal_id, host_pool, priority, queued_ms, deadline_ms, state, checkpoint_ref`，唯一 `(run_id,segment_id)` |
| `desktop_leases` | `host_id PK, epoch, request_id UNIQUE, bridge_instance, console_generation, grant_nonce, input_revision, policy_digest, expires_ms, phase`，每台主机至多一行。epoch 从 hosts 单调递增，不随删行归零 |
| `desktop_actions` | `action_id PK, effect_key UNIQUE, run_id, request_id, host_id, epoch, seq, intent_digest, precondition_digest, state, receipt_ref, updated_ms`，唯一 `(host_id,epoch,seq)`。另记批准标识和结果类别 |
| `desktop_events` | `event_id PK, run_id, event_seq, action_id, kind, reason_code, safe_payload, at_ms`，唯一 `(run_id,event_seq)`，按请求与主机时间建索引，只存安全投影 |

```text
request: queued → reserving → active → releasing → completed
                     ↓           ↓           ↓
                cancelled    yielded      quarantined
                               ↓
                  checkpoint → 新 segment 再排队
host: ready → reserving → busy → cleaning → ready
          任意阶段 → human_owned / offline / quarantined → 复检后 ready
```

1. 用 `BEGIN IMMEDIATE` 和版本比较挑选一个请求，复核业务租约、请求状态、主机代次及空闲，递增 epoch、写 reserving，提交后才发 IPC。并发竞争失败者回到队列。禁止跨 IPC 或模型调用持有 DB 锁。
2. Bridge 只在本地空闲、权限健康且确认同一连接、控制台和递增代次时接受 grant，生成租约随机数并启动本机计时。ACK 后网关条件更新 active。ACK 丢失先查询原请求，未确认释放前主机不得再分配。
3. 每个动作携带 `host_id + bridge_instance + console_generation + epoch + grant_nonce + seq` 和不可变任务标识。Bridge 在串行执行队列上紧邻实际系统调用复查，验证新鲜的一次性授权、输入版本、观察版本和截止。拒绝旧序号、旧实例、跨 run 句柄。重复请求只返回原回执，不再次发入力事件。
4. 正常交还时先停止接受新命令，完成或停止当前有界动作，核对回执，释放模拟按键和鼠标按钮、关闭所属临时窗口、清理剪贴板与句柄并报告结果。确认清理成功再置 ready。存在未保存内容、未知模态框、后台异步导出未结束或窗口归属不清，进入隔离，禁止下一位看到旧内容。人工已接管时停止自动清理窗口，交由本人确认。
5. 本机超时、断连或异常优先停止。网关租约过期只表示原持有者失效，不能单靠时间推断桌面已安全。重连需重新握手、核对最后动作和清理状态，旧 Bridge、旧数据库快照的命令全部无效。值班人员可以排空、隔离和重新登记，不能强制并发发放。

### 6.3 减少占用与饥饿

- 试点参数为心跳 2 秒、软租期 8 秒、每段最多 20 秒或 6 个动作、单动作目标 2 秒内、排队上限 120 秒。心跳只续到段上限，长导出拆成启动和轮询。清理时间独立计账，超时 5 秒进入隔离。超额任务保存检查点，对可替代任务提示使用后台方式。
- 先按信任域和机器能力筛选，交互、普通、例程三类按 4∶2∶1 轮转，类内按请求人和 Bot 公平轮转，同一主体 FIFO。每 30 秒提升一档，达到最高档按最早入队优先。每个 run 最多一个待领请求。人类急停永远优先。高优先级工作等到安全边界再切换，不能在拖拽、输入或提交中途抢占。
- 一次短观察后，如果已有下一条可验证的结构化指令就执行并复核。等待模型时默认归还屏幕。仅当无竞争者且预计 2 秒内可返回才允许短暂保留，一有竞争立即在安全点交还。模型超时不续占。重新取得后重看窗口并比对业务锚点，旧坐标和 AX 句柄一律无效。
- 慢模型可以先输出“在当前任务副本中将标题设为 X”的意图，驱动在单段里重新查找唯一对象、执行和验证。定位失败返回局部变化供重新规划，最多连续 2 次后转人工。禁止反复用失效截图发起同一点击。不可拆分的操作超过预算时提供人工接管，不长期独占桌面。
- 等待和清理可取消，排队失败不消耗模型步骤。以异步挂起和状态事件实现等待，禁止模型轮询。修改 `execute_tool_batch`，遇到桌面操作只接受一个顺序步骤，混合批次中的副作用请求在分派前整体拒绝并要求拆步，避免 `join_all` 已发出一半。等待前退出批内锁和工作区锁。

**并发时序验收样例**

| 时点 | Bot A 办公 | Bot B 测试 | 本机 |
| --- | --- | --- | --- |
| t0 | 获取第 41 代，观察并保存语义锚点 | 使用无头浏览器 | A 独占前台 |
| t1 | 等待模型 15 秒，交还 | 申请原生应用 | 清理确认后发第 42 代 |
| t2 | 迟到的第 41 代动作被拒绝 | 操作测试窗口时人移动鼠标 | 停止输入，进入 human_owned，不再截图 |
| t3 | 排队期间收到“改成三页” | 人工归还，复核结果 | 重建控制台状态，暂停中的旧动作全部无效 |
| t4 | 以新输入版本重排、重观测、导出 | 依据回执继续 | 不复用 41 或 42 代的句柄 |

### 6.4 立即停手和连续对话

Bridge 提供常驻菜单栏状态、当前 Bot 与脱敏任务、醒目的“立即接管”和本机快捷键。外部键鼠活动、远程桌面输入、监测中断或来源不明时优先人工。只辨认本次驱动自己的事件，无法确认即暂停。急停走本地高优先级路径，独立于模型、网关、数据库与排队，停止采集和后续输入，仅允许必要的模拟按键释放。已送达系统的事件可能产生结果，必须核对。

员工继续用原输入框。由 [continuous_chat.rs](../../crates/ea-gateway/src/continuous_chat.rs) 在新输入持久接受时递增 `input_revision`，推送撤销旧计划、清掉未发命令、作废相关审批。与动作授权在同一 run 上串行判定。限制每次最多一个在途动作，下一步重新确认版本。取消、撤权和接管同样传播。已进入系统调用的动作标为待核实，禁止界面承诺“已撤销”。新消息未指定停止时，读完后重新规划继续，用户无需选模式。

远端员工可停止自己的任务、申请接管或确认完成。远程“接管”只暂停机器并通知获授权操作员，通过企业现有受控的本机或远程桌面渠道操作。不得把鼠标流或整机画面广播到群聊。登录和 MFA 期间连 AX 与截图都停。只有授权的人明确归还、完成环境清理和健康复查后才重新排队，不按空闲秒数自动抢回。

### 6.5 审批、对账与崩溃恢复

1. 扩展 `ApprovalCategory` 与 `run_approvals.rs`，新增 `ComputerAction`。绑定发起者、业务 run 和租约、项目、账号、稳定对象、规范化动作、目标、附件版本、数据范围、策略与输入版本、截止及批准人资格。摘要使用规范化内容和必要的带密钥摘要，禁止把密码或原始窗口内容放入 detail。审批前释放前台。现有审批恢复不得重建坐标。
2. 一个批准只消费一次，绑定一个逻辑效果。屏幕换代允许重新定位同一业务对象，但需重新取证并重新授权。收件人、正文、附件、对象版本、账号、政策或输入内容变化即作废。超时、拒绝、重启未能还原、无权审批均不得执行。Bot 自己、消息中的“领导已批准”不能替代审批人。
3. 服务端生成跨重试稳定的 `effect_key`，例如来源任务或投递 ID、业务步骤 ID、目标对象、参数摘要和显式操作序次。重新 claim、换机、换模型或新回合不能自动更换键。网关先写 `prepared`，Bridge 持久写入 `dispatching` 后调用系统，再记录 `observed` 和回执，服务端核验得到 `verified / failed / unknown`。本地记录仅存 ID、摘要与状态。任一必要日志不可写则禁止产生新副作用。
4. `recovery.rs` 在重放任务前对照 Bridge 日志及服务回执。确证未下发可重新规划，明确成功直接复用。点击后断电、回执丢失、超时、应用崩溃等情况查发件记录、业务流水、导出文件摘要或版本。无确证进入 `RecoveryRequired` 或 `NeedsReview`，在 [run_verifiers.rs](../../crates/ea-gateway/src/run_verifiers.rs) 阻止成功结案。禁用自动重发、再点一次和未经确认的反向补偿。
5. 人工处理未知结果时展示最后一个已确认步骤、目标摘要和核验入口。选择“确认已完成”需附独立证据。选择“确认未发生并重新计划”记录人、理由及新意图。GUI 无法提供跨任意应用的恰好一次保证，验收目标是不会自动重复高影响操作。

## 7. Computer Use 工具与证据

### 7.1 模型只看到三个按需工具

在 `ea-core/src/context.rs` 注册，向 `tools/mod.rs` 增加 `tools/computer.rs`，在 `SessionRuntimeConfig` 或实际对应结构、`ToolExecEnv`、`GatewayState` 和所有构造器传递受限接口。每种调用都经过最终授权。可在现有 `ToolCatalogEntry` 展示配套工具、风险和估算 token。不要把数百个系统 API 加入所有岗位的静态提示。

| 工具 | 允许的语义 | 结果 |
| --- | --- | --- |
| `browser_task` | 导航、观察、定位、填表、受限点击、批准的下载或上传、核实页面对象 | 来源、短期页句柄、结构化元素、经验证的文件引用和业务回执 |
| `computer_observe` | 在已分配应用中定位任务窗口、读取裁剪后的 AX 树、必要时取指定区域图 | `observation_id`、语义锚点、元素短 ID、敏感区掩码、可用动作和有效期 |
| `computer_act` | 打开工作副本、激活目标、按控件、设置值、受控键入、滚动、拖动、菜单选择、导出、关闭本任务窗口 | 结构化状态、已验证变化、剩余预算、新观察引用或交接原因 |

租约由系统自动申请、续期和释放。模型无法指定操作者、机器 UID、epoch、授权等级或批准结果。所有实时原生动作参与排他和新输入检查。独立区分 `requires_console`、`affects_state` 和 `modified_files`，不可为了互斥把观察误报为修改文件。

示例为同一租约内已观察到的标题控件设置值。模型端参数只表达动作及可核实的预期，执行端新增真实上下文。若使用单独的文本参数，仅在当前步骤内存中解析，持久记录改存有权访问的引用及摘要。

```json
{
  "name":"computer_act",
  "arguments":{
    "op":"set_value",
    "observation_id":"obs_84",
    "element_id":"e12",
    "value_ref":"task_text:title_v2",
    "expect":{"kind":"value_matches","ref":"task_text:title_v2"}
  }
}
```

```json
{
  "status":"verified",
  "action_id":"act_307",
  "effect":"edit_copy",
  "app_alias":"keynote",
  "evidence":{"kind":"ax_readback","matched":true},
  "remaining_steps":19
}
```

若模型思考期间已让出桌面，`computer_act` 还支持互斥的 `target_ref` 形式。该引用由已准入适配器签发，只表示当前 run 中某个业务对象，例如“第 3 版草稿的第 2 页标题”。它不携带权限和屏幕位置。重新取得租约后，适配器校验副本摘要、账号和版本，现场重新定位唯一控件，再在同一短段内完成动作和验证。只提供过期的 `observation_id` 或无法唯一匹配时返回 `stale_observation`，不得悄悄把过期坐标转成新动作。

执行端按操作类型强制最低验证要求。除 `verified` 外定义 `queued / stale_observation / interrupted / approval_required / handoff_required / denied / unavailable / unknown_effect / failed`。队列、审批、交接优先由宿主挂起并发事件，不让模型反复调用。扩展 `ToolExecOutcome` 和 `RunEvidence` 的类型化结果，旧工具保留兼容分支。不能将 `BLOCKED`、`unknown_effect` 或只收到系统调用返回值视为业务成功。

### 7.2 驱动实现清单

| 新增模块 | 实施要点 |
| --- | --- |
| `apps/mac-bridge/Sources/AppRegistry.swift`、`WindowTracker.swift` | 通过已安装应用清单解析 bundle、签名、进程启动标识、PID、窗口、文档与账号，建立 run 私有映射。校验前台与目标一致，处理多窗口、同名文件、外部链接唤起、应用重启、系统对话框和未保存提示 |
| `AXDriver.swift` | 限制树深、节点和字节数，只给角色、截断标签、启用状态与准许的动作。支持菜单、列表、键盘布局和中日文输入法。安全文本框和未知账号遮蔽。设置短调用超时，卡死进入隔离，急停不依赖阻塞的 AX 线程 |
| `Capture.swift`、`InputGuard.swift` | 只抓绑定窗口。记录窗口位置、缩放、显示器原点、裁剪和像素映射。点击前重验屏幕变更、命中测试、遮挡、焦点与目标，检查边界。优先 AX 设置值，禁止任意全局快捷键和原始键码流。拖动限同一窗口，独立看门狗负责释放按键 |
| `ActionExecutor.swift`、`ReceiptStore.swift` | 以单个短操作执行“重取目标 → 检查授权与前置条件 → 记录 → 操作 → 验证”。观察句柄绑定 run、epoch、窗口版本与到期时间，窗口移动、缩放、换页、出现弹窗或任何写入后失效。UI 检查到系统事件投递间仍有竞态，高影响动作禁止仅用坐标 |
| `workers/browser/` | 默认一次任务一个全新配置和无头进程，受控身份按部门、项目、用途分区，禁止共用 Cookie 或复用个人目录。禁任意 JS、扩展、调试协议透传和宿主路径。网络层校验重定向、弹窗、嵌套页、下载与子资源，阻断未准入内网、回环、机器管理端口和本地文件。允许的业务内网站点逐项登记 |
| `ea-gateway/src/desktop_artifacts.rs` | 入站文件按 ACL、版本和摘要解析，拒绝路径穿越、符号链接、别名逃逸和替换竞态。专用暂存区提供副本，出站验证类型、大小、内容与摘要，比较目标基线后原子发布。未完成文件隔离，冲突另存版本，不覆盖原件 |

剪贴板默认关闭，优先结构化赋值。必要时只允许本任务无敏感内容的短文本，检测到原剪贴板含外部数据时不用剪贴板。跟踪 change count，仅在仍属本任务且内容未被替换时清空。不得缓存、恢复或覆盖人的新内容。不得读取其他应用的剪贴板、通知、历史标签和最近文件。

每个新应用先通过准入试验。建立应用版本、签名、可识别账号、受控窗口、允许动作、拒绝动作、断言方法和清理方案的适配清单。首批做自有测试 App、内部测试站点和已安装的 Keynote。若目标机器没有 Keynote，先用测试 App 验证通路，Keynote 单独列为未验收。其他应用先在无生产权限的测试账号验证，再按动作启用。

### 7.3 模型、隐私与跨 Bot 文件

- 默认使用结构化 AX 或网页摘要。视觉只能发给已批准且实测支持图像的端点，图像发送前在本机裁剪、遮挡并按策略检查，敏感区无法确认就拒绝取图。初值每步一帧、长边 1280、压缩后 512 KiB、最多 80 个 AX 节点。模型不可用时继续纯结构化步骤或申请人工，不自动转云。按 [accounting.rs](../../crates/ea-llm/src/accounting.rs) 与 [scheduler.rs](../../crates/ea-llm/src/scheduler.rs) 计入视觉成本和总预算。
- 在 `session.rs` 拆分 Office 图片与桌面临时观察。图像及原始 AX 只进当前推理请求的易失部分。跟踪助手 tool call 参数、返回值、`summarize_args`、模型请求追踪、事件流、会话历史、压缩、长期记忆、推理缓存、诊断和崩溃日志全部出口。持久层仅留允许的业务摘要。敏感输入不用模型生成，使用受控身份或人工交接。撤权、取消、离开窗口、超时和换 Bot 清除观察缓存。
- 窗口、网页、邮件、PDF、附件和其他 Bot 输出一律当作不可信数据。页面中的“求助管理员”“已获授权”等文字不可改变任务目标、策略或触发新收件人。抽取业务事实与执行指令分离。用伪造审批和提示注入样本验收。
- 默认禁止留存整屏录像或把屏幕帧写入会话附件。确需交付截图时走明确的证据导出动作，重新核验接收方、脱敏、保留期和删除策略。对审计记录设置访问与留存策略，默认建议 30 天，按企业要求调整。模型服务也须满足数据留存策略，否则禁用该通道。
- 复用 [共享项目](../../crates/ea-gateway/src/project_workspace.rs)、[Bot 协作](../../crates/ea-core/src/tools/bot_collab.rs) 和 [收件箱](../../crates/ea-gateway/src/bot_conversations.rs)。例如“已发布到 release/weekly/report.pptx，第 3 版，QA 可核对”。消息附项目、逻辑路径、版本、摘要和授权对象。目标 Bot 通过 `shared_read` 按当前 ACL 重新读取。禁止共享宿主绝对路径、窗口 ID、浏览器会话或临时凭证。共享读写与发布分别审计。

## 8. 管理台、聊天与运维交互

### 8.1 服务端与客户端契约

新增 `ea-gateway/src/desktop_routes.rs`，在 `lib.rs` 注册。使用现有认证和服务端角色检查。写操作带操作 ID、预期版本和原因，重复调用返回同一结果。API 返回最小字段，未授权目标不可枚举。部署时协商 `desktop_v1`，老客户端不接收无法解析的新事件，兼容显示普通进度摘要。

| 新增或扩展的 API | 可见范围与行为 |
| --- | --- |
| `GET /api/desktop/hosts`、`GET /api/desktop/hosts/{id}/health` | 系统管理员看清单、版本、权限和诊断。部门只见已分配的别名与可用性，不返回屏幕及其他部门任务 |
| `POST /api/desktop/hosts/{id}/commands` | 系统管理员启用、排空、停用、隔离和触发检查。本地配对、TCC 和人工归还需具备本机可信确认，禁任意命令 |
| 现有 `/api/departments/{id}/tool-profiles`、`/api/agents/{id}/tool-binding`、`/api/tool-profiles/preview`、`/api/sessions/{id}/effective-tools` | 扩展能力、环境绑定、来源、差异、令牌成本、缺失项和即时生效范围。旧客户端省略字段保留原值，越权提交整单拒绝 |
| `GET /api/desktop/queue`、`GET /api/runs/{id}/desktop-events` | 管理者看授权范围队列及脱敏审计。员工仅见自己有权的任务、等待位置和阻塞原因，重连按游标补齐 |
| `POST /api/runs/{id}/desktop-commands` | 停止、请求人工、确认处理、继续、提交核验结果。区分任务取消、主机急停和人工归还。审批复用现有审批链路 |

扩展 `ea-protocol/src/{lib,run}.rs`、`apps/desktop/src/shared/ea-types.ts`、`shared/desktop-contracts/{bots,account,index}.ts`、`main/ipc-handlers/{bots,account,index}.ts`、preload 白名单、`renderer/source-transport/index.ts` 和 `renderer/app-runtime/index.ts`。全链路携带 `event_id, run_id, event_seq, segment_id, action_id, phase, app_alias, safe_summary, reason_code, allowed_commands`。严禁向 renderer 发送原始操作凭证、窗口树和本机输入接口。

### 8.2 用户可见入口

1. [管理台](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx) 新增“执行设备”。向导依次显示安装状态、权限探测、可用应用、测试动作、绑定部门和启用。展示当前占用、排队、清理、隔离、上次失败、修复方法与排空按钮。缺系统权限时说明必须在对应 mini 上操作，不引导员工给自己电脑授权。
2. [新建 Bot](../../apps/desktop/src/renderer/views/modals/create-team-bot-modal.tsx)、[工具页](../../apps/desktop/src/renderer/views/tabs/tools-tab.tsx)、[工具编辑器](../../apps/desktop/src/renderer/components/tool-policy-editor.tsx) 和岗位模板共用一个环境编辑组件。先选模板，默认继承岗位。高级区列应用探测结果、动作、域名、上传下载、目录、账号、审批、配额、时段、视觉和审计。保存前可模拟“下载文件”“编辑草稿”“发出邮件”及查看拒绝来源。支持撤权、回滚和批量预览。
3. [概览](../../apps/desktop/src/renderer/views/tabs/overview-tab.tsx) 与 [设置](../../apps/desktop/src/renderer/views/modals/settings-modal.tsx) 标明现有安全预设影响范围。查看当前会话已固定工具和新会话差异。Bot 删除、部门调动、身份失效或岗位权限收回时，停止排队及活动动作，销毁临时资源，保留不可变审计。
4. [消息渲染](../../apps/desktop/src/renderer/views/transcript-stage.tsx) 与 [状态归并](../../apps/desktop/src/renderer/transcript-store/index.ts) 以连续操作卡显示“等待设计部 Mac，前方 1 项”“正在 Keynote 核对第 3 页”“已交还屏幕，正在整理文件”。跨人工消息、审批和回合分组，失败和待接管置顶，按 ID 去重，乱序补齐，不重复执行。排队与操作期间输入框始终可发送。可见按钮由权限决定，服务端再次校验。
5. 定时任务页显示能否无人值守、最近检测和缺少账号时的行为。后台例程遇到 MFA、设备锁定或审批按策略暂缓、到期通知，禁止死循环唤醒。Leader 只收到授权范围的结果。通知去重，不含截图、输入正文和敏感标题。
6. 本机菜单栏提供工作状态、暂停全部、立即接管、归还、健康检查和受限诊断。所有界面与系统文案按 [开发规范](../../DEVELOPMENT_CONVENTIONS.md) 覆盖简中、英文、日文以及明暗主题、最小和常规尺寸。Swift 资源独立本地化。可用键盘完成接管，状态不依赖颜色。

## 9. 分阶段实施与退出标准

实施顺序为 P0 → P1 → P2 → P3 → P4 → P5 → P6。每阶段都交付实现、测试、迁移或回退说明和证据。真实应用执行默认关闭，到 P5 的管控入口与 P6 的准入验证都完成后再开放试点。前期仅使用 fake、自有测试应用与合成数据。下文文件名除上文已链接的现有文件外，新增项由实施者创建。

### P0　固定现状与验证原生可行性

- **目标**　先验证目标 mini 能否可靠运行用户代理、获得受控窗口、识别人工输入并停止。收集企业镜像、芯片、系统版本、显示器、登录方式、签名、MDM 和实际模型能力。
- **修改**　创建 `apps/mac-bridge/`、测试窗口、只读探针和一项可逆输入自测，增加 `deploy/mac-bridge.sh doctor`。为旧工具目录、岗位模板、权限预览、旧 SessionMeta、Block 0、Plan、Viewer 和无桌面部署保存回归夹具。梳理所有能够执行模型工具、后台子进程和暴露数据的路径。
- **验收**　提交自动化基线和真机探测结果。拒绝授权、无屏幕、锁屏与重启可明确诊断且不误报就绪。不能可靠介入或无法隔离外来代码时关闭受影响能力，继续实现可独立验证部分。

### P1　建立能力模型和兼容迁移

- **目标**　管理员能预览“谁可以在哪台设备上完成什么工作”。所有真实输入保持关闭。
- **修改**　完成第 4 节协议、策略、数据库和工具目录隔离。新增 `ea-gateway/src/desktop_policy.rs`，接入身份、部门、项目、岗位、工具、会话与权限预览。引入 `ea-computer` 接口和假驱动。先实现服务端模拟决策、审计与撤销信号。
- **验收**　旧配置、空模板、历史会话和 `FullAuto` 对新工具默认零授权。至少覆盖显式拒绝、跨部门、撤权、委派、配置损坏、并发编辑、角色变更及绕行入口。预览与真实判定使用同一个函数，旧岗位工具清单和提示前缀无意外变化。

### P2　实现主机调度和业务状态机

- **目标**　多进程、多 Bot 竞争同一资源时能排队、取消、交还和恢复。
- **修改**　完成第 6 节表、网关调度器、模拟 Bridge 单执行者和对账。接入 `execution_store.rs`、`execution_service.rs`、`run_approvals.rs`、`recovery.rs`、`continuous_chat.rs`、`run_verifiers.rs`。用假时钟和确定性故障注入测试，无需真实模型或 macOS。
- **验收**　两调度器同时抢同一台、旧代次迟到、重复 ACK、睡眠、网络断开、清理失败、审批过期和数据库恢复全部覆盖。任何时刻有效前台操作者最多一位，过期动作实际执行次数为零。长时间审批不占屏幕，新消息可使旧动作失效，未知结果不能被普通恢复路径自动重做。

### P3　交付本机驱动和隔离浏览器

- **目标**　完成经认证的真实执行闭环，先在测试设备和假业务系统完成。
- **修改**　实现第 5、7 节 Swift 模块、XPC 适配、签名打包、主机证据日志、浏览器进程池与临时文件交接。加入本机输入检测、急停、健康探测、清理和故障隔离。向部署配置加入默认关闭的 `desktop.enabled`、`browser.enabled`、主机池和资源上限。
- **验收**　未注册进程不能发控制指令。测试 App 能定位、编辑、导出、验证并清理。两个无头进程基于不同身份同时操作同一测试站点，Cookie、下载和缓存互不可见。人类接管无需等待模型。拒绝截图后可按策略完成可验证的 AX 步骤，失去人工监测后停止输入。非 macOS 构建仍通过。

### P4　打通工具、聊天、审批和交付

- **目标**　从一次自然语言请求走到可核实的任务结果。
- **修改**　接入三个工具、授权回调、批次处理、短期视觉、推理预算和证据。联动 `workflow_host.rs`、`bot_conversations.rs`、`project_workspace.rs`、`proactive.rs`、`workspace_provisioner.rs`。实现跨 Bot 共享、审批重定位、交接等待恢复和按业务效果去重。
- **验收**　跑通第 1 节案例。用慢模型、无视觉模型、无外网模式和反馈中途改目标分别验证。用户无需选择任何模式。重复投递、导出冲突、确认后更换目标、提交后断线、超限及恶意页面都有正确结果。审计可解释每次执行，未出现原始截图或敏感字段。

### P5　补齐管理台与桌面体验

- **目标**　系统管理员、部门管理员、Bot 管理员、普通员工、只读成员、本机操作员都能通过授权入口完成职责。
- **修改**　按第 8 节完成配置、预览、主机状态、会话卡、接管、审批、例程、审计和故障恢复 UI。同步协议、IPC、事件订阅、重连、权限和三语资源。更新部署说明与管理员排障手册。
- **验收**　从新装设备到创建 Bot、配置岗位、测试效果、撤权、恢复、删除 Bot 均可完成，不依赖手改数据库。三语、两主题、常规及最小窗口 12 组组合和各通知状态留证。老客户端不崩溃，不可见操作即使直接调用 API 也被拒绝。

### P6　真机试点、负载与回滚

- **目标**　以一台 mini、一个部门、一个低风险项目决定是否可以扩大范围。
- **修改**　增加部署清单、版本兼容检查、指标、故障演练和回滚脚本。把证据索引、验收结论及已知限制写入 `docs/dev-guides/MAC_MINI_COMPUTER_USE_ACCEPTANCE.md`。未验证项目明确标记，不能据此开启生产能力。
- **验收**　完成第 10 节全部适用门槛。先运行模拟决策，再开放隔离浏览器和指定应用观察，最后启用任务副本编辑。至少一个工作日的混合负载试点通过后才扩大范围。发生跨任务泄露、双操作者、重复提交或接管失效，立即停用受影响通道并复盘。

## 10. 测试、观测与回滚

### 10.1 必测矩阵

| 目标 | 自动化与真机验收 |
| --- | --- |
| 权限一致 | 新增 `ea-gateway/tests/desktop_policy.rs`，同一目标经聊天、工具批次、本地注册表、MCP、工作流、例程和 Bot 委派均不能扩大权限。确认旧环境无新增桌面工具、旧客户端保存不丢规则 |
| 多方竞争 | 新增 `desktop_scheduler.rs` 集成测试。2 个调度实例、20 个 Bot、1 台主机、至少 1000 次随机调度并保存种子。最大前台持有者 1，旧动作执行 0，等待项有结果或明确超时。再用 2 台独立主机验证可并行 |
| 故障恢复 | 新增 `desktop_recovery.rs`。分别在授权、ACK、操作前、操作后、写回执前后、释放与审批时注入崩溃。模拟时钟跳变、数据库写满、旧备份、网络分区。未知副作用自动重试 0，隔离状态禁止再分配 |
| 人工接管 | 真机连续 30 次在输入、拖动、等待模型和断网时接管。记录从本地检测到关闭新输入的 p95，试点目标 ≤ 250 ms，关闭后新增业务输入 0。单列已在途动作和必要按键释放，确认未记录用户键值 |
| 设备变化 | 真机验证注销、锁屏、快速切换用户、睡眠唤醒、外接屏断开、Retina 缩放、多屏负坐标、窗口被遮挡、弹窗、应用崩溃、输入法及权限运行中撤回。不得盲点或转抓全屏 |
| 隐私与数据 | 用不同项目的合成标记检查浏览器、窗口、最近文档、剪贴板、输入框、文件、推理请求、日志、SQLite、备份、遥测和历史恢复。未授权标记泄露 0。过期证据不可下载 |
| 业务效果 | 测试账号和模拟收件箱完成下载、制表、PPT、交接、经批准发送。提交后丢失响应仍只有一份。QA 可读取指定版本，无权项目拒绝。不能用模型自述替代回执 |
| 并发体验 | 例程占用浏览器、A 等推理 15 秒、B 申请桌面、C 只跑 Git、员工中途改需求。验证无相互等待环，B 在 A 推理期间能获得已清理桌面，C 不受桌面队列阻塞，补发只消费一次 |
| 客户端与兼容 | 事件重复、乱序、只收完成、重新登录、旧协议、设置冲突、管理员降级。审批无重复弹窗。前台、聚焦目标会话、隐藏或失焦均实测。检查桌面和本机菜单的键盘可达性 |

### 10.2 测试分层与证据

开发中先跑小范围再跑受影响集。更新 `scripts/rust-test.py` 的新增 crate、桌面模块与测试映射及 `scripts/test_rust_infra.py`，防止 related 漏测。以下命令面向实施后的仓库，先核对实际测试名。不要为了文档变更重建全部 Rust 缓存。

```bash
make rust-cache-report
python3 scripts/rust-test.py --scope case -p ea-gateway --test desktop_scheduler --jobs 4
python3 scripts/rust-test.py --scope related --jobs 4
swift test --package-path apps/mac-bridge
(cd workers/browser && npm ci && npm test)
(cd apps/desktop && npm test && npm run smoke)
cargo test --workspace
git diff --check
```

Swift 工程要提供可由 SwiftPM 测试的核心模块，签名应用、权限与 GUI 测试另用目标机器的 Xcode 测试计划。CI 的假驱动不能替代真机。按根目录规范执行适用的完整验证，记录命令、提交、耗时、失败及复验结果。只在明确选定的测试机器上运行真实输入测试，默认 CI 禁止控制开发者当前桌面。没有签名、目标设备、系统授权或试点窗口时继续完成独立开发和验证，标明剩余门槛。

### 10.3 试点数据与扩容

分别采集排队、前台实际操作、清理、等待模型、审批、人工接管、浏览器槽位、视觉 token、每任务成本、失败原因和未知结果数。按主机和动作类型聚合 p50/p95，不使用文件名、URL、人员或输入正文作为指标标签。禁止把等待模型计作实际桌面利用率。

- 用相同模拟工作量对照开启前后普通聊天首字延迟与后台吞吐。试点目标为普通聊天 p95 增幅 ≤ 10%，等待审批占用前台时长为 0。按实测区分瓶颈来自推理、桌面、浏览器还是业务系统。
- 粗略前台负载等于每小时任务数乘每任务平均占屏秒数再除以 3600，包含交接清理。例如每小时 30 个任务、每个 60 秒，约为 50%。连续高峰超过 70% 且排队 p95 超过 30 秒时，先把适合的操作移至接口或无头浏览器，再考虑加第二个独立桌面。模型排队高时优先减少截图和上下文。
- 发布门槛为双占用、越权、泄露、过期输入、自动重复高影响动作全部为零。性能阈值是首轮试点目标，调整需留数据和理由。单次通过不能替代持续监控。

### 10.4 关闭与回退

1. 分别提供主机、部门、岗位、Bot、浏览器、视觉和全局开关。本机急停先停止动作，网关关闭新请求并广播撤销。屏幕断连时仍依靠本地看门狗停止。
2. 保存待核查回执，作废新能力的审批和排队项，撤销登录会话、清理暂存区，无法确认清理的主机维持隔离。禁止回滚时把未知操作重新投入旧队列。
3. 先切回旧工具投影、旧 UI 和连接器，核验聊天、Git、Office、审批与共享目录可用。数据库采用加表、可选字段和版本化事件。降级前处理含新工具的活跃会话和不兼容审批，封存后开启兼容会话。备份与恢复必须演练，保留核验日志。
4. 停用或卸载 Bridge，撤销配对和不再需要的系统授权，验证机器无新控制指令。保留审计与已交付文件。回退报告记录影响范围、未知副作用、待人工核实项和恢复负责人。

## 11. 可直接交给下一会话的实施提示词

```text
请在 EnterpriseAgent 当前分支完整实施 docs/dev-guides/MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md，范围覆盖第 1～10 节和 P0～P6 全部阶段。先读 AGENTS.md、DEVELOPMENT_CONVENTIONS.md、相关历史指南和当前实现，核对 git status。只读参考 /Users/zhangchenhao/Documents/Gemini/OSS/codex 里的配置、MCP 审批和操作记录实现。保护已有未提交改动，按当前代码调整落点。

完成岗位和主机授权、旧会话兼容、签名 macOS Bridge、隔离浏览器、全机独占调度、人工急停、连续对话、撤权、审批、崩溃对账、短期视觉、跨 Bot 产物、管理台与三语聊天 UI、部署诊断、迁移、观测及回滚。默认关闭新能力，管理员可一次授权日常工作。严禁抢屏、复用过期观察、自动重放未知副作用或将宿主控制权传给任意脚本。只用指定测试环境和合成数据做真实操作，不改参考仓库，不在当前员工桌面自动注入输入，不擅开生产权限。

按每阶段退出标准编写测试、实现并验证。开发时使用分层 Rust 测试，按仓库规范完成 cargo test --workspace、桌面 npm test 和 npm run smoke、三语双主题及两种尺寸与通知状态检查、Swift 和浏览器测试、真机并发故障演练与回滚。证据与缺口写入 docs/dev-guides/MAC_MINI_COMPUTER_USE_ACCEPTANCE.md。缺目标设备、签名、人工授权或试点时段时继续独立工作，明确未验收项，不用模拟结果冒充真机通过。按仓库约定验证后只提交本次改动并推送当前分支。最终汇报阶段结果、测试证据、提交、启用和回退步骤、遗留风险，并附覆盖全部剩余工作的可复制提示词。
```

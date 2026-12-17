# Mac mini 计算机操作验收记录

2026-12-16 至 2026-12-17，依据 [P0 至 P6 指南](MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md)，起点 c879f6f。默认关闭。开发机上的自动化结果不得用于生产开通。

## 当前结论（第二轮）

**尚未满足整份指南的退出条件，保持默认关闭。** 本轮以 5064928 至 ab0ff87 的增量覆盖下表。下方 P0 至首轮交付表是历史时间点，冲突处以本节和文末复验结果为准。常规交付包不能控制桌面。签名试验包只允许指定标准用户环境中的自有测试窗口。未改动参考仓库，未授予系统权限，未对开发者桌面投递输入。

| 阶段 | 已落实的路径 | 退出标准尚缺的证据或功能 |
| --- | --- | --- |
| P1 5064928 | 六层上限与任务约束、旧会话零新增权限、受限管理员、实时复核和版本审计 | 目标设备上任意 Shell、MCP 和第三方进程的系统级隔离未证明，不能同用户混部 |
| P2 0efb859 | 租约、确认、轮转、补发撤销、未知转复核，20 Bot 及千段故障测试 | 跨实际进程和机器故障的独占、清理以及人机归还后的连续恢复仍需验证 |
| P3 279e713 | 受限签名 XPC、单窗口 AX、自检时的取图及键鼠、隔离 Chrome、限定报表下载 | 企业受管登录、站点表单及上传、通用应用控制和多窗口定位还没有完整实现。真实签名与设备授权未验 |
| P4 985f43b | 会话和已发布工作流、绑定例程、单跳同项目委派、CSV 和测试 PDF 可走版本化共享交付 | 自有程序的固定内容 PDF 不代表 Keynote。任意办公副本编辑、视觉脱敏推理、完整 Skill 和多跳协作、人工归还后自动重排、对外发送对账以及整个周报案例未完成 |
| P5 1a6fea0 | 设备、模板、授权收窄、历史审计、复核、会话操作与审批，Electron 12 组截图 | 全角色从新装到删 Bot 的连续验收、通用应用和账号配置、真实菜单键盘操作与系统通知送达未验 |
| P6 8aeebbd、ffad069、ab0ff87 | 独立健康探测、监听失效隔离、回执人工复核、版本预检、分位数、备份与还原 | 签名链、TCC、Mac Studio 实测、30 次接管及至少一个完整工作日混合试点未验。存在固定授权会话时自动回退仍阻断 |

现场验收先做签名和授权核查，再验证可逆自检、暂停、接管、重启、权限撤销和故障隔离。模拟决策、浏览器、观察和副本编辑逐级放行。真实业务案例依赖的功能未完成前，不进行外发或扩大试点。发现双操作者、越权、跨任务泄露、关闭后新输入或重复副作用，立即在本机暂停、关闭对应通道并保留证据。

## P0 基线

- 只读对照 Codex 4e3df45 的 computer_use、browser_computer_use_requirements、MCP 确认策略、ComputerActivityCell 的调用 ID 去重和中断测试。未修改参考库。
- Rust 分层 case 测试 desktop_legacy 1 项、tool_profile_enforcement 和 admin_console_and_rbac 共 9 项通过。首次用占位值采集 Block 0 摘要后固化 a34e8bfa…，同时覆盖旧 SessionMeta、Plan、FullAuto、空列表和原岗位预览、Viewer。
- Swift 6.2.1，swift test --package-path apps/mac-bridge 通过健康状态分支。deploy/mac-bridge.sh doctor 在开发机返回 locked_or_unknown，有控制台和显示，AX、输入投递与监听未授权，取图预检为真。未采集画面或注入输入。仅指定测试机器可运行 EAFixture --designated-test --self-test 验证自有文本框还原。
- 入口包括模型批次、注册表直接分派、MCP 二级调用、Shell/PTY、例程、工作流与 Bot 收件箱。分别检查会话固定目录、最终分派和可信执行端。原始操作不得进入 history、Office 图片、事件、推理日志、压缩或共享附件。未经隔离验证不能与任意代码同用户部署。
- 待查目标 mini 型号、系统镜像、MDM、登录和显示配置、睡眠/重启、证书与 Studio 视觉能力。回退可直接停用独立探针，不改变服务或系统设置。

## P1 权限和兼容性

P0 已接在远端安装器提交 249ab0a 后。新增 ea-computer 语义命令和 fake、ea-policy 纯决策、ExecutionStore 同库增量建表。管理员 GET/POST /api/desktop/policy 读写整批版本，POST /api/desktop/preview 按已有会话模拟。绑定顺序为 enterprise、host、department、job、bot、project，可选 task。规则按别名和作用域匹配，资源、账号及主机必须一致。暂停用 enabled=false，旧版本通过读取历史后重新发布，不删除表。仅系统管理员可以发布，部门自助管理尚待分层授权。旧工具 API 与新配置隔离。

cargo check --locked -p ea-gateway --jobs 4 通过。case desktop_policy 和 tool_profile_enforcement 通过 5 项，涵盖旧 pin、显式空、过期额度、角色降级、跨部门、未授权委派、乐观锁冲突、重复操作、撤权和配置损坏。旧提示摘要另由 desktop_legacy 检查。未启用真实驱动。离线 cargo metadata 在本机缺少非目标平台包，当前 macOS 锁定构建通过。

## P2 前台调度

同库增量迁移 desktop.sql，按物理 host_id 唯一租约，事务保留、代次与随机数、重复 ACK、受限心跳、清理确认、故障隔离。队列按优先级 4/2/1 与近期主体和 Bot 服务次数选取，30 秒老化，120 秒封顶。session_inputs 插入、策略发布及业务退出 running 通过同库触发器撤销，当前策略变动保守取消全部桌面请求。未知回执阻止自动再入队及成功结案。重启后活动主机需要复检，不用过期时间证明清理完成。降级前先停发、核对 unknown、备份并封存新会话，保留审计表。

两个独立 SQLite 连接同时抢占只有一个成功。种子 20261216，20 Bot、1000 段，fake 只接受 1000 个当前动作，旧代次没有执行，余项超时。另测双主机、15 秒虚拟迟到、丢 ACK、回执丢失、只读日志、审批、反向时钟、超时和补发。夹具首次缺少 session_inputs，补齐业务表后审批夹具又漏增 revision，已按真实表约束修正。未在真机注入断电或满盘，未证明本地执行器交接时延。

## P3 本机与浏览器

- SwiftPM 4 项通过，覆盖健康分支、授权代次、接管、不可重复副作用日志及签名要求构造。Bridge 独立菜单、物理机文件锁、活动监测、单测试窗口签名和 AX 读回、窗口限定取图、XPC 双端签名约束与暂停接口已构建。仅允许固定测试控件。P3 时 XPC 仅回显。P6 已增加诊断连接密钥交换，仍无网关原生动作通道。未开放通用键鼠、Keynote、登录、系统授权或原始画面。锁屏无法确认时拒绝。Swift 菜单仅做编译与资源检查。
- workers/browser 使用固定 playwright-core 和本机 Chrome。npm ci 后 npm test 2 项通过。两个真实无头进程并行访问同一合成站点，各自 Cookie 和临时文件隔离，跨站请求失败，退出目录清除。合成站点由 route 提供，未验证真实身份登录、真实下载或受管网络。读取只允许管理员指定的 HTTPS 公网源固定路径，DNS 地址固定，禁止跳转、脚本和任意上传。只接收限定格式周报。内网、认证站点和通用交互未准入。
- 安装脚本 bash -n 通过。独立打包要求 EA_TEAM_ID、EA_SIGN_IDENTITY 与新 .app 路径，安装前校验签名和 Gatekeeper。未使用证书、未启用 LaunchAgent。默认 desktop.enabled 和 browser.enabled 均为 false。停止使用 deploy/mac-bridge.sh drain，uninstall 保留停用包和审计。

## P4 工具与交付

会话入口只给新建、项目明确、已有 web_fetch 的岗位按显式策略固定 browser_task。历史会话恢复必须命中独立 pin，策略版本变化需新会话。共享发布另需固定和实时 shared_publish，使用内容摘要命名与 expected_version=0，复用项目和版本 ACL。调用必须匹配人类请求者、在职岗位、运行中业务租约及部门，等待一次性审批或浏览器空位不持有前台资源。周期复核，工具失败计入 reported_error。只写别名关联的状态和摘要，不记录原始浏览器返回或模型参数。混合批次整批拒绝，直接分派和 MCP 同名调用拒绝。

独立受限报表 worker 仅支持 anonymous，管理员配置的域名还需位于既有出站目录。node 和 browser/worker.mjs 需通过 IT 只读部署，后者与 ea-daemon 同级目录下的 browser 子目录匹配。不得在共享登录用户有未隔离代码时启用。原生两个工具只定义了严格协议，保持不可发现。无明确委派证明的例程、工作流、Leader 和 Bot 收件箱拒绝实时控制。尚未验证带真实业务身份的周报、Office 制作、跨 Bot 交付及发件回执，也未启用易失视觉推理。回退关闭浏览器后结束新工具会话，不重放未结步骤。

分层 case ea-core 29 项通过，含混合批次拒绝与参数清除。desktop_policy、continuous_chat、bot_conversations_shared_artifacts、stage_f_workflow_pilot_e2e 合计 21 项通过。已有业务回归不证明新工具真实交付。

## P5 管理与聊天

系统管理员从设置的组织与权限进入执行设备。登记仅创建离线记录，不授予系统权限。可排空、隔离、停用、调整浏览器槽位和选择主机。使用变更原因和当前版本逐层保存规则，按会话 ID、目标和首个所选动作预览已保存策略。项目会话在原输入框上方显示最近 100 条记录，按 ID 去重，服务端只给有权的本人返回。停止与请求接管会中止该回合并转人工复核，不代表撤回已有副作用。未提供远程归还。老客户端省略 desktop 和 browser 时保留当前值。

Rust 定向 11 项通过，含非管理员拒绝、重复登记和强制启用拒绝。处理停止回合时修正一次 Rust 所有权编译错误。桌面首次执行将新 Vitest 文件交给 Node，已加入 DOM 测试清单。新增回放、审批翻译及 IPC 用例。首次视觉检查发现 toast 遮挡接管操作，已将提示锚定到操作卡上方。

尚缺部门和 Bot 管理者自助收窄、创建向导联动、完整模板回滚、硬件准入向导、独立核验及本机归还闭环。队列视图为请求摘要，未开放远程强制解隔离。回退先停用浏览器，结束相关活动会话并复查审批，再切换客户端。

重建 daemon 53.07 秒，npm test 完成类型检查、65 项 Node、22 文件 140 项 Vitest 和构建。npm run smoke 三种模式通过，有 WebGL GL_INVALID_VALUE 警告。真实 Electron BrowserWindow 加载 AppShell，夹具提供隔离应用数据与 IPC。zh-CN、ja-JP、en-US × 浅色深色 × 1400×900 和 1080×700，共 60 张图。设备、授权、聊天、通知两种侧栏状态均检查变更区域和尺寸，修复后 toast 与接管无重叠。前台同会话已读不弹、其他会话 1 条浮层、隐藏时仅请求原生通知。未核实 OS 最终送达。截图归档 MacMini-Electron-20261216.zip 的 SHA-256 为 4aa5f4658f5e2f746cf518ac4cbed8ca66f4964ee36792824b7995a9b9a11eea。

## P6 回归故障追踪

初轮 workspace 编译 83 秒，发现两处兼容性问题。department_lifecycle 中的个人助手夹具用全局字符串替换意外开启新增桌面能力。改为只设原有个人功能，新增两个默认关闭断言。durable_run_recovery 中拒绝结果正确记作错误，但提前退出丢失了 Office 未执行检查清单。改为保留领域核验报告，仍要求 needs_review 且 verified=false。原断言完整保留。两组定向复验 17/17，26.74 秒。基础设施选测映射独立提交 6a397f7，python3 -B scripts/test_rust_infra.py 4/4。

首轮 `python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast --timeout 1200` 历时 546.45 秒，进程退出 101，报告 4347 通过、2 失败、12 忽略。修复提交 83d3c9c。未修改生产文件监听后端。使用相同命令复验，计数见文末。

### P6 设备准入、安装与诊断

- 实际签名 HTTP 客户端构建部门、岗位、Bot、项目与会话。未登记设备、岗位不匹配、既有会话均无新能力。新增项目会话能按当前策略获得浏览器投影，撤权后有效工具列表同步收窄。tool_profile_enforcement 四项通过，21.76 秒。浏览器允许使用已登记但 GUI 离线的设备，排空、停用或隔离时拒绝。启动前逐字节核对 worker 与编译版本，每个进程独用临时 HOME，下载后校验 SHA-256。相关依赖仍须由 IT 只读部署。
- `swift test --package-path apps/mac-bridge` 最终 10 项通过，`swift build -c release --package-path apps/mac-bridge` 构建通过。P3 诊断回显已由独立 EAController 的 XPC 签名要求、Curve25519、HKDF 和 HMAC 序号校验替代。临时连接 8 秒内最多 6 个健康请求。暂停无需先完成握手，仍要求有效 XPC 身份。未签发生产注册密钥。回执目录内存在未完成或损坏记录时，新编号也拒绝执行。三语资源经 plutil 和键集合测试。独立测试包要求打包、安装和运行时匹配指定 LocalHostName。人工确认 AX 自检、单窗口取图和固定输入为三个独立入口。取图只在内存检查，不返回图像。开发机未安装、未运行菜单、未执行窗口操作。
- `cd workers/browser && npm ci --ignore-scripts --no-audit --no-fund && npm test` 4 项通过，9.26 秒。新增恶意脚本和第三方框架拒绝、异常清理、同源新配置目录及 Cookie 隔离。临时 EA_DAEMON_HOME 中，开关打开时拒绝激活，关闭后 stage、activate、doctor、rollback 通过。未注册 LaunchAgent。
- `python3 -B scripts/test_desktop_pilot.py` 3 项通过。仅用测试库验证重复迁移、未知回执阻断、备份副本完整性、配置改写与观测阈值。未对运行中的业务库执行写入。四个部署脚本经 bash -n 检查。
- 最新 `cargo build --locked --jobs 4 -p ea-daemon` 47.21 秒，随后在 apps/desktop 执行 npm test 和 npm run smoke。65 项 Node、22 个文件 140 项 Vitest、构建和三种 Smoke 再次通过。WebGL 警告仍可见。

### 部署步骤与停用顺序

以下为隔离验收环境操作说明。当前版本**不准入生产**。指定独立标准用户、受管出口、独立的工作区运行身份与测试项目。Mac Studio 只提供经现有服务配置接入的模型，先检查模型路由、网络和数据分级。先在离线副本上验证恢复，再升级。不要给终端或 Electron 授予系统控制权限。

1. 在构建机设置新的 EA_BUNDLE_OUTPUT 目录，运行 `bash deploy/pack-daemon-bundle.sh`。在交付目录核对 `shasum -a 256 -c ea-daemon-mac-mini-bundle.tar.gz.sha256`。解包后的 mac-mini-daemon.sh 使用原 install 或 update 流程，旧实例先 backup。运行 `./mac-mini-daemon.sh preflight --check-model` 和 status。预检通过也不能证明原生能力已授权。
2. macOS 14 以上、Swift 及有效 Developer ID 证书环境设置 EA_TEAM_ID 和 EA_SIGN_IDENTITY。源码根目录分别执行 `deploy/mac-bridge.sh package "/新目录/EA Desktop Bridge.app"`、`deploy/mac-bridge.sh package-controller "/新目录/EA Controller.app"`。IT 完成公证和装订，保存验证日志。仅指定测试机可另设 EA_DESIGNATED_TEST_MACHINE，使用 package-test-bridge 和 package-fixture 生成测试专用包。测试包不可替换生产包。
3. 在指定图形会话使用 `./mac-bridge.sh install "/已公证路径/EA Desktop Bridge.app"`、status、doctor。执行已签名 EA Controller.app/Contents/MacOS/EAController 查询 XPC 健康，加 --pause 暂停。授权由现场人员按最小范围单独处理。缺签名、锁屏状态不确定、无活动用户、显示或监听异常都应停用。对未知回执保留原目录并隔离设备，不得删除回执以通过检查。
4. 安装 Node、Python 3.11 以上及受管 Google Chrome。先停用两项能力，执行 `./mac-mini-daemon.sh stop`，依次执行 `./browser-worker.sh stage`、activate、doctor，再执行 `./mac-mini-daemon.sh restart`。必须先确认任意代码和 MCP 子进程无法触达工作机资料及控制服务。试点未完成前只做离线策略预览。
5. 设置 → 组织与权限 → 执行设备，系统管理员登记主机与对应部门，选择主机和浏览器槽位。按 enterprise、host:<设备>、department:<部门>、job:<部门>:<岗位代码>、bot:<Bot>、project:<项目> 逐层保存规则，可追加 task:<run> 限制。各层统一主机、别名、HTTPS origin、anonymous，设置到期和步数，先选 observe 的 read。confirm 要求审批，dedicated_auto 仍需所有层允许。服务出站列表须包含相同主机。保存每次变更原因，预览后仅在通过隔离验收的试点机开启浏览器。角色须显式具备 web_fetch，新建执行模式项目会话。只读检查站点根路径的单个可见 main[data-ea-report="weekly"]。下载还需 shared_publish 和 download，固定 /report.csv，最多 1 MiB，表头 week,quality，例 2026-W01,98。策略变化后重建会话。常规构建拒绝 desktop.enabled=true。指定签名试验构建仅允许自有测试程序，详见第二轮 P3。
6. 观测用 `python3 deploy/desktop-pilot.py "$EA_DAEMON_HOME/data"`，未设目录时改用 ~/.enterprise-agent/data。输出队列、前台含清理耗时、未结审批、隔离、在途和未知结果。可传 --samples 本地 JSONL，每行仅 phase、metric、value 三项，phase 取 baseline 或 pilot，value 为非负整数。支持 chat_first_ms、background_per_hour、takeover_ms、approval_foreground_ms、model_ms、visual_tokens、cost_micros 等白名单。外部样本须同负载同口径，未采集显示缺项，统计结果不授予权限。
7. 回退先暂停、撤权、关闭浏览器，停止新派发。对照主机、业务回执与共享版本，隔离未确认效果，停服并做完整 backup。对新目录运行 `python3 deploy/desktop-pilot.py "$EA_DAEMON_HOME/data" --rehearse "/安全目录/新副本"`。存在会话 pin 等待处理状态会阻断。仅复制数据库和配置，副本关闭能力并将主机离线，不可替代完整恢复。受控环境用 mac-mini-daemon.sh restore 加备份归档演练。浏览器用 rollback，Bridge 用 drain 后 rollback 到已核验前版，或 uninstall 并人工撤销系统权限。保留数据、审计及交付物。复核旧会话、Git、Office、审批和共享目录后再恢复兼容服务。

### 12 月 17 日增量验证

- 第二轮 workspace 用时 475.04 秒，退出 101。已修复的两个目标通过，新增失败为 xai-tty-utils 的 thread_gauge_tracks_spawned_threads。并行测试退出的线程抵消了采样增量，五次观测为 2、3、0、3、1。独立提交 1921f70 将基线与新增 4 个线程的采样放入单独的 libtest 进程，去掉原循环，要求子进程成功、采样完成且增量至少 4。`python3 scripts/rust-test.py --scope case -p xai-tty-utils --lib --jobs 4` 10.16 秒，外层 63 项全部通过，报告含 stderr 子进程另 1 项。
- Bridge 测试包只接受签名 EAFixture 的单一窗口和指定文本框。按位置信息重新核对显示器、缩放、窗口、控件边界和命中测试。键鼠自检只向该进程投递一次点击和一个固定按键，测试窗口消费事件，逐步读回并还原。任何不确定结果保留未结回执。操作不能从网关、Shell、通用脚本或 XPC 诊断请求发起。独立读回期间禁止第二操作，过期后须停机确认清理，心跳至多 8 秒且不得跨过段开始后 20 秒。10 项 Swift 测试包含负坐标、缩放、移动、遮挡条件、代次、事件来源和异步恢复，未在开发机创建测试窗口或投递事件。Release 静默诊断显示 sessionLockKnown=false、locked_or_unknown、恢复建议 confirm_unlocked_session，未获得辅助功能、输入投递或监听能力。
- 实际发布包演练用临时 HOME、随机本机端口和私有数据目录，不加载服务。命令为 `python3 -B scripts/test_mac_pilot_restore.py /已解包目录`。通过 daemon 首次启动迁移建库，用 desktop-pilot.py 在副本上核对完整性与外键。备份后在测试目录创建标记，恢复时校验归档、原数据库摘要及标记消失，再次启动并对照审计统计。新增 backup --offline 在服务已加载时拒绝备份，不尝试停止现有服务。此项只覆盖新建空业务环境，未覆盖生产历史数据、外部 Git 或密钥恢复。

### 最终工作区与构建证据

2026-12-17 04:42 CST，基于 1921f70 及本批待提交改动，rustc 1.91.1，macOS arm64。执行 `python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast --timeout 1200`，实际为 `cargo test --locked --jobs 4 --no-fail-fast --workspace`。standard 运行 551.88 秒，退出 0，未切换文件监听后端。脚本汇总 220 个结果段，4350 通过、0 失败、12 个原有忽略。扣除 stderr_redirect_roundtrip_body 子进程的一行独立汇总，153 个普通测试目标和 66 个 doctest 目标合计 4349 通过。doctest 8 通过、7 个原有忽略。未增加忽略项。

部署与准入代码已提交 35265ed。提交后在干净工作区执行 `python3 scripts/rust-test.py --scope related --jobs 4`，默认选择 4 个结果段、32 项全部通过，33.05 秒。

最终发布包构建用时 2 分 33 秒，ea-daemon-mac-mini-bundle.tar.gz 的 SHA-256 为 c4a2670467936c26abcf16e0c0fa241a028778eecd2da95c34a69a4b26952635。校验通过，解包后使用 backup --offline 演练恢复和二次启动通过。包内有 daemon、部署脚本和浏览器源码及依赖锁，独立签名应用须另行制作。未代签、未公证。

`python3 scripts/rust-cache-report.py --deep` 实测 target 48.52 GiB，debug 44.31 GiB，deps 118152 项，磁盘可用 115.43 GiB。超过 30 GiB 和 100000 项预警线。--preview-clean 在构建期间阻断，完成后只读检查 Safe=True。未执行清理。

### 首轮阶段交付和未通过的退出条件（后续变化见第二轮）

| 阶段和提交 | 本次已验证范围 | 仍需实施或验收 |
| --- | --- | --- |
| P0 33ec40e | 兼容性快照、静默诊断 | 目标 mini 基线和 Studio 视觉能力 |
| P1 510fa12 | 六个必需层级及任务限制、审计、旧会话不扩权 | 部门及 Bot 管理员授权收窄、批量模板、实际身份委派与跨入口一致性 |
| P2 b5f8a13 | 持久化事务、双调度器争用、确定性假驱动与恢复测试 | 生产发放循环、跨进程清理 ACK、等待输入再认领、完整断电满盘和旧备份故障矩阵 |
| P3 745f83c | Swift 核心、签名打包脚本、限定测试窗口、真实无头进程 | 设备持久注册、签名 daemon 与 Bridge 动作通道、实际应用适配、业务登录、下载和上传 |
| P4 6d71db6 | 人工项目会话限权 browser_task、审批及受限 CSV 交付代码 | computer_observe 和 computer_act 仍不对模型开放。缺少模型等待后的重观察、视觉预算、Skill、Workflow、定时任务、Leader 和 Bot 委派执行、真实 QA 与唯一发送回执 |
| P5 e0d1f71 | 系统管理员设备和规则、聊天记录、停止与请求接管、Electron 截图 | 完整角色向导、审核证据、人工归还、恢复重排、菜单与系统通知送达实测 |
| P6 6a397f7、83d3c9c、1921f70 及本次部署改动 | 分层选测、回归修复、诊断、临时备份恢复和包校验 | 生产隔离、设备签名公证、授权、事故复盘与至少一个完整工作日的真实混合试点 |

**放行决定为保持关闭。** 尚未证明终端、MCP、第三方脚本和同用户进程在目标镜像下的完整隔离。未实测 30 次本机接管 p95 ≤ 250 ms、断网期间零新增输入、双占用为零、未知效果零重放、跨任务敏感信息零泄露、等待审批零占屏、聊天首字 p95 增幅 ≤ 10%。未在真机进行锁屏、注销、快速切换、睡眠唤醒、外接屏变化、模态框、应用崩溃和运行期撤销 TCC 验证。模拟调度、合成网页与本地备份不构成真实业务验收。

### 首轮后续实施说明（历史记录）

```text
在 EnterpriseAgent 当前分支，先读 AGENTS.md、DEVELOPMENT_CONVENTIONS.md、MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md 和同目录 MAC_MINI_COMPUTER_USE_ACCEPTANCE.md，保护未提交修改，只读参考 OSS/codex。按 P0 到 P6 逐项补足验收表最后一列。保持新权限默认关闭，完成分层委派、真实任务调度和签名原生动作通道、应用适配与受控浏览器身份、等待模型释放及重观察、接管归还和未知回执对账、三工具与全部业务入口、视觉预算、共享与 QA 发送证据、分角色管理台和聊天恢复。仅在指定测试机上经人工批准测试真实输入，不可开启生产权限或自动重放不明效果。完成三语两主题两尺寸、分层及完整回归、签名部署、并发故障、备份恢复、30 次人工接管和一个工作日试点。保留每项证据和未通过门槛，按阶段独立提交并推送。
```

## 12 月 17 日按序补足

### P1 权限再验证

系统管理员建立上限，部门管理者限本部门、岗位和所属 Bot，Bot Owner 和 Manager 限本 Bot 的现有绑定。限制者无法改资源、身份、主机、扩大有效期、配额或动作，不能绕开既有逐次确认。写入在同一写事务内检查上限，原版本禁止更新及删除。并发冲突返回最新版本和本次涉及的变化键。已登记主机、出站目录、身份、会话 pin 与实时岗位工具对 browser_task 的预览及执行使用同一决策，设备不可用与重建会话分别给出原因。旧原生能力仍未开启，分级编辑器在 P5 接入。
本阶段使用 rust-test.py --scope case --jobs 4，ea-gateway 的 desktop_policy 与 tool_profile_enforcement 合计 10/10，18.20 秒。ea-core 29/29，17.18 秒，包含历史提示、Plan、FullAuto、混合工具入口。覆盖两个连接的写入竞争、部门负责人真实 HTTP 收窄、跨部门整批拒绝、版本不可篡改、旧会话预览、撤销与损坏配置。真实宿主隔离仍需在专机验证。撤回可由系统管理员按当前版本重新发布更严格策略，保留历史。

### P2 调度与对账再验证

P1 为 5064928。P2 增加逐请求公平认领、业务租约换主和控制台变化失效、后台过期扫描、逐动作读回与相同回执去重。浏览器未结步骤及原生未知回执阻断旧任务成功和重新认领。管理员可列举未知动作并提交核对摘要，不能用人工结论自动重放、冒充已交付或强制解隔离。重新登记要求可信本机确认清理、新实例和更大代次，未确认结果、旧身份或管理员停用均不接受。回退先停止新派发，保持隔离并保留 desktop_reviews。
rust-test.py --scope case -p ea-gateway --test desktop_recovery --test desktop_scheduler --test continuous_chat --test durable_run_recovery --jobs 4 通过 33/33，40.93 秒。包括双连接、1000 段、迟到旧授权、审批等待与超时、同回执重入、换主、控制台重建、清理不足和手动对账。以上只验证调度层，不等于真实 IPC 或物理断电验收。

### P3 受限本机驱动和浏览器

P2 已推送 0efb859。仅指定试验包可通过本机签名控制器调用 probe、reserve、execute。daemon 构建时显式设置 EA_PILOT_SIGNING_TEAM，与 EA_TEAM_ID 一致，另设 EA_SIGN_IDENTITY。pack-daemon-bundle.sh 签名暂存的 com.enterpriseagent.daemon。IT 验证并将 package-controller 的签名产物部署到 /Applications/EA Controller.app。package-test-bridge 须同时设置 EA_DESIGNATED_TEST_MACHINE、EA_PILOT_HOST、EA_PILOT_DEPARTMENT。单独打包并公证 EAFixture。授权、签名及机器就绪后本机人员显式归还才可接收。默认编译无原生准入。对端验证签名、父进程、挑战和命令、响应 MAC。只接受固定应用，编辑为可逆测试，导出为固定合成内容的单页 PDF，读回校验后归还，不支持任意文件、屏幕数据或用户提供的命令。
首次 Swift 编译因主线程隔离声明失败，调整为只在主线程运行动作。SwiftPM 12/12 和 release 构建通过，含 PDF 生成读回、错误机器/代次/时限。Cargo 初次锁检查报告同名多版本，离线按现有锁解析，仅增加本 crate 的三条依赖引用。rust-test.py --scope case -p ea-computer --jobs 4 1/1 通过；cargo check --locked -p ea-computer --target x86_64-pc-windows-msvc --jobs 4 通过。浏览器 npm test 5/5，新增同名下载的专用目录、独占句柄、回读和清理。未进行签名 XPC、真实 AX 操作、企业登录或宿主环境隔离验证。回退切换无签名团队绑定的默认构建，先暂停和复核，保留本机回执。

### P4 原生会话路径和委派

P3 为 279e713。新增签名试点构建的 computer_observe、computer_act 绑定，明确 read_file、导出另需 shared_publish，固定 com.enterpriseagent.fixture 与 fixture 身份。服务端按冻结工具、角色、实时策略、任务和输入版本执行审批，再排队、签名探测和保留、ACK、单次派发、核验、清理。每个模型调用单独排队，返回模型及共享发布前释放。请求取消时撤销未结束租约。PDF 和周报只发布固定前缀下的摘要命名版本。
工作流由已发布定义的 budget.desktop_project_id、desktop_targets 数组、allowed_tools 和岗位共同约束。绑定工作流的例程使用同一路径，不接受纯提示词直接委派。项目收件箱只接受可回溯的单跳 delegation，核对原始人类任务、有效投递、同项目及交集，保留原方审批。Skill 仍由会话工具最终授权。无有效业务上下文的来源拒绝。旧版客户端仍只看脱敏状态。
ea-gateway --lib 24/24，55.30 秒。desktop_policy、desktop_recovery、desktop_scheduler、tool_profile_enforcement、stage_f_workflow_pilot_e2e、bot_conversations_shared_artifacts、routine_main_chat_and_os_notification 共 30/30，104.69 秒。事件调整后 continuous_chat 与 tool_profile_enforcement 15/15，29.99 秒。此处为协议和既有入口回归，未用模型脚本冒充签名真机交付。未开放通用应用操作、登录、对外发送或视觉端点。回退先停用试点并等待未结任务核对，再恢复普通构建和会话。

### 第二轮 P5 管控与复核

前序提交依次为 5064928、0efb859、279e713、985f43b。系统管理的执行设备页可登记主机、配置浏览器槽位和测试适配器、按岗位生成六层授权、查看变更及历史版本、撤回和重新发布。部门与 Bot 管理员从部门或工具权限页收窄已有授权。例程预览提示发布范围。聊天保持原发送入口。

排障时先检查构建能力和最近心跳。排空或停用后仅当没有租约和未结桌面动作时才允许结束维护，仍需可信端重新连接。隔离设备不能强制启用。管理员在待核对列表核对原始证据并录入 SHA-256。浏览器任务必须先停止，复核与事件同事务落库，重复同一请求不产生第二条，禁止改写、删除或恢复原任务。升级时自动安装幂等触发器。回退前停用两条通道并保留账本。

- 初测发现普通 enable 可使离线设备越过限制，改为单独的 end_maintenance 并保留原拒绝断言。补齐英日文提示及 Rust 复核摘要类型后，case 模式 desktop_recovery、desktop_scheduler、tool_profile_enforcement 共 16/16，23.24 秒。桌面 typecheck 通过，desktop-controls 和 stage-c-tool-skill-governance 共 9/9，2.61 秒。
- Electron AppShell 合成数据，三语、明暗、1400×900 和 1080×700，每组检查设备、模板、历史及复核、Bot 收权、例程、聊天、两种侧栏通知。96 张原图，控制项横向溢出检查为零，按截图区域拼图目检未见遮挡乱码。聚焦本会话已读无提示，其他会话一个提示，隐藏时一次原生通知 IPC。未测试系统实际弹窗。开发机归档 MacMini-P5-m8.zip，SHA-256 为 73acebee31482d8ac7eb8af3a1acb1b9b33645357a6e8132c033b029aa1480bb。
- 截图不能证明实际装机、全角色联调、签名菜单键盘操作或真实设备权限撤销通过。

### 第二轮 P6 试点检查和恢复

P5 已推送 1a6fea0。本轮发现 reserve 到 ACK 之间的注册检查漏掉 reserving。修复后用实际队列验证有效部门能够在握手期间复核，其他部门仍被拒绝。仅签名试验构建且已开启指定主机时，每四秒独立发一次只读健康探测。更换实例必须代次递增、清理已证实、无活动请求或未知操作，不能越过管理员隔离。浏览器等待槽位期间若同 run 出现新的未结操作，数据库触发器会阻止第二个效果。

- 按隔离环境部署步骤采样。运行 `python3 deploy/desktop-pilot.py "$EA_DAEMON_HOME/data" --samples "$SAMPLES" --check`。只读一致性快照，按主机和操作类型列出队列与占屏含清理的分位数，旧记录归 legacy。缺指标、未完成的任务处置、时间倒置、未测基线、未达到阈值或无完成片段时返回 2。通过只表示数据检查通过，不能替代完整工作日或授权。旧版数据库先用同版本工具备份，升级启动后才运行本版诊断。
- 回退副本创建即写 REHEARSAL_ONLY，检查全部完成才写 CHECKS_COMPLETE。缺少任一标志均不能认定演练通过。仍有桌面会话固定授权时保持阻断，不能直接删账本降级。保留原服务目录和离线备份，人工处理相关会话。
- 分层 case 模式 desktop_recovery、desktop_scheduler、tool_profile_enforcement 共 17/17，28.96 秒。试点脚本和 Rust 测试入口各 4/4。临时独立目录 browser-worker stage 5/5，开关开启时激活被拒，关闭后激活、doctor 和回退均成功，未安装生产服务。

### 第二轮 P6 本机未知回执和接管

8aeebbd 推送后核对回退路径，发现仅网关处置不能解除本机未决记录。保持暂停，管理员先核对证据并在执行设备中登记处置。用服务数据目录所有者身份单独运行 `python3 deploy/desktop-pilot.py "$EA_DAEMON_HOME/data" --review-action "$ACTION_ID"`，只对已复核的原生操作返回本机效果 UUID 和证据 SHA-256。不要把输出并入监控。指定试验机的操作员在菜单“复核本机操作”逐个比对 UUID 与证据，核实清理后输入摘要。两端靠人工核对，操作员输入本身不能证明交付。自检操作没有网关 ID，使用独立自检记录。无证据、ID 不符或文件损坏时保持隔离。

- 复核仅追加 reviewed，不能变成 observed。执行中独占文件锁，重启后原效果仍不可重复。目录非私有、别名、文件破损和未结记录阻断归还。完成后仍需操作员单独归还，受隔离的旧实例需重新启动已签名 Bridge 并重新确认，管理员主动隔离不会自动解除。
- 监听仅限指定试验包且已具备系统授权，使用独立线程的只读事件端口，忽略本进程带标记的成对测试事件。未采集键值和坐标。监听丢失后实例永久隔离。诊断显示本实例最近最多 512 次有效租约内从检测到关闭输入的样本数和 p95，按毫秒向上取整。重复移动不计入同一次接管，尚未实测系统投递、在途输入和按键释放。
- Swift XCTest 15/15，release 构建 5.14 秒，三语 strings 均通过 plutil。32 轮直接调用状态机只验证撤销与去重，不能计入现场 30 次。试点脚本测试初次漏载 execution.sql，补齐实际迁移顺序后 5/5。加入签名预检前的无试验签名 daemon 包校验通过，SHA-256 为 d2f2fcc2715a6393c5c5d51ac4c8850ffef7deaccbbcf9f57e046ff13bc5c156。私有服务 readiness、演练副本、停服备份、校验还原、数据库摘要和二次启动全部通过。Bridge 独立打包，不含在此 daemon 压缩包内。

### 第二轮 P6 签名组件联检

ffad069 包含本机接管与人工复核。部署测试包时，在指定机器上设置 EA_TEAM_ID、EA_DESIGNATED_TEST_MACHINE、EA_PILOT_HOST、EA_PILOT_DEPARTMENT 和 EA_DAEMON_HOME，使用同一团队签名、公证并安装各组件。在系统权限授权前运行 `deploy/mac-bridge.sh verify-pilot "/已安装的测试程序路径/EAFixture.app"`。检查已安装的 daemon、Bridge、固定路径 Controller 和指定测试程序，核对机器、主机、部门、团队、可执行文件与应用协议。此命令不启动组件，不请求授权。通过后仍须实测 XPC 握手及运行时权限。未指定机器、机器不匹配和缺少二进制时拒绝，未写入临时用户目录。bash -n 通过，脚本测试 6/6。无真实证书，未验证正向签名链。

包含预检的常规关闭版交付包 ea-daemon-mac-mini-bundle.tar.gz，SHA-256 为 7230a99624e4b68f48f6b2f40273e0a1de2389fbb1f21de464b7a8572b214580。重新解包后再次运行 scripts/test_mac_pilot_restore.py，私有实例、备份恢复与二次启动通过。该包不具备试验桌面控制准入。

### 第二轮交付前回归

2026-12-17 晚，macOS arm64。Rust 和 Electron 的代码基线为 8aeebbd，运行工作区回归期间只补了独立 Swift 组件和部署脚本及其测试，分别在 ffad069、ab0ff87 重验。未使用生产权限或真实输入。开发机本地附件 MacMini-Second-Pass 收录组件摘要、通知状态、常规关闭版归档及校验文件，UI 原图单列于 MacMini-P5-m8.zip。

- `cargo build --locked --jobs 4 -p ea-daemon` 通过，最终增量 16.01 秒。桌面 `npm test` 包含 typecheck、Node 65 项、Vitest 22 文件 142 项和 build。Vitest 5.89 秒。部分无界面用例输出 WebGL 上下文警告。随后 `npm run smoke` 返回 ELECTRON_SMOKE_OK，有 336 条 GL_INVALID_VALUE 警告，未定位渲染原因。另用两个 Electron 窗口验证可见但失焦时仅一次原生 IPC 请求，无站内提示，未标已读。
- `swift test --package-path apps/mac-bridge` 15 项通过，XCTest 用时 0.039 秒。另执行 Swift release 编译。workers/browser 锁定依赖安装禁用安装脚本，`npm test` 5 项通过，6.67 秒，含两个真实 Chrome 无头进程使用合成站点的并行隔离。浏览器结果不证明企业身份登录或生产网络策略。
- `python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast --timeout 1200` 使用 standard 完整执行 cargo test --workspace，550.71 秒，退出 0，未重试。153 个测试程序、66 组 doctest。脚本汇总 220 条结果，4362 项通过，0 失败，12 项原有忽略。stderr_redirect_roundtrip_body 在子进程中另输出 1 条通过和 62 条过滤的汇总，外层也记录该项。扣除重复后 4361 项通过，含 doctest 8 项通过，12 项忽略中有 7 项为 doctest。未删减用例。构建与例程测试期间 watchdog 记录慢进程，未超时。
- rust-cache-report.py --deep 显示 target 59.67 GiB，debug 55.27 GiB，deps 139823 项，磁盘余 101.68 GiB。两项预警。--preview-clean 判定可预览，未清理或删除缓存。git diff --check 通过，参考库 HEAD 为 4e3df4509be64b0a549ad16947a1ee2636c601d7，状态干净。

### 现场顺序及可复制的后续实施说明

> 在 EnterpriseAgent 当前工作分支读取 AGENTS.md、DEVELOPMENT_CONVENTIONS.md、Mac mini 开发指南和验收文档顶部状态表。按 P1 至 P6 复核，保护现有修改，按阶段验证并推送。先完成受管执行身份隔离、应用与站点权限和账号配置，补全浏览器登录、受控表单上传、应用窗口和文档副本绑定、脱敏视觉预算、Keynote 真实交付。补充技能与多跳委派、接管重排、外发审批与唯一回执、角色全生命周期及旧会话封存回退。在指定测试机器由操作员配合验证团队签名、公证、系统授权、XPC、异常清理、慢推理时释放桌面、设备状态变化、30 次接管、真实周报及至少一工作日混合负载。先关闭能力做基线，分步启用，记录原始计数、性能与回退证据。不得把固定 PDF、模拟输入或合成站点当作业务通过。每阶段只跑相关测试，开发完成再全量回归。

### 12 月 17 日本机 Chrome 专项复验

用户指定当前 MacBook Pro 为独立测试窗口的验收机，系统权限由用户手动授予。只读检查确认原请求属于无项目及部门绑定的执行会话，主机、策略、会话固定授权均为空，两个开关默认关闭，未发生受管浏览器或桌面操作。旧的 browser_task 只支持指定周报站点。没有给旧会话增加能力。

实测 codesign 的 -R 后直接传内联规则会被当成路径。daemon 打包校验、部署联检和运行时 Controller 校验改为 -R= 内联要求，保留 strict、应用标识与团队约束。系统签名程序真实正反测试通过，ea-computer 2/2（3.57 秒），部署脚本测试 6/6。历史 daemon 包不含本次修复，不能用于本机签名试验。

#### 独立 Chrome 窗口专项结果

签名校验修复已推送 5f7bbc8。使用用户明确指定的 MacBook Pro、Personal Team 和本机 Apple Development 身份，独立构建 EA Chrome Pilot，签名后通过 codesign 严格校验。用户手动批准系统录屏。开发签名不等同于 Developer ID 或公证。该应用与常规 Bridge 使用不同 bundle ID，不注册服务，不接受网络、模型或 IPC 命令，不能启用生产能力。

复验时仅在指定电脑设置 EA_DESIGNATED_TEST_MACHINE 为已确认的 LocalHostName，执行 deploy/mac-chrome-pilot.sh。安装目标已存在时不覆盖。启动 ~/Applications/EA Chrome Pilot.app 后手动点“打开并搜索”。直接操作只发起固定公开查询，无自动键鼠输入。独立进程持有同一控制台文件锁，通过 NSWorkspace 启动安装的 Google Chrome，使用新的专用用户目录，关闭同步、扩展和默认应用。未使用个人浏览器会话。Chrome 应用身份和团队校验通过，额外的 codesign --strict 对已有 Chrome 框架的 FinderInfo 扩展属性报错，未改动已安装浏览器。未向终端或 Electron 申请权限。此构建只做交互式单次打开和取图，不推断未知锁屏状态为可无人值守。

- 首轮用户看到了 Google 结果并手动授权。第二次没有产出图片。增加仅含阶段枚举的 pilot-status.txt 后重新签名，第三次点击后记录 prompt、launching、attached、windowCount、titleMismatch、saved。取图以新 PID、签名、唯一可见前台窗口、标题和前后窗口标识及几何为条件，ScreenCaptureKit 限单窗。未抓取全屏，未将图片写进仓库或模型历史。
- 2026-12-17 19:39 CST，核实真实结果 PNG 1200×905，SHA-256 为 1f869864a9db28f5826d741bcc821e0aee2d1a11d7286ee2c12fae383819ee83。画面可读 OpenAI 官网、API Platform、ChatGPT 条目，右侧 AI 概览部分仍在加载。Swift 17/17，release 构建、三语资源检查和错误机器拒绝均通过。
- 图片按随机文件名保存在 ~/Library/Application Support/com.enterpriseagent.bridge.chromepilot/，需用户按需删除。本机测试停用时退出应用，在系统设置的屏幕录制权限中撤回 EA Chrome Pilot，删除独立测试应用即可。保留其他服务配置。
- 此证据只覆盖本机签名应用、独立 Chrome 搜索和截图。没有经由 DeepSeek、daemon、XPC 或正式租约发起，也未验证通用键鼠控制。原会话继续禁止新增权限。后续需要通过已授权项目会话、受限适配器和回执路径打通模型调用，禁止从 Shell 直接调用此应用代替授权。

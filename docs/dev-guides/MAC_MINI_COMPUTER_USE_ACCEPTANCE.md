# Mac mini 计算机操作验收记录

2026-12-16 起，依据 [P0 至 P6 指南](MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md)，起点 c879f6f。默认关闭。开发机上的自动化结果不得用于生产开通。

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

- SwiftPM 4 项通过，覆盖健康分支、授权代次、接管、不可重复副作用日志及签名要求构造。Bridge 独立菜单、物理机文件锁、活动监测、单测试窗口签名和 AX 读回、窗口限定取图、XPC 双端签名约束与暂停接口已构建。仅允许固定测试控件。XPC challenge 仅做协议回显，尚无配对密钥交换或网关原生动作通道。未开放通用键鼠、Keynote、登录、系统授权或原始画面。锁屏无法确认时拒绝。Swift 菜单仅做编译与资源检查。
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

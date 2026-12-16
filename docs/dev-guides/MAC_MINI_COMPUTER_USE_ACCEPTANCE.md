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

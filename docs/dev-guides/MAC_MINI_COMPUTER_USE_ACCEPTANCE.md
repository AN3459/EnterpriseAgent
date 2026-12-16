# Mac mini 计算机操作验收记录

2026-12-16 起，依据 [P0 至 P6 指南](MAC_MINI_COMPUTER_USE_AND_BOT_PERMISSIONS_DEV_GUIDE.md)，起点 c879f6f。默认关闭。开发机上的自动化结果不得用于生产开通。

## P0 基线

- 只读对照 Codex 4e3df45 的 computer_use、browser_computer_use_requirements、MCP 确认策略、ComputerActivityCell 的调用 ID 去重和中断测试。未修改参考库。
- Rust 分层 case 测试 desktop_legacy 1 项、tool_profile_enforcement 和 admin_console_and_rbac 共 9 项通过。首次用占位值采集 Block 0 摘要后固化 a34e8bfa…，同时覆盖旧 SessionMeta、Plan、FullAuto、空列表和原岗位预览、Viewer。
- Swift 6.2.1，swift test --package-path apps/mac-bridge 通过健康状态分支。deploy/mac-bridge.sh doctor 在开发机返回 locked_or_unknown，有控制台和显示，AX、输入投递与监听未授权，取图预检为真。未采集画面或注入输入。仅指定测试机器可运行 EAFixture --designated-test --self-test 验证自有文本框还原。
- 入口包括模型批次、注册表直接分派、MCP 二级调用、Shell/PTY、例程、工作流与 Bot 收件箱。分别检查会话固定目录、最终分派和可信执行端。原始操作不得进入 history、Office 图片、事件、推理日志、压缩或共享附件。未经隔离验证不能与任意代码同用户部署。
- 待查目标 mini 型号、系统镜像、MDM、登录和显示配置、睡眠/重启、证书与 Studio 视觉能力。回退可直接停用独立探针，不改变服务或系统设置。

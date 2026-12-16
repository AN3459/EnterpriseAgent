# 企业协作修复与验收记录

2026-12-16，macOS arm64。本轮按[开发指南](ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md)及交接清单执行。以 `66119bb` 加 Batch 3 工作树为最终测试对象。以下区分代码契约、本机实际执行和企业现场交付。尚无生产 IdP 登录、受控远端 PR 或目标硬件验收结论。

## 变更与回归路径

- 测试基础设施独立提交 `cd06743`。默认 standard，保留 doctest。加入缓存盘点、进程外超时诊断和启动分段日志。产品批次沿用这一配置。
- Batch 1 `c6e6a3f`。非部门 TeamBot 裸消息按队列处理，重复提交不再取消自己的 HOLD。桌面未 ACK 出箱按主体持久化，刷新时与已存消息核对，重试复用标识，登出清理。沙盒未知能力拒绝启动，Seatbelt 收紧 HOME 读取。队列 11、连续会话 10、持久恢复 13、忙时投递 4、完成 5、沙盒 6 项通过。
- Batch 2 `66119bb`。保留中间提交 `538de11`。部门 Git Relay 在执行时检查部门、服务身份、连接、授权与仓库范围，推送受 SHA 审批约束。部门身份不回退到个人 Hub。凭据由可信 IT 侧通过 `rotate_department_git` 注入，受修订与过期限制，只保留在内存，重启需重新供给。固定基线在拷贝前按源 HEAD 完整 SHA 校验，不能据此证明未提交文件与该提交一致。
- 共享条目迁移保留历史 NULL 项目，同部门同路径按项目区分。线程、回复、版本和共享读写沿会话解析项目并检查权限。排空停止新认领，投递使用稳定键 `bc_deliv_{delivery_id}`，按租约代次续期并匹配对应回合终态。通知和无需回复的结果提示禁止回调。长回合测试用 Tokio 虚拟时间推进 3 × 41 秒，验证越过初始 120 秒租约仍无重复认领，另一个回合结束不误结单。
- Workflow 由服务端 budget 决定核验要求，明确失败、核验为假或失败标签不能被模型声明覆盖。恢复记录父运行，复制已完成或有外部回执的步骤，保留开发者身份用于独立 QA 排除。重新运行从头执行。试点经真实接口取消第二步再恢复，检查首步执行次数和父子关系。模型可控，首步在沙盒实际跑本地 npm 断言，证据仅覆盖本地执行。
- Batch 2 定向通过 ea-core 27、managed_git_workspace 8、bot_conversations_shared_artifacts 5、stage_f_workflow_pilot_e2e 3、stage_a_enterprise_foundation 6、workflow_gateway_host 2、department_connector_rbac 3 项。
- Batch 3 接通桌面与协议，补强工作流提交和 PR 字段核对。首次全量暴露 department_routines 把模型声称的 PR 当作已完成。将原引用保留断言放到存储层独立验证，补测无工具证据及本地检查后伪造远端结果均需复核。两轮本地实际执行检验两项目幂等。该组定向 3 项通过。只有服务端工具报告的引用可作为外部回执，本地摘要不能证明远端已合并或 QA 已签收。

## 第 4 节核对范围

| 类别 | 本轮本机依据或现有入口 | 尚需补验或扩展 |
| --- | --- | --- |
| 迁移和部署 | 历史共享行兼容、父运行列、三种启动模式 | 生产旧库副本升级、依赖不足和重启恢复 |
| 组织管理 | 部门角色与授权回归 | 双管理员冲突、最后负责人和移除后的跨端失效 |
| 创建与归档 | 创建向导及归档入口沿用 | 模板和自定义路径失败回滚、接班与在途交接 |
| 工具配置 | 预览显示 provider_kind、模型和估算值 | 真实供应商逐请求核对、动态收紧及只读角色 |
| Skill | 沿用版本及依赖入口 | 真实依赖缺失、来源、结构化输出及回滚 |
| 身份和资源 | 服务身份与仓库授权检查 | 企业 IdP 与 IT 供密、轮换、撤权及重启 |
| 工作区与项目 | Git 申请、批准、拒绝、撤回、状态与 SHA 校验 | 受控远端实推、票据消费与失效、脏工作树 |
| 制品与知识 | 员工发布带预期版本，选两版按公共前后缀展示单段差异，标明截断 | 受众调整、申请权限全流程与知识审批联调 |
| Leader 与例程 | 下次执行、时区、上下文及输出预算、只读试运行计划 | 跨时区夏令时、真实路由、通知范围及扣费 |
| 任务跟踪 | 父运行关联、恢复与确认重跑 | 多端重连和远端动作成功后进程崩溃的去重 |
| 主动通知 | 当前、其他、隐藏窗口分流 | OS 实际送达、多端去重、过期深链 |
| 连续对话 | 重载、主体隔离、ACK、重试及清理 | 新旧端混用及断网长时连续发送 |
| 岗位协作 | 跨项目隔离、排空、续租、回合过滤和会话切换 | 跨机器传播、在线撤权与缓存失效 |
| 运维 | 最老排队时长与上次备份时间 | 恢复演练、故障归因、非管理员范围。备份时间不能说明恢复成功 |

## 最终验证

```sh
cargo build --locked --jobs 4 -p ea-daemon
(cd apps/desktop && npm test && npm run smoke)
python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast --timeout 1200
python3 scripts/rust-cache-report.py --deep
python3 scripts/rust-cache-report.py --preview-clean
```

daemon 增量构建 19.66 秒。桌面类型检查及构建通过，Node 65 项、Vitest 21 文件 137 项通过。legacy、personal_off、enterprise 三次均输出 ELECTRON_SMOKE_OK。Smoke 日志含 GL_INVALID_VALUE 警告，目标 GPU 仍需复查。

Electron 实窗加载 AppShell，使用隔离夹具提供状态和 IPC。en-US、zh-CN、ja-JP 各测深浅色与 1400×900、1080×700。每组检查 Git 申请、待决、可撤回、共享发布与版本差异、工作流、运维、例程、工具预览、通知展开和收起。120 张 PNG 的变更区域分组目检并核对 DOM 尺寸，未见遮挡、溢出或乱码。修正未翻译状态后已复看。前台当前会话自动已读且无提醒，其他会话一条浮层，隐藏窗口仅发出原生通知请求。IPC 截获仅证明请求发出。截图与校验表单独交付，未入库。

`EnterpriseAgent-Electron-20261216.zip` SHA-256 为 `f6059365506b93ed014f99c324a8452c6e03e88a0fad0db168d8bc7507706dff`。

最终全量退出 0，墙钟 443.254 秒，Cargo 增量编译 52.96 秒，其余约 390.29 秒含运行、启动和调度。默认 FSEvents 相关用例通过。脚本汇总 214 份结果，4337 通过、0 失败、12 项已有忽略。Cargo 日志有 148 个测试目标和 65 组 Doc-tests，另有 stderr_redirect_roundtrip_body 子进程单独汇报 1 项通过、62 项过滤。去掉该嵌套汇报后外层共 4336 项通过。standard 将文档测试计入总数，JSON 单列 doctest_counts 为零，按原始日志复核文档测试为 8 通过、7 个示例原有忽略。其余 5 个忽略为 APFS 文件名限制与子进程辅助入口。本轮未新增忽略或跳过套件。

最终深扫按 inode 去重，target 合计 33.92 GiB，其中 debug 约 29.85 GiB，接近 30 GiB 预警线。deps 21.80 GiB、78578 项，incremental 7.49 GiB，release 3.20 GiB。磁盘剩余 130.44 GiB。预算状态 ok，结束后只读预览 Safe=True，未执行清理。

[性能对照](RUST_TEST_PERFORMANCE_VALIDATION.md)中代表套件冷编译从 178.4 秒降至 154.0 秒，debug 从 5.44 降至 3.95 GiB。两轮全量的代码和缓存不同，尚不能据此推断长期提速比例。

## 回退

先排空、备份数据库和共享文件、验证同版本还原，暂停外部写入。按需倒序创建反向提交，逐次检查差异并跑对应回归。以下第一行定位本记录首次入库的提交，执行前核对提交主题。历史项目同名路径可能无法映射回旧唯一约束，需用升级前快照在隔离环境演练并核对新增数据。代码回退不会撤销远端操作。保留 538de11，不重置分支，不删除缓存。

```sh
batch3=$(git log -1 --diff-filter=A --format=%H -- docs/dev-guides/ENTERPRISE_ACCEPTANCE_REMEDIATION_VALIDATION.md)
git show --stat "$batch3"
git revert "$batch3"
git revert 66119bb
git revert c6e6a3f
# 仅需回退测试基础设施时另行执行
git revert cd06743
```

## 下一会话提示词

```text
请在 EnterpriseAgent 当前 HEAD 阅读 AGENTS.md、DEVELOPMENT_CONVENTIONS.md、docs/dev-guides/ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md、原协作指南、进度台账和两份验收记录。保留其他人的提交。按第 1 至 4 节复核队列、连续会话、沙盒、工具、Git、项目共享、投递及工作流，逐项处理本记录表中 14 类未验项。优先取得受控 IdP、IT 轮换、远端 Git 与独立 QA 回执，模拟崩溃重启并在真实 Mac mini 和 Windows 核验隔离与通知。禁止以模型声明、夹具或手写 SQL 证明业务交付。按第 5 至 8 节复核 T0 至 T4，在同机同集测冷暖中位数、三轮空间增长及低磁盘与中断恢复，未获新授权不清理。开发期跑相关用例，最终重建 daemon、跑含 doctest 的完整工作区、桌面测试、Smoke 和三语双色双尺寸 Electron 检查。保留首次失败、耗时、退出码和现场证据，更新 docs/dev-guides 下记录。基础设施与产品分开验证提交并推送 origin/main。
```

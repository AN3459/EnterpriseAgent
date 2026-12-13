# 推理调度和组织模型增量验收

按本轮约定，阶段内仅运行变更相关测试，所有阶段结束后再运行整套回归。以下结果来自临时目录、受控时钟、Mock 和本机 HTTP 服务。

## P1

- `inference_scheduler_e2e` 6 项覆盖同池模型别名、1/2/4 并发、排队与在途取消、队满、超时、断流、丢弃 future、panic 后复用、部门和用户轮转、老化、后台积压、根任务预算。不同来源用显式 Run 模拟，不代表真实设备吞吐。
- `inference_accounting` 3 项、`team_bot_busy_delivery_e2e` 4 项、`team_bot_shared_workspace_and_queue` 8 项通过。审批时业务队列保留、模型额度可用。侧问并行夹具明确设置两份模型额度。进度查询不调用模型。
- `block_zero_`、`inference_accounting_`、`distinct_repository_anchors` 过滤运行 6 项通过，含 503/429 重试和熔断。共 27 项。
- 首轮常量采用连续短请求 3 次、30 秒提升一级、90 秒后台告警、根任务 64 次调用、65536 生成 token、1 小时、深度 4、重试 8 次。子任务数沿用配置。未报告用量的 HTTP 调用保留预留量。可用 `EA_REVIEW_TOOL_AGENTS` 按逗号指定启用只读工具模板的 Agent ID，重建会话时生效。默认使用全量模板。
- 额度回收验证限于本进程。推理后端收到取消后是否继续计算、滞留时间与真实容量留待 P8 实测。上下文估计按序列化字节数和每图 2048 token 预留，需用部署模型分词器校准。

## P2

- 组织接口要求员工会话。新岗位通过创建、模板或克隆请求的可选 `placement` 对象指定 `department_id`、`expected_revision`、`job_code`、`workspace_policy`（`isolated` 或 `shared`）。岗位初始为私有草稿，不继承凭据。仅系统管理员可把既有岗位绑定到部门。关系写入带预期版本。
- `GET /api/departments/migration-preview` 只读，目录名称不授权。以明确主部门成员关系记录人工确认。归档保留资料并从可运行目录移除，未完成的停用清理在启动时重试。
- 禁用个人助手的隔离测试使用 `legacy`，把 `personal_agent_enabled`、`personal_routines_enabled` 和 `personal_connectors_enabled` 同时设为 false 后重启。原个人数据保留，禁用前资源状态记录在 `org_paused_resources`。启用开关不会成批恢复例程或连接器。生产模式在完成认证和资源授权前保持拒绝启动。
- 两套隔离 Electron smoke 通过。首次冷启动守护进程超过 6 秒，运行同一二进制的版本检查后按原时限重试。渲染日志有 WebGL 警告。三语言、双主题、两种窗口尺寸的[桌面检查图](evidence/inference-p2-desktop.png)使用模拟的无个人助手名册。检出搜索框仍提及 Boro 后修复并重新检查。
- 定向回归通过。部门生命周期 4 项，群聊和知识文档 6 项，多用户 3 项，管理权限 7 项，岗位创建和导入 5 项。桌面通过类型检查、34 项 Vitest 和 1 项侧栏检查。

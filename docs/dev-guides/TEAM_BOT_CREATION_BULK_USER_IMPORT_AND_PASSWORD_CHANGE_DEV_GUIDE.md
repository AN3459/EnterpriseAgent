# 新建 Team Bot 完整入口、Excel/CSV 批量导入企业员工与全员自助修改密码增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **文档位置约定**：遵守 [AGENTS.md](../../AGENTS.md) 与 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)，本指南存放于 `docs/dev-guides/`。
> **核心目标**：
> 1. **补齐创建 Team Bot 的一级入口与向导弹窗**：支持系统管理员与虚拟员工管理员从左侧栏、系统管理台与命令面板一键创建 Team Bot（支持岗位模板初始化与自定义创建，自动生成初始 `SOUL.md`、`MEMORY.md` 与共通代码工作区）；
> 2. **支持系统管理员通过 Excel (`.xlsx`) 或 CSV (`.csv`/`.tsv`) 批量导入企业员工**：内置零外部重依赖的 OOXML `.xlsx` 与多编码 CSV 解析器（兼容 Windows 中文 Excel `GB18030/GBK` 与 `UTF-8 BOM`）、表头自动映射、模板下载、导入前校验预览与事务级批量落库；
> 3. **支持所有已登录用户在应用内自助修改密码**：在「设置 -> 账号」提供原密码校验、新密码强度与一致性校验、跨设备旧会话自动吊销及安全审计记录。

---

## 一、现状核查与缺口定位

1. **缺乏创建 Team Bot 的直接 UI 入口，且模板接口误创建为个人私有 Bot**：
   - 左侧栏「虚拟员工」分组（`apps/desktop/src/renderer/views/sidebar-pane.tsx:399-406`）标题右侧**没有 `+` 新建按钮**（对比上方「群聊」分组有 `+` 按钮和空状态卡片），且当列表为空时整个分组直接隐藏；
   - 系统管理台「虚拟员工」标签页（`apps/desktop/src/renderer/views/modals/admin-console-panel.tsx:679-718`）也仅有存量列表，无新建按钮；
   - 后端虽然已有 `POST /api/agents`（`crates/ea-gateway/src/routes_ext.rs:1544`），但存在两处细节问题：
     1. 未校验 Team Bot `@handle` 重名冲突；
     2. 第 1654 行初始化记忆摘要时误传了 `&format!("group_boro:{}", profile.id)` 而非 `&profile.id`；
   - 同时 `POST /api/agents/from-template`（`crates/ea-gateway/src/templates.rs:230-231`）写死了 `kind: AgentKind::Personal`，无法直接用于从岗位模板创建企业级 `TeamBot`。
2. **员工管理仅支持逐个手填表单，无 Excel / CSV 批量导入能力**：
   - `admin-console-panel.tsx:387-437` 仅支持单条手工录入创建员工，面对几十上百名企业员工初始化效率极低。
3. **普通成员缺少内部自助改密能力**：
   - 目前仅系统管理员可在管理台单向重置他人密码（`patchUserRoleAndProfile.reset_password`），所有员工在「设置 -> 账号」（`apps/desktop/src/renderer/views/modals/settings-modal.tsx:265-324`）均无法验证原密码并自助修改个人登录密码。

---

## 二、功能一：妥善创建新的 Team Bot（多入口 + 模板/自定义一体化弹窗）

### 2.1 权限模型与三大触发入口

仅对具备 Team Bot 管理创建权限的角色开放（`caller.system_role` 为 `SystemAdmin` 或 `TeamBotAdmin`，前端复用 `isBotAdminOrAbove`）：

1. **入口 A — 左侧导航栏「虚拟员工」分组头 `+` 按钮（`apps/desktop/src/renderer/views/sidebar-pane.tsx`）**：
   - 移除外层 `teamBots.length > 0` 的硬隐藏条件：当 `teamBots.length > 0 || isBotAdminOrAbove` 时均渲染「虚拟员工」分组；
   - 在 `.sand-section-head` 右侧（仅 `isBotAdminOrAbove` 可见）放置 `<IconButton icon="plus" label={t('sidebar.newTeamBotAria')} size="sm" onClick={() => runtime.openModal({ kind: 'create-team-bot' })} />`（`data-testid="sidebar-create-team-bot"`）；
   - 当 `teamBots.length === 0 && isBotAdminOrAbove` 时，展示与群聊风格一致的空状态引导卡片「创建第一位虚拟员工」。
2. **入口 B — 系统管理台「虚拟员工」页顶部工具栏（`apps/desktop/src/renderer/views/modals/admin-console-panel.tsx`）**：
   - 在 `tab === 'bots'` 列表上方新增 `.sand-admin-toolbar`（含搜索过滤框 + 右侧主按钮 `data-testid="admin-create-team-bot"`「新建虚拟员工」），点击同样打开 `CreateTeamBotModal`。
3. **入口 C — 命令面板快捷指令（`apps/desktop/src/renderer/views/modals/command-palette-modal.tsx`）**：
   - 当 `isBotAdminOrAbove` 为真时注册快捷命令「新建虚拟员工 / Create Team Bot」。

### 2.2 后端创建与模板初始化加固（`crates/ea-gateway/src/routes_ext.rs` & `templates.rs`）

1. **加固 `POST /api/agents`（`routes_ext.rs:1544-1660`）**：
   - **必填与 Handle 唯一性校验**：
     - `req.name.trim()` 为空返回 `400 Bad Request`；
     - 规范化 `handle = sanitize_handle(...)`，当 `req.kind == AgentKind::TeamBot` 时，检查 `state.agent_store.list_all()` 中是否已存在 `a.kind == AgentKind::TeamBot && a.handle.eq_ignore_ascii_case(&handle)`（或与保留字 `boro` 冲突），若冲突返回 `409 Conflict`（`"Team Bot handle @... is already in use"`）；
   - **可选初始记忆种子（`initial_directives: Vec<String>`）**：
     - 在 `CreateAgentRequest` 中新增 `#[serde(default)] pub initial_directives: Vec<String>`；
     - 创建 `TeamBot` 时，修正原先第 1654 行的作用域错误：使用 **`&profile.id`** 初始化 `memory_store.reset_team_context_summary(&profile.id, "", &model)`；若 `initial_directives` 非空，逐条调用 `memory_store.upsert_detailed(MemoryScope::Agent, None, Some(&profile.id), Some(&caller.id), ... , MemoryTier::Profile, now)` 并刷新确定性摘要，使新 Bot 诞生即拥有干净完整的 `SOUL.md` 与 `MEMORY.md`！
   - **预先初始化共通代码工作区并实时推送**：
     - 当 `req.kind == AgentKind::TeamBot` 时，创建时立即调用 `state.resolve_team_bot_shared_workspace(&profile)` 确保 `<data_dir>/workspaces/team_bots/<agent_id>`（或指定的 `default_workspace_cwd`）就绪；
     - 调用 `state.notify_agent_state_changed(&profile.id, &["soulProfile", "soulDoc", "memoryDoc"])` 并对在线可见员工触发目录刷新，使新创建的公开/部门虚拟员工在同事侧边栏实时出现。
2. **扩展模板接口支持直接生成 `TeamBot`（`templates.rs`）**：
   - 在 `CreateFromTemplateRequest` 新增 `#[serde(default)] pub target_kind: Option<AgentKind>` 与 `#[serde(default)] pub visibility: Option<BotVisibility>`；
   - 当 `target_kind == Some(AgentKind::TeamBot)` 时校验 `caller.system_role.can_manage_team_bots()`，生成 `agt_team_*` ID、默认 `published: true`、`visibility: req.visibility.unwrap_or(BotVisibility::Organization)`，并将模板自带的 `memories` 写入 `MemoryScope::Agent`（`agent_id = profile.id`）。

### 2.3 新建虚拟员工弹窗设计（新增 `apps/desktop/src/renderer/views/modals/create-team-bot-modal.tsx`）

在 `AppModalState` 新增 `| { kind: 'create-team-bot' }` 并在 `app-shell.tsx` 挂载 `<CreateTeamBotModal />`，界面分为清晰紧凑的三个区块：

1. **区块一：快速模板选择条（可选一键套用或空白自定义）**
   - 顶部横向卡片展示「空白自定义」+ `listBotTemplates()` 返回的内置岗位模板（安全巡检、发版文档管家、后端架构维护、产品需求分析）；
   - 点击任一模板自动填入下方的名称、`@handle`、岗位头衔、职责简介、`SOUL.md` 核心人设指令、初始 `MEMORY.md` 长期规范与推荐开场提问，管理员可在提交前任意微调。
2. **区块二：身份与初始 `SOUL.md` / `MEMORY.md`**
   - **虚拟员工名称（必填）** + **`@handle` 唯一标识**（输入名称时若用户未手动改过 handle 则自动生成拼音/英文 slug，如 `secops-guardian`，实时提示重名错误）；
   - **岗位头衔 (`title`)** + **配色标识 (`avatar_color`)**（提供 6 个企业纯色圆点单选，无 Emoji）；
   - **职责简介 (`description`)**；
   - **`SOUL.md` 核心人设指令 (`instructions`，多行文本域，必填)**；
   - **初始长期规范 (`initial_directives`，可选多行，每行一条自动写入 `MEMORY.md` 的 `Standing Directives`)**。
3. **区块三：可见范围、协同治理与共通代码工作区**
   - **可见范围 (`visibility`)**：`全员公开 (organization)` / `同部门可见 (department)` / `仅授权成员可见 (restricted)`；
   - **共通代码工作区 (`default_workspace_cwd`)**：下拉选择“守护进程自动托管共享目录（推荐）”或 `listServerWorkspaces()` 中的服务端固定目录；
   - **默认模式与安全等级**：`Execute / Plan` + `AutoSafe / StrictAsk / FullAuto`；
   - **协同管理员 (`managers`，可选多选搜索)**：默认包含创建者本人，可勾选其他同事共同管理该 Bot。
4. **提交后体验**：
   - 调用 `runtime.createTeamBot(...)` 成功后关闭弹窗，自动选中新创建的 Team Bot 并进入其对话页，右侧栏立即可见其 `SOUL.md`、`MEMORY.md` 与「连接器与 MCP」（方便继续为其配置独立员工 Outlook / Gitea）。

---

## 三、功能二：系统管理员通过 Excel (`.xlsx`) 或 CSV 批量导入企业员工

### 3.1 零外部重依赖的 Excel (`.xlsx`) + 多编码 CSV 解析器（`apps/desktop/src/main/employee-spreadsheet-parser.ts`）

在 Electron 主进程侧（同时可直接被 Node 单测直接导入测试）实现纯标准库（基于 Node 22 内置 `node:zlib` + `TextDecoder`）表格解析模块 `parseEmployeeSpreadsheet(filename: string, bytes: Uint8Array): ParsedEmployeeSheet`：

1. **标准 `.xlsx` 解析（ZIP Central Directory + `zlib.inflateRawSync` + OOXML）**：
   - 定位 ZIP EOCD（`0x06054b50`）与 Central Directory（`0x02014b50`），按条目解压（支持 `method === 0` Stored 与 `method === 8` Deflate）：
     - `xl/sharedStrings.xml`：提取每个 `<si>...</si>` 内所有 `<t>` 节点拼接文本（兼容普通文本与富文本 `<r><t>` 分段，解码 `&amp;`、`&lt;`、`&gt;`、`&quot;`、`&apos;` 与 `&#...;` XML 实体）；
     - `xl/workbook.xml` + `xl/_rels/workbook.xml.rels`（兜底 `xl/worksheets/sheet1.xml`）：定位第一个工作表；
     - `xl/worksheets/sheet*.xml`：逐个 `<row>` 解析 `<c>` 单元格：
       - **关键防错点（稀疏空单元格列对齐）**：Excel 遇到空白单元格会直接省略 `<c>` 标签（如从 `C3` 直接跳到 `E3`），**必须**解析 `r="E3"` 中的列字母计算真实 0-based 列号（`A`->0, `Z`->25, `AA`->26），严禁按子节点顺序简单 `push` 导致后续列左移错位！
       - 支持 `t="s"`（查 `sharedStrings` 表）、`t="inlineStr"`（读 `<is><t>`）、`t="str"` / 无 `t` 数字值（如工号 `1001` 转为 `"1001"`，去除科学计数或 `.0` 伪尾缀）。
   - 若用户上传的是老旧二进制 `.xls`（OLE2 魔数 `D0 CF 11 E0`），返回清晰友好的本地化错误提示：“暂不支持旧版二进制 `.xls`（Excel 97-2003），请在 Excel 中另存为 `.xlsx` 或 `.csv` 后导入”。
2. **多编码 `.csv` / `.tsv` 解析（完美兼容中文 Windows Excel 导出的 GBK/GB18030）**：
   - **编码自动探测**：
     1. 检查 BOM：`EF BB BF` -> `UTF-8`（剥离 BOM）；`FF FE` -> `UTF-16LE`；`FE FF` -> `UTF-16BE`；
     2. 无 BOM 时先用 `new TextDecoder('utf-8', { fatal: true })` 解码；若抛出字节异常，自动回退使用 Node/V8 原生内置的 `new TextDecoder('gb18030')` 解码！彻底解决国内 HR 用 Windows Excel 导出 CSV 中文乱码/报错的痛点；
   - **分隔符与引号规范**：自动根据首行探测 `,`、`;` 或 `\t` 分隔符，严格遵循 RFC-4180 处理双引号包裹字段、字段内逗号/换行以及 `""` 转义引号。
3. **智能中/英/日表头映射**：
   - 首行非空行作为表头，按归一化别名自动映射到标准字段（大小写、空格、下划线、括号说明不敏感）：
     - `employee_id`（必填）：`工号`、`员工工号`、`员工编号`、`employee_id`、`employeeid`、`emp_id`、`staff_id`、`社員番号`
     - `display_name`（必填）：`姓名`、`员工姓名`、`名称`、`display_name`、`name`、`full_name`、`氏名`
     - `email`（选填/推荐）：`邮箱`、`企业邮箱`、`电子邮箱`、`email`、`work_email`、`mail`、`メールアドレス`
     - `department`（选填）：`部门`、`所属部门`、`department`、`dept`、`部署`
     - `role_title`（选填）：`职位`、`岗位`、`职务`、`头衔`、`role_title`、`title`、`job_title`、`役職`
     - `location`（选填）：`办公地点`、`地点`、`城市`、`职场`、`location`、`office`、`勤務地`
     - `manager_name`（选填）：`直属上级`、`上级`、`主管`、`汇报对象`、`manager`、`manager_name`、`上司`
     - `system_role`（选填）：`系统角色`、`角色`、`权限角色`、`system_role`、`role`（值支持 `system_admin`/`系统管理员`/`管理员`、`team_bot_admin`/`虚拟员工管理员`/`bot管理员`、`member`/`普通成员`/`员工`，缺省为 `member`）
     - `password`（选填）：`初始密码`、`密码`、`登录密码`、`password`、`initial_password`、`初期パスワード`
     - `id`（选填）：`账号id`、`principal_id`、`id`（未提供时后端按工号自动生成 `usr_<sanitized_employee_id>`）。

### 3.2 后端事务级批量导入接口（`POST /api/admin/users/bulk-import`）

在 `crates/ea-gateway/src/admin_routes.rs`、`agents.rs` 与 `lib.rs` 新增仅 `SystemAdmin` 可调用的批量导入路由：

1. **请求与响应结构（`ea-protocol` & `ea-types.ts`）**：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "snake_case")]
   pub enum BulkUserConflictMode {
       Skip,
       Update,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct BulkImportUserRow {
       /// 原始表格中的行号（如第 2 行起），用于精准定位错误报告
       pub row_number: usize,
       #[serde(default)]
       pub id: Option<String>,
       pub employee_id: String,
       pub display_name: String,
       #[serde(default)]
       pub email: String,
       #[serde(default)]
       pub department: String,
       #[serde(default)]
       pub role_title: String,
       #[serde(default)]
       pub location: String,
       #[serde(default)]
       pub manager_name: String,
       #[serde(default)]
       pub system_role: Option<SystemRole>,
       #[serde(default)]
       pub password: Option<String>,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct BulkImportUsersRequest {
       pub rows: Vec<BulkImportUserRow>,
       pub on_conflict: BulkUserConflictMode,
       /// 当某行未填 `password` 且为新建员工时使用的统一默认初始密码（至少 6 位）
       #[serde(default)]
       pub default_password: Option<String>,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct BulkImportRowFailure {
       pub row_number: usize,
       pub employee_id: String,
       pub reason: String,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct BulkImportUsersResult {
       pub created_count: usize,
       pub updated_count: usize,
       pub skipped_count: usize,
       pub failures: Vec<BulkImportRowFailure>,
   }
   ```
2. **批量落库与防冲突规则（`AgentStore::bulk_import_principals`）**：
   - 单次上限校验（例如单批最多 `2000` 行，防超大包滥用）；
   - 在单个 SQLite `TransactionBehavior::Immediate` 事务中加载现有 `directory` 并维护内存态实时索引（按 `lower(employee_id)`、`id`、`lower(email)`）：
     - 校验 `employee_id` 与 `display_name` 非空；
     - 批次内若出现重复 `employee_id` 或重复非空 `email`，将后出现的冲突行记入 `failures`（附带准确 `row_number`）而不中断其他合法行的导入；
     - 若 `employee_id`（或 `id`）已存在于系统中：
       - `BulkUserConflictMode::Skip` -> `skipped_count += 1`；
       - `BulkUserConflictMode::Update` -> 复用现有 `principal.id`，检查邮箱唯一性、**检查“禁止将系统唯一最后一名 `SystemAdmin` 降级为普通成员”**，更新姓名/邮箱/部门/职位/地点/上级/系统角色；仅当该行显式提供了非空 `row.password`（`>= 6` 位）时才更新密码，否则保留原密码不变！`updated_count += 1`；
     - 若为全新员工：
       - 生成确定性 `id = row.id.unwrap_or_else(|| format!("usr_{}", sanitize_id(&employee_id)))`（若极端情况 `id` 碰撞则追加后缀）；
       - 确定初始密码：`row.password`（非空）优先，否则取 `req.default_password`；校验初始密码长度 `>= 6`，不满足则记入 `failures`；
       - 校验邮箱格式与全局唯一性（若 `email` 为空，自动兜底生成 `{employee_id_lower}@enterprise.local` 以保持 `principals.email` 非空约束，员工登录后可随时在账号页绑定真实企业邮箱）；
       - 写入 `principals` 表，`created_count += 1`；
   - 事务提交后：对所有**新建员工**循环调用 `ensure_personal_assistant_for_principal(&state, &principal)` 自动预置其专属个人 `Boro` 助手，记录审计日志并通知在线客户端刷新人员目录。

### 3.3 管理台批量导入 UI 交互（`apps/desktop/src/renderer/views/modals/admin-console-panel.tsx`）

在系统管理台「用户 (`tab === 'users'`)」顶部工具栏，「添加用户」按钮旁新增**「批量导入」**按钮（`data-testid="admin-bulk-import-btn"`）：

1. **展开/弹出批量导入向导面板（`BulkUserImportDialog`）**：
   - **顶部工具条**：
     - 「选择 Excel / CSV 文件」按钮（调用主进程 `pickAndParseEmployeeSheet` 打开系统文件对话框过滤 `*.xlsx, *.csv, *.tsv` 并返回解析结果，同时支持直接拖拽 `.xlsx` / `.csv` 文件进入区域）；
     - 「下载 CSV 模板」按钮（一键保存含标准表头与 2 行示例数据的 UTF-8 BOM CSV 文件，Excel 双击打开不乱码）。
   - **解析预览与导入选项区**：
     - 展示汇总徽章：`共解析 N 行 · 有效 M 行 · 格式错误 K 行`；
     - 预览表格（前 50 行滚动预览）：展示行号、工号、姓名、邮箱、部门、职位、系统角色与行校验状态标签；
     - 若解析阶段已有缺失工号/姓名/表内重复邮箱错误，高亮列出错误行号与原因；
     - **导入策略配置**：
       - 已存在工号处理：`跳过已有员工（默认）` / `更新已有员工资料`；
       - 未填密码新员工的默认初始密码输入框（`<PasswordField />`，默认留空要求管理员填入至少 6 位初始密码，当表格中存在未单独填写密码的新员工行时必填）。
   - **确认执行与结果回执**：
     - 点击「开始导入（M 人）」调用 `runtime.mainRpc.bulkImportEnterprisePrincipals(...)`；
     - 完成后在面板内清晰展示回执统计：`新增 X 人 · 更新 Y 人 · 跳过 Z 人 · 失败 W 行`（若有失败行则列出具体行号与原因），并自动执行 `await load()` 与 `await runtime.refreshAuthAndCatalog()`，无需重启即可在用户列表、建群选人与权限分配中看到全部新员工。

---

## 四、功能三：所有用户均可在内部更改本人密码

### 4.1 后端自助改密接口与跨设备旧会话吊销（`crates/ea-gateway/src/agents.rs` & `routes_ext.rs` & `lib.rs`）

1. **`AgentStore::change_own_password`（`crates/ea-gateway/src/agents.rs`）**：
   - 定义结构化错误枚举 `ChangePasswordError`：
     - `NotFound`（404）
     - `InvalidCurrentPassword`（400 / 401：当前密码不正确）
     - `TooShort`（400：新密码长度不足 6 位或超过 128 位）
     - `SameAsCurrent`（400：新密码不能与当前密码相同）
   - 在 `TransactionBehavior::Immediate` 事务内：
     1. 查询 `SELECT password_hash FROM principals WHERE id = ?1`；
     2. 调用常量时间校验 `verify_password(&stored_hash, current_password)`，失败返回 `InvalidCurrentPassword`；
     3. 校验 `new_password.chars().count() >= 6 && new_password.chars().count() <= 128` 且 `!new_password.trim().is_empty()`；
     4. 调用 `verify_password(&stored_hash, new_password)`，若为 `true` 返回 `SameAsCurrent`；
     5. 计算新随机盐哈希 `let next_hash = hash_password(new_password)`，执行 `UPDATE principals SET password_hash = ?2 WHERE id = ?1`；
     6. **吊销其他设备历史会话**：执行 `DELETE FROM auth_sessions WHERE principal_id = ?1 AND token <> ?2`（传入当前请求的 `current_session_token`），返回被吊销的其他会话数量 `revoked_other_sessions: usize`！
2. **新增路由 `POST /api/auth/me/password`（`crates/ea-gateway/src/routes_ext.rs` & `lib.rs`）**：
   - 强制要求请求头包含有效非空 `X-EA-Session-Token`（与 `patch_my_profile` 一致，拒绝未登录裸 `X-EA-Principal` 请求）；
   - 若服务端配置了非空环境变量 `EA_DIRECTORY_AUTH_URL`（外部统一认证目录托管密码），返回 `409 Conflict`（`"Password is managed by external enterprise directory"`）；
   - 调用 `state.agent_store.change_own_password(&caller.id, &session_token, &req.current_password, &req.new_password)`；
   - 记录安全审计日志 `state.policy.log_human_decision("auth", "auth", &caller.id, "change_own_password")`；
   - 返回 `Json(json!({ "ok": true, "revoked_other_sessions": revoked }))`。

### 4.2 桌面端 RPC 与「设置 -> 账号」改密卡片（`apps/desktop/src/renderer/views/modals/settings-modal.tsx`）

1. **RPC 契约与 IPC 处理器**：
   - 在 `apps/desktop/src/shared/desktop-contracts/account.ts` 新增：
     ```ts
     changeMyPassword: rpcMethod<{ ok: boolean; revoked_other_sessions: number }>().args({
       current_password: nonBlankString,
       new_password: nonBlankString,
     }),
     ```
   - 在 `apps/desktop/src/main/ipc-handlers/account.ts` 转发 `http.post('/api/auth/me/password', args)`。
2. **「设置 -> 账号」新增全员可见的「登录安全 / 修改密码」区块（`settings-modal.tsx`）**：
   - 位于 `section === 'account'` 的个人资料卡片与权限卡片之间，**对系统管理员、虚拟员工管理员与普通成员全员开放**：
   - 若 `state.authSession?.source === 'external_directory'`：显示只读说明项“当前账号密码由企业外部统一认证目录管理”；
   - 本地目录账号（默认）：提供简洁折叠或内联表单（`data-testid="account-change-password-form"`）：
     - `<PasswordField />` 当前密码（`data-testid="account-current-password"`）
     - `<PasswordField />` 新密码（`data-testid="account-new-password"`，至少 6 位）
     - `<PasswordField />` 确认新密码（`data-testid="account-confirm-password"`）
   - 前端即时校验：
     - 新密码长度 `< 6` 时提示“新密码至少需要 6 个字符”；
     - 确认新密码与新密码不一致时提示“两次输入的新密码不一致”；
     - 新密码与当前密码相同时提示“新密码不能与当前密码相同”；
   - 点击「更新密码」（`data-testid="account-password-submit"`）提交成功后：
     - 立即清空三个密码框；
     - 展示本地化成功提示（若 `revoked_other_sessions > 0` 则提示“密码已更新，已自动下线其他设备上的 N 个登录会话”，否则提示“密码已成功更新”）；
     - 若原密码输错，将后端错误映射为清晰的三语本地化提示“当前密码不正确，请重新输入”。

---

## 五、开发规范与多语言要求

1. **严格遵守 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)**：
   - 所有新增 UI 文案、错误提示与模板说明必须同步补齐 `zh-CN.ts`、`en-US.ts`、`ja-JP.ts` 三语词典，确保键值与 `{placeholder}` 100% 一致；
   - UI 界面、状态标签与按钮文案中**严禁使用任何 Emoji**，统一使用现有 `Icon` 矢量图标或纯色几何圆点；
   - 切换登录账号或切换远程服务器地址时，自动清空密码表单、导入预览缓存与新建弹窗草稿状态。

---

## 六、自动化验收测试清单

1. **Rust 后端测试（新增 `crates/ea-gateway/tests/team_bot_creation_bulk_import_and_password.rs`）**：
   - **Team Bot 创建与权限验证**：
     - 普通成员调用 `POST /api/agents`（`kind: "team_bot"`）或 `POST /api/agents/from-template`（`target_kind: "team_bot"`）返回 `403 Forbidden`；
     - `TeamBotAdmin`（Carol）与 `SystemAdmin`（Alice）通过模板和自定义参数创建新 Team Bot 成功，自动生成独立共通工作区 `workspaces/team_bots/<id>`，初始 `SOUL.md` 与 `MEMORY.md`（`Standing Directives`）立即生效，重复 `@handle` 返回 `409 Conflict`。
   - **批量导入企业员工验证**：
     - 调用 `POST /api/admin/users/bulk-import` 导入 5 名员工（含新建、已存在工号 `skip` 与 `update` 两种模式、批次内重复邮箱错误行）；
     - 断言合法新员工可使用导入密码正常登录 `/api/auth/login` 且自动拥有专属个人 `Boro`；`update` 模式下未填密码的老员工原密码保持有效；试图通过批量导入把唯一 `SystemAdmin` 降级为 `member` 时被安全拦截记入 `failures`。
   - **全员自助修改密码与旧会话吊销验证**：
     - 普通员工 Bob 同时在设备 A（`token_a`）与设备 B（`token_b`）登录；
     - Bob 使用 `token_a` 调用 `POST /api/auth/me/password`：测试原密码错误被拒（`400/401`）、新密码过短被拒（`400`）、新旧密码相同被拒（`400`）；
     - 输入正确原密码与新密码改密成功后：断言 `token_a` 调用 `/api/auth/me` 依然有效，**`token_b` 调用 `/api/auth/me` 立即返回 `401 Unauthorized`**，且旧密码登录失败、新密码登录成功！
2. **Desktop 单测与组件测试**：
   - **表格解析单测（`apps/desktop/tools/test-unit.mjs`）**：
     - 内存构造真实 ZIP+OOXML `.xlsx` 字节流（含 `sharedStrings.xml`、富文本分段、数字工号以及省略空白 `<c>` 节点的稀疏行如 `A2, B2, E2`），断言 `parseEmployeeSpreadsheet` 精确还原各列无错位；
     - 测试 `UTF-8 BOM` 与 `GB18030` 编码的中文表头 CSV 字节流（含引号包裹逗号字段），断言中文姓名/部门零乱码解析并自动映射标准字段。
   - **React 组件测试（新增 `apps/desktop/src/renderer/__tests__/create-team-bot-import-and-password.test.tsx`）**：
     - 断言 `SystemAdmin` / `TeamBotAdmin` 在左侧栏「虚拟员工」标题旁及管理台「虚拟员工」页均可见新建按钮（普通成员不可见），打开 `CreateTeamBotModal` 选择岗位模板并提交后正确调用创建接口并跳转新 Bot；
     - 断言管理台「批量导入」预览面板正确展示有效行/错误行并提交 `bulkImportEnterprisePrincipals`；
     - 断言普通成员在「设置 -> 账号」可见修改密码表单，校验两次新密码不一致拦截及提交 `changeMyPassword` 后的成功反馈。

---

## 七、执行验收命令

```bash
cargo test --workspace
cd apps/desktop && npm test
```

全部通过后按 [AGENTS.md](../../AGENTS.md) 约定提交变更并推送至当前工作分支对应远端。

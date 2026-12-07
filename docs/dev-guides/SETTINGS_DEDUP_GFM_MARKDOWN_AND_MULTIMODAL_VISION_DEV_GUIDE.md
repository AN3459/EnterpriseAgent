# 设置去重（收敛至 `SOUL.md`/`MEMORY.md` 与单点 MCP）、GFM 表格渲染与多模态视觉输入增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **文档位置约定**：遵守 [AGENTS.md](../../AGENTS.md) 与 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)，本指南存放于 `docs/dev-guides/`。
> **核心目标**：
> 1. **消除配置入口重复**：将人设与记忆统一收敛至右侧 `SOUL.md` 与 `MEMORY.md` 档案卡片，移除 Bot 设置弹窗与全局设置中重复的人设、记忆和全局 MCP 配置入口；
> 2. **完整 GFM Markdown 气泡渲染**：彻底重构聊天渲染器 `MarkdownContent` 及配套 `.sand-prose` 样式，完整支持 GFM 表格（含流式输出态、列对齐、单元格内代码与转义竖线）、多级标题、引用块、任务列表、删除线与行内样式嵌套；
> 3. **打通多模态图片视觉理解（Vision）**：升级 `ea-llm` 与 `ea-core` 消息管线，将会话图片附件真正编码为 OpenAI Vision 标准 `image_url` 多模态内容块发送给具备多模态能力的模型，并对纯文本模型提供优雅自动降级。

---

## 一、现状问题与根因分析

### 1.1 人设、记忆与 MCP 配置三处重复

1. **人设配置重复**：
   - 右侧栏 `BotDetailsPane` 顶部的 `SOUL.md` 卡片（`apps/desktop/src/renderer/components/bot-brain-docs.tsx`）已完整承载并双向同步 `Name`、`Title`、`Role`、`Description`、`Instructions`（`crates/ea-gateway/src/soul_memory_docs.rs:232-259`）；
   - 但个人 Boro 右侧栏下方仍保留「人设与指令」入口（`bot-details-pane.tsx:980-984`），且 `BotConfigureDialog` 的 `OverviewTab`（`apps/desktop/src/renderer/views/tabs/overview-tab.tsx`）又重复提供了 `name`、`description`、`title`、`role`、`instructions` 表单。
2. **记忆配置三处重复**：
   - 右侧栏 `MEMORY.md` 卡片已承载 `Summary`、`Standing Directives`（`Profile`）与 `Learned Facts & Timeline`（`Log`）的查看与 Markdown 编辑，且待审批提案（`pendingReviews`）也已在右侧栏直接渲染（`bot-details-pane.tsx:389-436`）；
   - 但个人 Boro 右侧栏仍有「记忆库」入口（`bot-details-pane.tsx:992-996`），`BotConfigureDialog` 仍有 `memories` / `sharedMemories` 标签页（`tabs/memories-tab.tsx`），全局 `SettingsModal` 还有一个独立的「记忆」导入页（`settings-modal.tsx:39,991`）。
3. **MCP 配置三处割裂与重复**：
   - 每个 Bot 已有现代化的单点「连接器」（`tabs/connectors-tab.tsx`），支持个人/Team Bot 专属 Outlook、Gitea、MCP 预设模板、粘贴 JSON 片段及自定义 `stdio`/`http` 连接与一键探测；
   - 但全局 `SettingsModal` 仍保留了旧版简陋的「MCP 与钩子」表单（`settings-modal.tsx:37,779-918`），同时 Team Bot 的 `OverviewTab` 里还有一个手工敲逗号分隔名称的 `MCP 继承策略` 输入框（`overview-tab.tsx:228-250`），造成概念与入口重叠。

### 1.2 对话气泡无法渲染 Markdown 表格等 GFM 语法

1. **手写简易解析器缺失表格与常见块级语法（`apps/desktop/src/renderer/components/markdown-content.tsx:107-180`）**：
   - 当前 `MarkdownContent` 仅是一个 180 行的逐行扫描器，只识别 ` ``` ` 代码块、`#`~`###` 标题、顶层 `-`/`1.` 列表，以及 `` `code` ``、`**bold**`、`[label](url)` 三种行内语法；
   - 遇到 GFM 表格（`| 列1 | 列2 |\n| --- | --- |\n| 值1 | 值2 |`）时，直接落入第 167–179 行的普通段落兜底分支，用空格将所有行拼成单行 `<p>| 列1 | 列2 | | --- | --- | ...</p>`，表格结构完全丢失；
   - 同时缺失 `h4`~`h6`、`>` 引用块、`---` 分割线、`- [x]` 任务列表、`*斜体*`、`~~删除线~~` 以及段落内单换行保留。
2. **样式层缺失表格与排版样式（`apps/desktop/src/renderer/styles/components.css:925-995`）**：
   - `.sand-prose` 完全没有定义 `table`、`thead`、`tbody`、`th`、`td`、`blockquote`、`hr` 及横向滚动容器 `.sand-table-wrap` 的样式。

### 1.3 多模态模型无法理解对话中的图片内容

1. **会话层仅拼接了本地路径文本，未传递图像数据（`crates/ea-core/src/session.rs:928-931` & `1417-1466`）**：
   - `format_user_turn_with_attachments` 对 `att.kind == "image"` 仅向提示词追加了一行 XML 元信息：
     `<file id="..." name="pic.png" kind="image" mime="image/png" bytes="..." path="/.../attachments/..." />`；
   - 文本附件有 `<file_preview>` 内联文本且模型可调 `read_file` 读取，但图片是二进制格式，`read_file` 无法解码图像像素。
2. **LLM 协议层只支持纯字符串 `content`（`crates/ea-llm/src/types.rs:18-20` & `openai_compat.rs:54-57`）**：
   - `LlmMessage::User` 仅含 `content: String`；
   - `build_chat_completions_payload` 序列化 `/chat/completions` 请求体时，`role: "user"` 的 `content` 恒为纯文本字符串，从未构造 OpenAI Vision 标准的多模态数组（`[{"type":"text",...}, {"type":"image_url","image_url":{"url":"data:image/png;base64,..."}}]`），导致即便接入 GPT-4o、Qwen2.5-VL / Qwen-VL、Claude/Gemini OpenAI 兼容网关等视觉模型，模型也完全收不到图片像素。

---

## 二、具体代码修改方案

### 2.1 模块一：收敛人设、记忆至 `SOUL.md` / `MEMORY.md`，统一 MCP 配置入口

#### 2.1.1 升级 `SoulMemoryDocModal` 支持全局唤起与 `MEMORY.md` 辅助操作

1. **支持全局 Modal 直接打开 `SOUL.md` / `MEMORY.md`**：
   - 在 `apps/desktop/src/renderer/app-runtime/index.ts` 的 `AppModalState` 联合类型中新增：
     ```ts
     | { kind: 'brain-doc'; agentId: string; docKind: 'soul' | 'memory' }
     ```
   - 在 `apps/desktop/src/renderer/app-shell.tsx` 中渲染该弹窗：当 `state.modal?.kind === 'brain-doc'` 时，查找对应 `agent` 并挂载 `<SoulMemoryDocModal />`（使命令面板、深链及运行设置页即使在右侧栏折叠时也能直接打开 `SOUL.md` 或 `MEMORY.md`）。
2. **将唯一有价值的非编辑操作平滑迁入 `MEMORY.md` 弹窗顶栏（`apps/desktop/src/renderer/components/bot-brain-docs.tsx`）**：
   - 当 `kind === 'memory'` 且 `editable === true` 时，在 `SoulMemoryDocModal` 的模式切换栏右侧提供两个轻量级辅助按钮（不增加额外页面）：
     - **「Dream 整理」**（仅 `agent.kind === 'team_bot'` 时显示）：调用 `runtime.dreamAgentMemory(agent.id)` 后刷新当前 `MEMORY.md` 文档内容与版本号；
     - **「导入外部记忆」**（仅 `agent.kind === 'personal'` 时显示）：复用本地 Markdown/文本文件导入能力（可调用文件选择或展开轻量粘贴抽屉调用 `importExternalMemories`，导入后自动刷新 `MEMORY.md`）。

#### 2.1.2 精简 `BotConfigureDialog`、`OverviewTab` 与 `BotDetailsPane`

1. **重构标签页列表（`apps/desktop/src/renderer/views/modals/bot-configure-dialog.tsx`）**：
   - **个人 Boro (`PERSONAL_TABS`)**：移除 `'overview'`（人设）与 `'memories'`（记忆），仅保留无重叠的 3 个能力页：
     - `connectors`（连接器与 MCP）
     - `automations`（定时任务）
     - `skills`（技能）
   - **Team Bot (`TEAM_BOT_TABS`)**：移除 `'memories'`（共享记忆已由 `MEMORY.md` + 右侧栏待审批队列覆盖），将原 `'overview'` 重命名为**「运行策略」（`botConfig.tabs.teamRuntime`）**：
     - `overview`（文案改为：运行策略 / Runtime & Security）
     - `connectors`（连接器与 MCP）
     - `automations`（定时任务）
     - `skills`（技能配置）
     - 管理员专属保持不变：`secrets`、`access`、`channels`
   - **群聊 (`agent.kind === 'group'`)**：当从群聊右侧栏点击「定时任务」打开弹窗时，仅展示 `[{ id: 'automations', labelKey: 'botConfig.tabs.automations' }]`，不再回退显示个人 Boro 标签栏。
   - **兼容深链与旧入口跳转**：若外部传入 `initialTab === 'memories'`（或个人 Boro 传入 `initialTab === 'overview'`），自动转发为 `runtime.openModal({ kind: 'brain-doc', agentId, docKind: initialTab === 'memories' ? 'memory' : 'soul' })`。
2. **瘦身 `OverviewTab` 为纯粹的 Team Bot 运行与安全策略页（`apps/desktop/src/renderer/views/tabs/overview-tab.tsx`）**：
   - 移除与 `SOUL.md` 重复的 `description`、`title`、`role`、`instructions` 输入框；顶部放置一条简洁引导条：展示当前 `@handle` 与名称编辑，并附带按钮「在 `SOUL.md` 中编辑人设与指令」（点击切换到 `{ kind: 'brain-doc', agentId: agent.id, docKind: 'soul' }`）；
   - 移除与连接器页重复的 `mcp_inheritance` 下拉框与逗号分隔 `mcpList` 文本框；
   - 保留纯粹的运行期参数：`default_mode`（Execute / Plan）、`default_security`（AutoSafe / StrictAsk / FullAuto）、`isolate_worktree`、`allow_bot_collaboration`、`suggested_prompts`（快捷开场提示词）与「复制此虚拟员工（`duplicateAgent`）」。
3. **清理右侧详情栏重复入口（`apps/desktop/src/renderer/views/bot-details-pane.tsx`）**：
   - 在个人 Boro 的「助手设置」（第 977–1014 行）中，**删除** `details.persona`（「人设与指令」）和 `botConfig.tabs.memories`（「记忆库」）两张重复卡片；保留 `连接器与 MCP`、`定时任务`、`技能`、`模型/系统设置` 四项，与顶部的 `SOUL.md` / `MEMORY.md` 双卡片职责完全正交。

#### 2.1.3 统一 MCP 配置至 Bot「连接器与 MCP」，全局设置不再保留重复 MCP 表单

1. **增强 `ConnectorsTab` 统一纳管 MCP（`apps/desktop/src/renderer/views/tabs/connectors-tab.tsx`）**：
   - 将标签名与卡片标题统一呈现为**「连接器与 MCP」**（三语同步）；
   - 当前 Bot 专属的内建连接器（个人 Outlook / Team Bot 独立员工 Outlook & Gitea）与外部 MCP（预设模板、粘贴 `mcpServers` JSON、自定义 `stdio`/`http`）全部在此一站式管理；
   - 若守护进程上存在从工作区配置文件（如 `.mcp.json`、`config.toml`）自动发现或历史遗留的全局 MCP 服务（`state.mcpServers`），在 `ConnectorsTab` 底部以紧凑只读/开关列表「工作区自动发现的共享 MCP」展示（Team Bot 管理员可在此直接勾选当前 Bot 是否启用这些共享服务，内部自动更新 `agent.mcp_inheritance`，无需再去敲逗号分隔字符串）。
2. **清理全局 `SettingsModal` 中的重复页（`apps/desktop/src/renderer/views/modals/settings-modal.tsx`）**：
   - 从 `NAV_ITEMS` 中**移除** `'memory'`（第 39 行）和旧版 `'mcp'` 表单（第 37 行）；
   - 将原 `section === 'mcp'` 中仅系统管理员可用的**「生命周期钩子（Lifecycle Hooks：`PreToolUse` / `PostToolUse` / `SessionStart` / `Stop`）」**并入系统管理员的**「安全与审计（`security`）」**底部区块，使生命周期拦截策略与 Sentinel 安全审计同处一页、逻辑自洽；
   - 同步更新 `command-palette-modal.tsx`（第 55、92 行）：命令面板中的“记忆”命令直接打开当前 Bot 的 `MEMORY.md`，“连接器与 MCP”命令直接打开当前 Bot 的 `connectors` 标签页；
   - 同步更新 `apps/desktop/src/renderer/__tests__/settings-and-permission-layout.test.tsx`（第 201–209 行）：将原针对 `SettingsModal initialSection="memory"` 的断言更新为验证全局设置已移除重复的 `memory` / `mcp` 导航项且 `MEMORY.md` 弹窗承载导入入口。

---

### 2.2 模块二：完整支持 GFM Markdown 渲染（表格、引用、多级标题、任务列表与流式容错）

保持**零 `dangerouslySetInnerHTML`** 的纯 React 安全架构，避免任何 XSS 风险，同时无需引入外部重型运行时依赖：

#### 2.2.1 新增纯 TypeScript GFM AST 解析器（`apps/desktop/src/renderer/components/gfm-parser.ts`）

设计并导出经过完整单测覆盖的 `parseGfmBlocks(markdown: string): GfmBlock[]` 与 `parseGfmInlines(text: string): GfmInline[]`：

1. **GFM 表格（`table` 块）——重点解决**：
   - **表头与分隔行识别**：
     - 当第 `i` 行含有效管道分隔单元格，且第 `i + 1` 行匹配 GFM 对齐分隔行正则（支持首尾可选 `|`，各列形如 `:---`、`:---:`、`---:`、`---`，至少 1 个 `|`）时，进入表格块解析；
     - 解析每列对齐属性：`align: ('left' | 'center' | 'right' | null)[]`。
   - **安全单元格切分函数 `splitTableCells(line: string): string[]`**：
     - **严禁直接 `line.split('|')`**！必须按字符扫描：
       1. 忽略反引号行内代码区间（`` `...` `` 或 `` ``...`` ``）内部的 `|`（例如 LLM 输出 TypeScript 类型 `` `string | null` `` 时不得拆裂单元格）；
       2. 将转义竖线 `\|` 还原为字面量 `|`，不作为分列符；
       3. 去除行首与行尾包裹用的外层 `|`，对每个单元格做 `trim()`。
   - **流式输出（Streaming `TextDelta`）平滑容错**：
     - 在已识别出表头 + 分隔行后，后续连续非空行只要包含 `|`（即使流式输出尚未吐出句尾最后一个 `|`），立即按行渲染进 `<tbody>`；
     - 若某行单元格数量少于表头列数，自动补齐空单元格 `""`；若多于表头列数，截断或合并至末列，保证流式生成过程中表格不闪烁、不错位。
2. **其他完整块级语法**：
   - **围栏代码块（`code`）**：同时支持 ```` ``` ```` 与 `~~~`（支持最多 3 空格缩进及流式未闭合围栏直到文本末尾，并允许 4 反引号外层包裹内层 3 反引号）；
   - **多级标题（`heading`）**：支持 `#` 至 `######`（`h1`~`h6`）；
   - **引用块（`blockquote`）**：连续以 `^\s*>\s?` 开头的行合并为引用块，递归调用 `parseGfmBlocks` 支持引用块内嵌列表、代码与粗体；
   - **水平分割线（`hr`）**：匹配 `^\s*(?:-\s*){3,}$`、`^\s*(?:\*\s*){3,}$`、`^\s*(?:_\s*){3,}$`（注意在表格之后独立判定，不与无外框单列表格冲突）；
   - **有序/无序列表、二级缩进子列表与 GFM 任务复选框（`list`）**：
     - 支持 `- `、`* `、`+ ` 与 `\d+[.)]\s+`；
     - 支持 2~4 空格缩进的嵌套子列表；
     - 识别列表项前缀 `[ ] ` / `[x] ` / `[X] ` 渲染为只读任务复选框样式；
   - **段落换行（`paragraph`）**：段落内相邻非空行之间保留软换行（渲染为 `<br />`），不再用空格硬拼成一坨单行文本。
3. **完整行内语法（`parseGfmInlines`）**：
   - 按优先级解析：双/单反引号代码 `` `...` `` -> 链接 `[label](https?://...)`（支持圆括号平衡，如维基百科/文档链接） -> 裸 URL 自动链接 `https?://[^\s<]+` -> 粗斜体 `***...***` -> 粗体 `**...**` / `__...__` -> 删除线 `~~...~~` -> 斜体 `*...*`（避免误伤 `snake_case_identifier` 中的下划线）；
   - 粗体、斜体、删除线、链接文本与表格单元格内部均递归支持行内代码等嵌套格式。

#### 2.2.2 升级 `MarkdownContent` 组件与 `.sand-prose` 气泡表格样式

1. **更新 `apps/desktop/src/renderer/components/markdown-content.tsx`**：
   - 基于 `parseGfmBlocks` / `parseGfmInlines` 渲染语义化 React 节点；
   - 表格渲染结构：
     ```tsx
     <div className="sand-table-wrap" key={key}>
       <table className="sand-table">
         <thead>
           <tr>
             {block.headers.map((cell, colIdx) => (
               <th key={colIdx} style={block.alignments[colIdx] ? { textAlign: block.alignments[colIdx]! } : undefined}>
                 {renderInlines(cell, handleExternal, `${key}-th-${colIdx}`)}
               </th>
             ))}
           </tr>
         </thead>
         <tbody>
           {block.rows.map((row, rowIdx) => (
             <tr key={rowIdx}>
               {block.headers.map((_, colIdx) => (
                 <td key={colIdx} style={block.alignments[colIdx] ? { textAlign: block.alignments[colIdx]! } : undefined}>
                   {renderInlines(row[colIdx] ?? '', handleExternal, `${key}-td-${rowIdx}-${colIdx}`)}
                 </td>
               ))}
             </tr>
           ))}
         </tbody>
       </table>
     </div>
     ```
2. **补齐 `.sand-prose` 表格、引用块、分割线与防撑破样式（`apps/desktop/src/renderer/styles/components.css`）**：
   - 确保 `.sand-author-run__column` 与 `.sand-agent-bubble` 设置 `min-width: 0; max-width: 100%;`，防止超宽表格撑破聊天列表容器；
   - 新增 `.sand-table-wrap`（`margin: 10px 0; overflow-x: auto; border: 0.5px solid var(--sand-border-tertiary-translucent); border-radius: var(--sand-radius-lg); background: var(--sand-bg-elevated);`）；
   - 新增 `.sand-table`（`width: 100%; border-collapse: collapse; font-size: var(--sand-font-size-sm); line-height: var(--sand-line-height-base); font-variant-numeric: tabular-nums;`）；
   - 新增 `.sand-table th, .sand-table td`（内边距 `8px 12px`、细边框分隔、`th` 采用微弱底色 `var(--sand-bg-secondary)` 与 `font-weight: 600`、偶数行柔和斑马纹或悬停高亮，完美适配 Sand Light / Sand Dark 双主题）；
   - 同步补齐 `.sand-prose blockquote`（左侧强调竖线 + 次级文字色）、`.sand-prose hr`、`.sand-prose h4, .sand-prose h5, .sand-prose h6`、`.sand-prose del` 与 `.sand-task-checkbox` 样式。

---

### 2.3 模块三：打通多模态图片视觉输入（Vision Pipeline）

#### 2.3.1 协议与 `ea-llm` 多模态消息建模（磁盘轻量引用，请求时按需编码）

1. **在 `crates/ea-llm/Cargo.toml` 引入工作区已有的 `base64` 依赖**：
   - 添加 `base64 = { workspace = true }`。
2. **扩展 `LlmMessage::User` 支持图像引用（`crates/ea-llm/src/types.rs`）**：
   - **关键设计**：不要把数 MB 的 Base64 字符串直接塞进 `LlmMessage` 落盘到 `<session>/history.json`，而是存储轻量级磁盘引用 `LlmImageRef`，仅在发往 `/chat/completions` 时流式读取文件并编码为 `data:<mime>;base64,<b64>`！
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct LlmImageRef {
       pub attachment_id: String,
       pub filename: String,
       pub mime_type: String,
       /// Daemon 托管路径：`<data_dir>/sessions/<session_id>/attachments/...`
       pub storage_path: String,
   }

   #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
   #[serde(tag = "role", rename_all = "snake_case")]
   pub enum LlmMessage {
       System {
           content: String,
       },
       User {
           content: String,
           #[serde(default, skip_serializing_if = "Vec::is_empty")]
           images: Vec<LlmImageRef>,
       },
       Assistant {
           content: String,
           #[serde(default, skip_serializing_if = "Option::is_none")]
           reasoning_content: Option<String>,
           #[serde(default, skip_serializing_if = "Vec::is_empty")]
           tool_calls: Vec<ToolCallSpec>,
       },
       Tool {
           tool_call_id: String,
           name: String,
           content: String,
       },
   }
   ```
   - 提供便捷构造函数 `LlmMessage::user(content: impl Into<String>) -> Self` 与 `LlmMessage::user_with_images(content: impl Into<String>, images: Vec<LlmImageRef>) -> Self`；
   - 由于标注了 `#[serde(default, skip_serializing_if = "Vec::is_empty")]`，所有历史存量 `history.json` 反序列化 **100% 向后兼容**；现有测试中 `LlmMessage::User { content, .. }` 模式匹配仅需补上 `, ..` 或改调 `LlmMessage::user(...)`。

#### 2.3.2 图片格式嗅探与 SVG 智能分流（`crates/ea-core/src/session.rs`）

1. **抽取辅助函数 `extract_vision_images_from_attachments(attachments: &[AttachmentRef]) -> Vec<LlmImageRef>`**：
   - 遍历 `attachments`：
     - **SVG 特判**：若文件扩展名为 `.svg` 或 `mime_type == "image/svg+xml"`，它是 UTF-8 矢量 XML 文本，大多数 OpenAI Vision 接口（`image_url`）仅接受光栅图（PNG / JPEG / WEBP / GIF）而不接受 SVG。因此在 `format_user_turn_with_attachments` 中将 SVG 归入 `<file_preview>` 内联文本读取（≤ 32 KB），使所有模型都能精准读懂 SVG 结构，不放入光栅 `LlmImageRef`；
     - **光栅图片识别与魔数（Magic Bytes）校准**：对 `att.kind == "image"` 或扩展名为 `.png`/`.jpg`/`.jpeg`/`.webp`/`.gif` 的附件，读取文件头前 12 字节校准真实 MIME（`\x89PNG\r\n\x1a\n` -> `image/png`；`\xFF\xD8\xFF` -> `image/jpeg`；`RIFF....WEBP` -> `image/webp`；`GIF87a`/`GIF89a` -> `image/gif`；将非标准 `image/jpg` 统一规范化为 `image/jpeg`）；
     - 生成 `LlmImageRef` 列表。
2. **在 `Op::UserTurn`（`session.rs:928-931`）与跨 Bot 委派（`crates/ea-gateway/src/bot_router_impl.rs:380-410`）中挂载图片**：
   - `session.rs` 中：
     ```rust
     let llm_user_content = format_user_turn_with_attachments(&prompt, &attachments);
     let llm_images = extract_vision_images_from_attachments(&attachments);
     history.push(LlmMessage::user_with_images(llm_user_content, llm_images));
     ```
     （同时当用户未输入文字仅发送了一张图片时，`format_user_turn_with_attachments` 默认引导文案改为 `"请结合随消息附带的图片/文件进行查看与回答。"` 或英文中性提示 `"Please inspect the attached image(s)/file(s) and respond."`）；
   - **群聊天然打通**：`crates/ea-gateway/src/group_room.rs:983,1019` 的 `spawn_group_user_turn` 已经将 `attachments` 完整传给目标成员 Worker 的 `Op::UserTurn`，因此私聊（个人 Boro / Team Bot）与群聊（`@boro` / `@专员`）将同时获得图片视觉理解能力！
   - **跨 Bot 工具委派同步增强（`bot_router_impl.rs:380-410`）**：当主责 Bot 通过 `bot_send_prompt(paths=[...])` 将图片路径转发给专员 Bot 时，将 `copied_paths` 中的图片构造为 `AttachmentRef` 放入目标会话 `Op::UserTurn { attachments, .. }`，让被委派的专员 Bot 也能直接“看见”图片。

#### 2.3.3 OpenAI Vision 多模态请求序列化、历史窗口控制与纯文本模型自动降级（`crates/ea-llm/src/openai_compat.rs`）

1. **多模态 Payload 序列化 `build_chat_completions_payload_with_options(..., include_vision: bool)`**：
   - 为避免 30 轮超长对话每轮重复上传几十 MB 早期历史图片，仅对当前会话消息列表中**最近 6 张有效图片**编码二进制 `image_url`（更早轮次保留文本与 `<attached_files>` 记录）；
   - 当 `include_vision == true` 且某条 `LlmMessage::User` 含有有效图片（单图文件 ≤ 20 MiB 且磁盘文件可读）时，将其序列化为标准 OpenAI Multimodal Content Parts 数组：
     ```json
     {
       "role": "user",
       "content": [
         { "type": "text", "text": "<content 文本（含尾部的 system-reminder）>" },
         {
           "type": "image_url",
           "image_url": {
             "url": "data:image/png;base64,<STANDARD_BASE64>"
           }
         }
       ]
     }
     ```
   - 当该条 `User` 消息无图片（`images.is_empty()`）时，**保持序列化为原有的纯字符串 `"content": "..."`**，确保 100% 兼容所有服务端与 KV Cache 前缀命中！
2. **针对纯文本模型的双重保护与自动无感降级**：
   - **保护一（已知纯文本协议预判）**：当 `config.kind == ProviderKind::DeepSeek` 且模型名不含 `vl` / `vision`（如 `deepseek-chat`、`deepseek-reasoner`，官方接口仅接受字符串 `content`）时，自动以 `include_vision = false` 发送并在该轮文本末尾附注提示当前模型为纯文本模型、不支持直接读取图像像素，避免直接触发 `HTTP 400` 报错中断对话；
   - **保护二（`OpenAiCompat` 端点 400/422 自动回退重试）**：当 `config.kind == ProviderKind::OpenAiCompat` 且本次请求包含至少 1 个 `image_url` 块时，若上游返回 HTTP `400` 或 `422`（例如用户连接了本地纯文本 `qwen2.5-coder` vLLM / Ollama 实例，服务端拒绝数组格式 `content` 或 `image_url`），客户端自动以 `include_vision = false`（降级为纯文本字符串 `content` 并附注“当前连接的模型端点不支持多模态图片输入”）**透明重试一次**！
   - 这样：
     - 多模态模型（GPT-4o、Qwen2.5-VL / Qwen3-VL、Gemini、Claude、Grok-Vision、本地 MLX/vLLM 多模态模型等）首次请求即收到完整 `image_url` Base64 数据并准确理解图片内容；
     - 纯文本模型也绝不会因发图而崩溃报错。
3. **Token 估算与上下文压缩适配（`crates/ea-core/src/context.rs`）**：
   - `assemble_messages_for_call_with_peers`（第 677 行）：匹配 `LlmMessage::User { content, .. }` 追加 `<system-reminder>`，保持 `images` 完整不丢失；
   - `estimate_msg_tokens`（第 742 行）：对 `LlmMessage::User { content, images }`，在 `estimate_tokens(content)` 基础上按每张图片增加 `1024` tokens 视觉预算估算；
   - `MockLlmClient`（`crates/ea-llm/src/mock.rs`）：当收到带非空 `images` 的 `LlmMessage::User` 时，在 Mock 回复中包含确定性视觉识别摘要（例如 `[Vision: received N image(s): filename (mime)]`），方便端到端自动化测试直接断言多模态链路贯通。

---

## 三、自动化验收测试清单

1. **多模态视觉链路集成测试（新增 `crates/ea-gateway/tests/multimodal_vision_e2e.rs` 及 `ea-llm` 单测）**：
   - **Payload 结构单测（`crates/ea-llm/src/openai_compat.rs`）**：
     - 写入一张真实最小 1×1 PNG（`\x89PNG...`）到临时目录，构造 `LlmMessage::user_with_images("这张图里有什么？", vec![...])`；
     - 断言 `OpenAiCompat` 生成的 JSON 中 `messages[last].content` 为数组，第 0 项为 `{"type":"text","text":...}`，第 1 项为 `{"type":"image_url","image_url":{"url":"data:image/png;base64,..."}}`；
     - 断言无图片消息的 `content` 仍为纯字符串；断言 `DeepSeek` 纯文本模型自动降级为字符串 `content`。
   - **Mock OpenAI 兼容服务端 E2E 测试（`multimodal_vision_e2e.rs`）**：
     - 启动本地 Axum 模拟多模态 `/v1/chat/completions` SSE 服务端：校验收到的请求体确实含有 `image_url` 及解码后字节与上传 PNG 完全一致，返回图片描述流式响应；
     - 同时覆盖 **1v1 会话发图** 与 **群聊（Group Room）发图** 两种场景，断言模型均能收到真实图像 Base64 并返回图片理解结果；
     - 覆盖 **HTTP 400 纯文本端点自动降级测试**：模拟上游对数组 `content` 返回 `400 Bad Request`，断言 `OpenAiCompatClient` 自动以字符串 `content` 重试并正常完成对话。
2. **GFM Markdown 表格与富文本渲染测试（新增 `apps/desktop/src/renderer/__tests__/markdown-gfm-rendering.test.tsx`）**：
   - 测试标准 GFM 表格渲染为 `.sand-table-wrap > table.sand-table`，包含 `<thead>`、`<tbody>` 及左/中/右 `text-align` 对齐样式；
   - 测试单元格内包含行内代码管道符（如 `` | 类型 | `string | number` | ``）及转义竖线 `\|` 时**不会拆错列**；
   - 测试流式未完成表格（最后一行尚未输出末尾 `|`）仍能实时渲染进 `<tbody>`；
   - 测试 `h4`~`h6`、`>` 引用块、`---` 分割线、`- [x]` 任务列表、`*斜体*`、`~~删除线~~` 及粗体内嵌代码，且全程无 `dangerouslySetInnerHTML`。
3. **设置去重与单点入口测试（更新 `settings-and-permission-layout.test.tsx` 并新增断言）**：
   - 断言个人 Boro 右侧栏及配置弹窗不再出现重复的「人设与指令」和「记忆」标签页，顶栏保留 `SOUL.md` 与 `MEMORY.md` 卡片；
   - 断言 Team Bot 配置弹窗移除「共享记忆」标签页与 `OverviewTab` 中重复的人设指令/MCP 逗号输入框，保留运行与安全策略及「打开 `SOUL.md`」跳转；
   - 断言全局 `SettingsModal` 导航栏不再包含重复的 `memory` 与 `mcp` 项，生命周期钩子位于管理员 `security` 页，MCP 统一在各 Bot 的「连接器与 MCP」页配置；
   - 断言 `zh-CN` / `en-US` / `ja-JP` 三语词典键值与占位符校验 100% 通过且无任何 Emoji。

---

## 四、执行验收命令

```bash
cargo test --workspace
cd apps/desktop && npm test
```

全部通过后按 [AGENTS.md](../../AGENTS.md) 约定提交变更并推送至当前工作分支对应远端。

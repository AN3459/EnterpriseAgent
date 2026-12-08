# 企业级 Excel 与 PPT 深度理解、保真编辑、母版生成、多模态视觉自检与在线预览（方案 A）增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **文档位置约定**：遵守 [AGENTS.md](../../AGENTS.md) 与 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)，本指南存放于 `docs/dev-guides/`。
> **核心目标（方案 A 四层完整架构）**：
> 1. **第 1 层 · 上传即透视（OOXML 结构地图 + 原生精准检视）**：`.xlsx`/`.xlsm`/`.pptx` 进入会话时毫秒级自动注入「工作簿全景摘要 / 演示文稿大纲树」，并提供 `office_inspect` 同时读取单元格**显示值 + 原始公式**、合并区域与幻灯片 Shape 坐标树；
> 2. **第 2 层 · 三轨精准操作与母版驱动生成**：
>    - **轨道 A（保真局部修改）**：原生 `office_edit` 工具直接增量修改 OOXML XML，100% 保留原有样式、边框、数字格式、图表绑定与母版动画，自动标记 Excel `fullCalcOnLoad="1"`；
>    - **轨道 B（大表零幻觉计算与新建报表）**：Mac mini 守护进程预置受控 `office-venv`（`pandas` / `openpyxl` / `xlsxwriter` / `python-pptx` / `matplotlib` / `pypdfium2`），兼容 Seatbelt 沙盒；
>    - **轨道 C（企业母版驱动 PPT 生成）**：内置 3 套专业商务母版 + 支持管理员上传公司官方 `.pptx` 品牌母版，按语义版式槽位（Layout Slots）填槽与自适应缩字号（Auto-fit），彻底告别裸写坐标导致的丑陋排版；
> 3. **第 3 层 · 多模态视觉读图与「渲染 -> 视觉自检 -> 微调」闭环**：通过无头 LibreOffice（并发隔离 `UserInstallation`）+ `pypdfium2` 将指定 PPT 页或 Excel 表渲染为高清 PNG，在工具循环内直接注入多模态 Vision 帧供模型看图理解版面或自检文字溢出/重叠；
> 4. **第 4 层 · 专家级办公 Skill + 聊天气泡交付卡片与客户端内交互预览**：新增 `deliver_file` 工具将生成/修改的 `.xlsx`/`.pptx` 推送为气泡内可点击交付卡片，升级桌面端 `FileStageModal` 支持多 Sheet 表格交互预览、幻灯片翻页缩略图预览与远程一键下载。

---

## 一、总体数据流与架构设计

```mermaid
flowchart TD
    U["用户上传 .xlsx / .pptx 或发起生成需求"] --> D["第 1 层：Rust OOXML 语义透视引擎 (ea-office)"]
    D -->|"自动注入 1~2KB 结构地图"| C["Session Context (<office_attachments_digest>)"]
    C --> L["Agent 决策循环 (ea-core)"]

    L -->|"按区间查公式/读 Shape"| T1["office_inspect (只读，Plan/Execute 均可用)"]
    L -->|"改模板单元格 / 换 PPT 占位符 / 套母版建页"| T2["office_edit (100% 保真 OOXML Patch + 母版填槽)"]
    L -->|"万行统计透视 / 复杂新建"| T3["run_shell -> 受控 office-venv (pandas / openpyxl / python-pptx)"]
    L -->|"复杂页看图 / 生成后排版自检"| T4["office_render_preview (LibreOffice Headless -> PNG -> Vision 帧注入)"]

    T4 -->|"若发现溢出/重叠"| T2
    L -->|"完成产物交付"| T5["deliver_file -> EventMsg::AssistantAttachmentDelivered"]
    T5 --> UI["桌面客户端气泡交付卡片 + 多 Sheet 表格 / 幻灯片翻页在线预览 & 下载"]
```

### 关键工程约束（必读）
1. **严守 Block 0 KV-Cache 字节一致铁律**：所有新增内置工具（`office_inspect`、`office_edit`、`office_render_preview`、`deliver_file`）统一注册在 `crates/ea-core/src/context.rs` 的 `static_tool_definitions()` 中，确保 `block_zero_tool_definitions_are_byte_identical_across_agents_and_filters` 单测 100% 通过。
2. **工具循环内多模态视觉注入规范**：OpenAI 兼容接口（`/v1/chat/completions`）普遍不支持在 `"role": "tool"` 消息内放 `image_url`。因此当某步工具批次（如 `office_render_preview`）产出了视觉预览图 `Vec<LlmImageRef>` 时，必须在 `crates/ea-core/src/session.rs:1328-1339` 先按序推入全部 `LlmMessage::Tool`，紧接着追加一条内部 `LlmMessage::user_with_images("<visual_inspection_frames>...</visual_inspection_frames>", frames)`（不发射 `TurnStarted` 事件，不污染前端聊天列表），使任何多模态模型在下一轮推理中立即“亲眼看到”渲染后的幻灯片/报表图片！

---

## 二、后端核心模块设计与修改清单

### 2.1 新建或模块化 Office 引擎（`crates/ea-core/src/office/`）

在工作区依赖中引入轻量纯 Rust ZIP + XML 解析能力（`zip = "2"`、`quick-xml = "0.37"`，无需 C 编译器依赖），构建 `crates/ea-core/src/office/` 子模块：

#### 2.1.1 `excel.rs` —— Excel 结构透视与 100% 样式保真修改
1. **工作簿全景摘要 `summarize_workbook(path: &Path) -> anyhow::Result<WorkbookDigest>`**：
   - 解析 `xl/workbook.xml`、`xl/_rels/workbook.xml.rels`、`xl/sharedStrings.xml`、`xl/styles.xml` 与各 `xl/worksheets/sheet*.xml`：
   - 输出每个 Sheet 的：
     - 名称、有效已用行列边界（如 `A1:R12480`，非空行数/列数）；
     - 前 5 行非空表头与样本值（必须按单元格 `r="E3"` 列字母解码真实列索引，防止稀疏空单元格左移错位）；
     - 每列推断类型（`number` / `text` / `date_or_styled_num` / `formula`）及发现的公式模式示例（如 `F列含公式: =D2*E2`, `Row 12481含汇总公式: =SUM(F2:F12480)`）；
     - `<mergeCells>` 合并单元格范围清单（前 20 处）与命名区域 `<definedNames>`。
   - **自动上下文注入（`crates/ea-core/src/session.rs:1417`）**：在 `format_user_turn_with_attachments` 中，识别 `.xlsx` / `.xlsm` 附件后自动附加精简 XML 摘要 `<office_workbook_map name="...">...</office_workbook_map>`（单文件上限 2.5 KB，超长截断并提示使用 `office_inspect` 分页查看）。
2. **`office_inspect` 的 Excel 模式**：
   - 参数：`path`（支持工作区相对路径或当前会话 `attachments/` 绝对路径）、`sheet`（名称或 1-based 序号）、`range`（如 `"A1:H40"`，默认前 30 行 × 15 列）、`include_formulas`（默认 `true`）；
   - 返回结构化 JSON + Markdown 预览表，对含公式单元格同时输出 `{"cell":"F12","value":"128400","formula":"=SUM(F2:F11)","merged_into":null}`。
3. **`office_edit` 的 Excel 保真 Patch 模式**：
   - 支持操作：
     - `excel_patch_cells`：输入 `[{ "sheet": "Sheet1", "cell": "C5", "value": 42000 }, { "sheet": "Sheet1", "cell": "C15", "formula": "SUM(C2:C14)" }]`；
       - **保真实现铁律**：仅替换/插入目标 `<row>` 下对应 `<c r="C5">` 的类型属性 `t`、`<f>` 与 `<v>`（字符串可使用 `t="inlineStr"` `<is><t>...</t></is>` 避免破坏全局 `sharedStrings.xml` 索引！），**原封不动保留该 `<c>` 原有的 `s="..."` 样式索引**，且不触碰工作簿内的 `styles.xml`、`theme1.xml`、`drawings/`、`charts/`、条件格式与列宽 `<cols>`！
       - **公式自动重算铁律**：凡写入或修改过任何数据/公式单元格，自动清除受影响公式单元格的陈旧缓存 `<v>`，并在 `xl/workbook.xml` 的 `<calcPr>` 上强制设置 `fullCalcOnLoad="1"`，确保用户在 Excel / WPS / Numbers 打开时立即重算最新公式结果，绝不显示陈旧 `0`！
     - `excel_clone_sheet`：以工作簿内已有模板 Sheet 为蓝本完整克隆出一张新 Sheet（如从 `"1月模板"` 克隆出 `"2月周报"`），自动注册 `workbook.xml` 与 `[Content_Types].xml` 关系。

#### 2.1.2 `ppt.rs` —— PPT 版式大纲透视、保真文本/表格替换与企业母版填槽生成
1. **演示文稿大纲树 `summarize_presentation(path: &Path) -> anyhow::Result<DeckDigest>`**：
   - 解析 `ppt/presentation.xml`（获取 `sldSz` 画布宽高与比例，如 `16:9`）、`ppt/slideLayouts/*.xml`（可用母版版式清单）、`ppt/slides/slide*.xml` 与 `ppt/notesSlides/notesSlide*.xml`；
   - 输出每页的：页码、关联 Layout 名、推断页面标题、所有可见 Shape 列表（`shape_id`、`name`、`placeholder_type` 如 `title`/`body`/`ctrTitle`/`subTitle`/`tbl`/`chart`/`pic`、归一化位置占比 `{x_pct, y_pct, w_pct, h_pct}`、主字号 `pt`、文本摘要或表格行列数、图表标题）以及演讲者备注；
   - **几何溢出静态预检（`layout_warnings`）**：根据文本框像素宽高、字号 `sz`（1/100 pt）与中英文字符宽度估算行数容量；若某文本框预估高度超出框体高度 `> 15%` 或两个文本框严重重叠，直接在 `DeckDigest` 和 `office_inspect` 输出 `overflow_risk` 告警（即使在未安装 LibreOffice 的环境也能提供第一道排版防线！）。
   - 在 `format_user_turn_with_attachments` 中为 `.pptx` 附件自动注入 `<office_presentation_map name="...">...</office_presentation_map>`。
2. **`office_edit` 的 PPT 保真修改与母版组装模式**：
   - `ppt_patch_shapes`：按 `slide_number` + `shape_id`（或全局占位符替换 `replace_tokens: {"{{Q4_REV}}": "¥1,280万"}`）更新文本框段落、表格单元格文本、演讲者备注，或删除/重排/克隆指定页（`clone_slide` / `delete_slide` / `reorder_slides`）；
     - **样式保真铁律**：替换形状文本时，提取该 `<p:txBody>` 首段原有的 `<a:pPr>` 与首个 `<a:rPr>`（保留模板原有的字体、字号、字重、颜色、行距与项目符号），对新文本按换行生成 `<a:p>` 并复用该样式属性；可选开启 `autofit: true` 在 `<a:bodyPr>` 写入 `<a:normAutofit fontScale="85000"/>` 防止微幅超长撑出文本框。
   - `ppt_compose_from_template`：基于指定母版（`template_id` 或工作区 `.pptx` 母版路径）确定性生成专业演示文稿：
     - 支持语义化页面数组 `slides: [...]`，每页指定语义版式（`cover` / `agenda` / `section_divider` / `key_takeaways` / `two_column` / `three_cards` / `kpi_metrics` / `data_table` / `native_chart` / `timeline` / `closing`）及结构化槽位数据（`title`, `subtitle`, `kicker`, `bullets`, `columns`, `metrics`, `table: { headers, rows }`, `chart: { kind: "bar"|"line"|"pie", categories, series }`, `notes`）；
     - **字体跨平台双绑定**：所有母版与生成段落同时声明 `<a:latin typeface="Inter"/>` 与 `<a:ea typeface="PingFang SC"/>`（Windows 打开自动平滑回退微软雅黑，macOS 原生渲染苹方，彻底消灭中文方块字与宋体回退）。

#### 2.1.3 企业品牌 `.pptx` 母版库与管理接口（`crates/ea-gateway/src/office_routes.rs`）
1. **内置 3 套高质量编程生成标准 `.pptx` 母版**（守护进程启动时若 `<office_templates_dir>` 下不存在则自动生成标准 16:9 宽屏 `.pptx` 母版文件，零版权风险）：
   - `corporate_cobalt`：经典企业钴蓝商务风（深蓝主标题栏 + 高对比卡片网格 + 财务/汇报表格配色）；
   - `sand_editorial`：暖砂极简设计风（与 EnterpriseAgent 界面同源配色，适合产品规划与技术方案）；
   - `slate_executive`：深石板高管简报风（适合季度经营指标、安全复盘与架构评审）。
2. **企业自定义 `.pptx` 母版上传与绑定 API**：
   - 存储目录放在 `<data_dir>` 同级的受控只读模板目录（或 `<data_dir>/office_templates`，由宿主工具 `office_edit` 直接读取，不暴露数据库）：
   - `GET /api/office/ppt-templates`：列出所有内置母版 + 企业管理员上传的自定义母版（含每个母版自动解析出的 `layouts` 版式槽位清单与适用范围 `global` / `agent_id`）；
   - `POST /api/office/ppt-templates`（仅 `SystemAdmin` / `TeamBotAdmin` 可调用）：上传公司官方 `.pptx`（Base64，≤ 30 MB）、名称、描述与可选绑定的 `agent_id`；上传时校验合法 OOXML `.pptx` 结构并提取全部 `slideLayouts` 占位符契约；
   - `DELETE /api/office/ppt-templates/{id}`：删除自定义上传母版（内置母版不可删）。
   - 在会话启动 Block 1 Bootstrap（`crates/ea-core/src/context.rs`）中自动注入当前可用母版摘要 `<office_ppt_templates>...</office_ppt_templates>`，Agent 无需额外猜测即可直接调用公司官方母版！

---

### 2.2 无头 LibreOffice + `pypdfium2` 多模态视觉渲染与自检闭环（`office_render_preview`）

1. **工具定义 `office_render_preview`（注册于 `static_tool_definitions`）**：
   - 参数：
     - `path`: 工作区或当前会话 `attachments/` 下的 `.pptx` / `.xlsx` / `.pdf` 文件路径；
     - `pages`: 可选页码数组（1-based，如 `[1, 2, 4]`，单次最多渲染 `6` 页以保护多模态 Token 预算，默认渲染第 `1..=min(4, total)` 页）；
     - `dpi`: 可选清晰度（默认 `144`，范围 `96..=200`）。
2. **并发安全、零死锁的渲染管线实现**：
   - **第一步（Office -> PDF）**：若输入为 `.pptx` / `.xlsx`，探测 `EA_SOFFICE_BIN`（依次检查环境变量 `EA_SOFFICE_BIN`、`/Applications/LibreOffice.app/Contents/MacOS/soffice`、系统 `PATH` 中的 `soffice` / `libreoffice`、Windows `C:\Program Files\LibreOffice\program\soffice.exe`）：
     - **关键并发锁隔离**：每次调用必须创建独立临时配置目录 `temp_profile`，传入 **`-env:UserInstallation=file://<temp_profile>`**，配合 `--headless --nologo --nofirststartwizard --norestore --convert-to pdf --outdir <temp_out> <input_path>`，并施加 `30s` 超时保护！这能彻底避免多员工并发转换时 LibreOffice 因全局单实例 Profile 锁而挂起或报错退出；
   - **第二步（PDF 指定页 -> PNG）**：
     - 优先调用受控 Python 环境 `$EA_OFFICE_PYTHON` 中的 `pypdfium2` 将指定页渲染为 PNG 存入 `<data_dir>/sessions/<session_id>/attachments/.rendered/<uuid>_page_<n>.png`；
     - 若无 `pypdfium2`，自动回退系统 `pdftoppm -png -r <dpi>` 或 macOS 原生 `/usr/bin/qlmanage -t -s 1600` / Python Quartz；
   - **第三步（直接注入多模态 Vision 帧）**：
     - 工具返回结构化文本报告（包含已渲染页码、图片尺寸，以及 `ppt.rs` 静态几何预检出的任何 `overflow_risk` 提示），**同时在 `ToolExecOutcome` 中附带生成的 `Vec<LlmImageRef>`**；
     - `crates/ea-core/src/session.rs` 在该批次 `LlmMessage::Tool` 落盘后，立即追加 `LlmMessage::user_with_images` 视觉检视帧，使多模态模型在下一步直接看图检查：**文字是否压线溢出、双栏是否对齐、图表标签是否遮挡、配色对比度是否清晰**，发现瑕疵立即调用 `office_edit` 或 Python 脚本修正！
   - **未安装 LibreOffice 时的优雅降级**：
     - 若当前开发机未安装 LibreOffice，工具**不抛致命错误**，而是返回清晰的 `visual_renderer_available: false` 状态说明 + 完整的 `DeckDigest` / `WorkbookDigest` 静态几何排版风险检测结果（字数超限预警、框体坐标重叠检测），确保开发机与 CI 测试 100% 稳定运行。

---

### 2.3 Mac mini 守护进程部署预置受控 Office 运行时（`deploy/mac-mini-daemon.sh` & 沙盒适配）

1. **升级 `deploy/mac-mini-daemon.sh`**：
   - 在 `$base`（默认 `~/.enterprise-agent`，注意**位于 `$data` 目录之外**，天然兼容 macOS Seatbelt 沙盒读取权限）下自动维护独立 Python 虚拟环境 **`$base/office-venv`**：
     - 在 `install` 与 `update` 阶段，检测系统 `python3`（或 `uv`），幂等创建 `$base/office-venv` 并安装固定验证组合：`openpyxl`、`xlsxwriter`、`pandas`、`python-pptx`、`matplotlib`、`pypdfium2`（若目标机器处于断网环境，打印非阻塞提示并允许通过本地 wheel 目录 `$script_dir/wheels` 离线安装，绝不阻塞 `ea-daemon` 主服务启动）；
     - 自动探测 Mac mini 上是否已安装 LibreOffice（`/Applications/LibreOffice.app/Contents/MacOS/soffice`），并在 `mac-mini-daemon.sh status` 中清晰输出 `Office Python Runtime: ready/missing` 与 `LibreOffice Visual Renderer: ready/missing`（若缺失给出 `brew install --cask libreoffice` 一行提示）；
     - 将 `EA_OFFICE_PYTHON="$base/office-venv/bin/python3"` 写入环境并注入 `ea-daemon`。
2. **沙盒环境变量与 Block 1 能力广播（`crates/ea-sandbox/` & `crates/ea-core/src/context.rs`）**：
   - 在 `run_shell` 执行子进程时自动设置 `MPLCONFIGDIR=<session_tmp>/mpl` 与 `PYTHONIOENCODING=utf-8`（防止 `matplotlib` 在 Seatbelt 下尝试写 `~/.matplotlib` 报权限拒绝）；
   - 在会话 Block 1 Bootstrap 中自动注入 `<office_runtime>`：告知模型 `$EA_OFFICE_PYTHON` 的精确可执行路径（模型跑 Pandas 大表计算或复杂图表生成时直接调 `$EA_OFFICE_PYTHON script.py`，零缺包报错）。

---

### 2.4 内置两套专家级办公纪律 Skill（`crates/ea-extensions/src/skills.rs`）

在系统内置默认技能目录中新增并默认对个人 Boro 与新建相关 Team Bot 开放激活两套高质量 `SKILL.md`：

1. **`enterprise-excel-analyst`（企业级 Excel 分析与财务级制表规范）**：
   - **读表纪律**：先读自动注入的 `<office_workbook_map>`，再用 `office_inspect` 查看关键区域的**公式与表头**，严禁盲猜列含义；
   - **计算纪律**：超过 10 行的求和、分组汇总、同比环比、异常值筛查**必须**使用 `$EA_OFFICE_PYTHON`（Pandas）执行精确计算，**严禁大模型心算任何汇总数字**；
   - **交付纪律**：
     - 若用户提供了现有模板 `.xlsx`，优先使用 `office_edit(excel_patch_cells / excel_clone_sheet)` 原地保真填数，绝不推倒重写破坏模板样式；
     - 若从零创建新 `.xlsx`，汇总行/派生列**必须写入真实 Excel 活公式**（如 `=SUM(C2:C50)`、`=IFERROR((D2-C2)/C2, 0)`）而非写死静态数值，同时冻结首行（`freeze_panes`）、按内容自适应列宽（中文按双倍宽度留余量）、设置规范的千分位 `#,##0.00` 与百分比 `0.0%` 数字格式；
     - 完成后**必须**调用 `deliver_file` 将结果推送为对话交付卡片。
2. **`enterprise-ppt-architect`（企业级演示文稿结构设计与视觉质检规范）**：
   - **叙事与密度纪律**：遵循金字塔原理，每页标题必须是**一句话核心结论（Action Title）**而非空洞名词；单页正文控制在 3~5 个要点，每个要点不超过 25 字，严禁把大段文档原封不动贴进幻灯片；
   - **版式与母版纪律**：
     - 若用户提供了现有 `.pptx` 修改需求，使用 `office_edit(ppt_patch_shapes)` 保真修改；
     - 若新建 `.pptx`，优先选用企业上传的品牌母版（次选内置 `corporate_cobalt` / `sand_editorial` / `slate_executive` 母版）通过 `office_edit(ppt_compose_from_template)` 生成，且全篇保持至少 3 种以上版式节奏变化（封面 -> 核心指标/双栏对比/数据表或原生图表 -> 行动路线图），禁止全篇一字排开纯项目符号页；
   - **视觉自检闭环纪律**：生成或大改 `.pptx` 后，在最终回复前调用 `office_render_preview` 检视渲染效果（或几何溢出报告）；若发现文字压边、重叠或排版拥挤，先精简文案或切换版式修复，确认干净后再调用 `deliver_file` 交付给用户。

---

## 三、会话产物交付卡片与桌面客户端内交互预览

### 3.1 `deliver_file` 工具与气泡内交付文件卡片

1. **新增内置工具 `deliver_file`（`crates/ea-core/src/tools.rs`）**：
   - 参数：`path`（工作区内的生成/修改后文件路径，如 `"reports/Q4经营分析.xlsx"` 或 `"deck/季度汇报.pptx"`）、`label`（可选简短交付说明）；
   - 执行逻辑：校验路径位于当前会话允许的工作区范围内且文件存在（≤ 50 MB），将文件复制到 `<data_dir>/sessions/<session_id>/attachments/<att_id>_<filename>` 并登记入 `attachments/index.json`，发射全新事件：
     ```rust
     EventMsg::AssistantAttachmentDelivered {
         attachment: AttachmentRef,
         label: Option<String>,
         speaker: Option<MessageAuthor>,
     }
     ```
2. **扩展附件分类支持 Office 专属类型（前后端一致）**：
   - 在 `classify_mime_and_kind`（`crates/ea-gateway/src/attachments.rs:69`）与前端 `classifyAttachmentKind`（`apps/desktop/src/renderer/chat-composer-draft-flow/attachments.ts:63`）中细化或识别扩展名：
     - `.xlsx` / `.xlsm` / `.xls` -> 标准 MIME，前端文件卡片与右侧「共享文件」显示清晰的 `XLSX` 表格图标徽章与工作表数量；
     - `.pptx` / `.ppt` -> 标准 MIME，显示 `PPTX` 演示文稿图标徽章与页数。
3. **聊天气泡内直接渲染助手交付卡片（`transcript-store/index.ts` & `transcript-stage.tsx`）**：
   - `AssistantTurnItem` 新增 `deliveredAttachments?: AttachmentRef[]`，消费 `EventMsg::AssistantAttachmentDelivered`（兼容历史 `rollout.jsonl` 回放）；
   - 在助手回复气泡底部直接渲染 `<MessageAttachmentGrid align="left" ... />`：员工在自己的 Windows / Mac 电脑上哪怕远程连着 Mac mini 守护进程，也能在气泡里**一键点击在线预览**或**一键下载到本地**！

### 3.2 后端结构化 Office 预览端点与前端 `FileStageModal` 交互升级

1. **新增预览数据接口 `GET /api/sessions/{id}/attachments/{att_id}/office-preview`（`crates/ea-gateway/src/attachments.rs`）**：
   - **当目标附件为 `.xlsx` / `.xlsm` / `.csv` / `.tsv` 时**：
     - 返回 `OfficePreviewPayload::Workbook`：包含全部 Sheet 名称列表，以及每个 Sheet 前 `200` 行 × `30` 列的网格单元（`value`、可选 `formula`、合并跨度 `row_span`/`col_span`、对齐提示 `is_numeric`）与总行列数 `total_rows`/`total_cols`、`truncated` 标记；
   - **当目标附件为 `.pptx` 时**：
     - 返回 `OfficePreviewPayload::Presentation`：
       - 若守护进程 LibreOffice 可用，按需将各页渲染并缓存到 `<session>/attachments/.previews/<att_id>/slide_<n>.png`（带文件 `mtime` 缓存键，秒开不重复渲染），返回每页的 `image_data_url`（或图片子路由 URL）+ 页标题 + 演讲者备注；
       - 若守护进程未装 LibreOffice，无缝返回每页的结构化 `SlideWireframe`（画布宽高比 + 每个 Shape 的归一化百分比坐标 `{x_pct, y_pct, w_pct, h_pct}`、字号、文字/表格内容与演讲者备注），保证任何环境下点开 `.pptx` 都有清晰的 16:9 幻灯片可视化翻页预览！
2. **升级桌面端 `FileStageModal`（`apps/desktop/src/renderer/components/attachment-viewers.tsx`）**：
   - 检测到 `.xlsx` / `.csv` / `.tsv` 时渲染 **`<ExcelStageViewer />`**：
     - 顶部/底部 Sheet 标签切换栏（如 `Sheet1` | `Q4汇总` | `明细`）；
     - 带冻结 `A, B, C...` 列头与 `1, 2, 3...` 行号的整齐数据网格（支持合并单元格 `colSpan`/`rowSpan`、数字等宽右对齐 `tabular-nums`；含公式的单元格右上角带微缩 `fx` 标记，悬停显示原始公式如 `=SUM(C2:C14)`）；
     - 底部状态栏显示 `总计 12,480 行 × 18 列（当前预览前 200 行）` + 右上角「下载到本地」按钮。
   - 检测到 `.pptx` 时渲染 **`<PptStageViewer />`**：
     - 左侧幻灯片缩略图导航栏（`1 .. N` 页，支持键盘上下/左右方向键翻页），主舞台按 16:9 画布展示高清渲染图（或无 LibreOffice 时的结构化 16:9 版式卡片），下方可折叠查看当前页「演讲者备注（Speaker Notes）」+ 右上角「下载到本地」按钮。
3. **企业 PPT 母版管理 UI（`apps/desktop/src/renderer/views/modals/settings-modal.tsx`）**：
   - 对 `SystemAdmin` / `TeamBotAdmin` 提供简洁的「办公与 PPT 母版」配置卡片：展示 3 套内置商务母版与已上传的企业自定义 `.pptx` 母版列表（含自动识别出的版式数量），支持一键上传公司 `.pptx` 母版或删除自定义母版。
4. **严格遵守 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)**：
   - 新增所有 UI 词条同步写入 `zh-CN.ts`、`en-US.ts`、`ja-JP.ts`，占位符 100% 对齐，**零 Emoji**。

---

## 四、自动化验收测试清单

1. **Rust 办公引擎单测与集成测试（新增 `crates/ea-core/src/office/tests.rs` & `crates/ea-gateway/tests/enterprise_office_excel_ppt_e2e.rs`）**：
   - **Excel 公式透视与 100% 样式保真修改测试**：
     - 编程构造一份含 2 个 Sheet、自定义单元格样式 `s="3"`、合并单元格 `A1:D1` 及汇总公式 `<f>SUM(B3:B5)</f>`（旧缓存 `<v>60</v>`）的 `.xlsx`；
     - 验证上传并发送消息后，LLM 收到的用户上下文自动包含 `<office_workbook_map>`（准确列出 2 个 Sheet 与公式列）；
     - 调用 `office_inspect` 断言同时读出 `value` 与 `formula: "=SUM(B3:B5)"`；
     - 调用 `office_edit(excel_patch_cells)` 修改 `B3 = 100` 并新增公式格：断言修改后的 `.xlsx` 中原样式属性 `s="3"` 与合并单元格 `<mergeCells>` **100% 保留未丢失**，陈旧 `<v>` 已清理且 `workbook.xml` 已写入 `fullCalcOnLoad="1"`！
   - **PPT 母版生成、保真替换与排版溢出检测测试**：
     - 测试管理员通过 `POST /api/office/ppt-templates` 上传自定义 `.pptx` 母版并自动解析出 `layouts` 清单；
     - 调用 `office_edit(ppt_compose_from_template)` 生成一份 4 页汇报 `.pptx`（封面、KPI 指标页、数据表格页、总结页），再用 `office_inspect` 验证页数、各页文本与 `PingFang SC` / `Inter` 字体节点完整；
     - 调用 `office_edit(ppt_patch_shapes)` 替换模板页中的 `{{PROJECT_NAME}}` 占位符，断言原段落 `<a:rPr>` 字号与颜色属性完整保留；
     - 构造一个塞入超长 800 字文本的狭小文本框，断言 `summarize_presentation` 准确检出 `overflow_risk`。
   - **多模态视觉渲染注入与产物交付卡片 E2E 测试**：
     - 验证 `office_render_preview`（在有 `soffice` 环境测试真实 PNG 渲染，并在模拟渲染器/无 `soffice` 环境下测试视觉帧注入与优雅降级）在 `session.rs` 工具循环中严格按 `Assistant(tool_calls) -> Tool -> User(images)` 顺序向多模态 LLM 注入图片帧，且不破坏 Block 0 工具定义字节一致性（`block_zero_tool_definitions_are_byte_identical_across_agents_and_filters` 继续通过）；
     - 验证 Agent 调用 `deliver_file` 后，WebSocket 流收到 `EventMsg::AssistantAttachmentDelivered`，客户端可立即调用 `/office-preview` 获取多 Sheet 表格 JSON / 幻灯片预览数据并通过 `/download` 下载完整字节流。
2. **Desktop 前端组件测试（新增 `apps/desktop/src/renderer/__tests__/office-stage-preview-and-delivery.test.tsx`）**：
   - 验证助手消息收到 `AssistantAttachmentDelivered`（`.xlsx` 与 `.pptx`）后，在助手聊天气泡内渲染出交付文件卡片；
   - 点击 `.xlsx` 交付卡片打开 `FileStageModal`，断言渲染多 Sheet 标签切换、单元格网格及 `fx` 公式提示；
   - 点击 `.pptx` 交付卡片打开 `FileStageModal`，断言渲染幻灯片缩略图列表、键盘/点击翻页及演讲者备注展示；
   - 验证三语（`zh-CN` / `en-US` / `ja-JP`）词典完整性与零 Emoji 校验通过。

---

## 五、执行验收命令

```bash
cargo test --workspace
cd apps/desktop && npm test
```

全部通过后按 [AGENTS.md](../../AGENTS.md) 约定提交变更并推送至当前工作分支对应远端。

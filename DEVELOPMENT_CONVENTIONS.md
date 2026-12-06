# EnterpriseAgent 开发规范

本文件是仓库的强制开发约定。任何 UI 变更、通知文案变更或用户可见文本变更，在合并前都必须满足以下规则。

## 1. UI 变更必须经过测试后才能结束

凡是修改 `apps/desktop` 中可见界面、交互、样式、文案或通知展示的变更：

1. 必须补充或更新对应的自动化测试，至少覆盖：
   - 纯 UI 状态/分流逻辑；
   - transcript reducer 或消息渲染逻辑；
   - 新增/修改的多语言 key 与插值。
2. 结束任务前必须执行并通过：
   ```bash
   cd apps/desktop && npm test
   cd apps/desktop && npm run smoke
   ```
3. 涉及 Rust 后端事件或协议时还必须执行：
   ```bash
   cargo test --workspace
   ```
4. 必须在以下组合中实际检查 UI：
   - `zh-CN`、`en-US`、`ja-JP` 三种语言；
   - 浅色与深色主题；
   - 窗口常规尺寸与最小尺寸；
   - 通知类 UI 还需检查前台、聚焦目标会话、窗口隐藏/失焦三种状态。
5. 未完成 UI 测试、未提供测试命令结果或未进行视觉检查的 UI 变更，视为未完成，不得结束任务。

## 2. 所有 UI 文本必须国际化

以下内容一律不允许硬编码：

- 标题、按钮、菜单、Tab、Tooltip、占位符、空状态、错误提示、确认文案；
- `aria-label`、`title`、`alt` 等辅助文本；
- 相对时间（刚刚、几分钟前、几天前）和日期格式；
- 通知类型名称、通知标题前缀、测试通知标题/正文、主动报告提示条；
- 系统生成但会显示在 UI 中的通知、审批、例程完成和状态文本。

规则：

1. 所有 key 必须同时存在于：
   - `apps/desktop/src/shared/i18n/locales/en-US.ts`
   - `apps/desktop/src/shared/i18n/locales/zh-CN.ts`
   - `apps/desktop/src/shared/i18n/locales/ja-JP.ts`
2. 组件内使用 `useI18n()` 的 `t()`；非 React 纯逻辑接收 `Translate` 或明确的 locale 参数。
3. 带变量的文案使用 `{name}` / `{count}` 占位符；不得用字符串拼接隐藏翻译。
4. 后端产生但由 UI 展示的系统文案，必须按客户端 locale 生成，或在渲染层按通知类型做本地化映射。
5. 用户输入、Agent 回复、Routine 名称、Bot 名称、文件路径等业务内容不属于 UI 模板文案，不强行翻译。
6. 禁止在 UI 中使用 emoji 作为图标、状态标记或装饰符号。使用 SVG、CSS 图形或文字。

## 3. 通知相关 UI 的固定要求

- 前台通知 Toast 固定在**左下角**，不得覆盖右上角铃铛。
- Toast 不显示“X”关闭符号，使用本地化文字按钮（如“关闭提醒”）。
- 铃铛、通知中心、抽屉、Toast 的操作按钮、空状态和相对时间必须全部国际化。
- 系统测试通知必须按当前界面语言生成标题与正文。
- 通知中心抽屉保持在右上角，铃铛仍然可访问。

## 4. 提交前检查清单

- [ ] `npm test` 通过（包含 typecheck、单测与 build）。
- [ ] `npm run smoke` 通过。
- [ ] 涉及后端时 `cargo test --workspace` 通过。
- [ ] 三语言、双主题、通知前台/后台状态均已检查。
- [ ] 新增用户可见文本均有三种 locale。
- [ ] 未使用 emoji 作为 UI 元素。
- [ ] Toast 位于左下角，且没有与铃铛重叠的关闭符号。


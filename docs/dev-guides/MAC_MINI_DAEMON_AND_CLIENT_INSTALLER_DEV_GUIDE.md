# Mac mini 独立守护进程部署与跨平台桌面客户端安装包（`.dmg` / `.exe`）改造与一键脚本开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **核心目标**：
> 1. **前后端物理分离适配**：消除桌面客户端对本机源码仓库路径和本机 `127.0.0.1` 的隐式耦合，支持**安装包预置服务器地址（员工零配置开箱登录）**与**登录页随时切换/测试服务器地址**。
> 2. **Mac mini 极简服务端部署**：一行命令完成二进制安装、防休眠保活（`caffeinate`）、开机自启守护（`launchd`）、网关密钥生成、管理员初始改密、平滑升级与数据备份。
> 3. **桌面客户端极简打包**：一行命令生成内置好公司 Mac mini 地址与网关 Token 的 **macOS `.dmg` 安装镜像**与 **Windows `.exe` 安装程序（NSIS）**。

---

## 一、现状审计：实现分离部署必须修改的 5 处代码点

经检查当前代码库，若直接把 `ea-daemon` 放到 Mac mini 并打包桌面端，会遇到以下 **5 个实际阻塞点**，需先按本指南完成改造：

| 序号 | 现状阻塞点（精确文件位置） | 会导致的线上故障 | 改造方案 |
| :--- | :--- | :--- | :--- |
| **1** | `apps/desktop/src/main/index.ts:58` 传入了 `lockFixedPort: !isSmokeTest`，导致 `settings/index.ts:81` **每次启动都强行把 `daemonUrl` 重置回 `http://127.0.0.1:9800`** | 客户端明明保存了 Mac mini 的局域网 IP，关掉重开又变回 `127.0.0.1` 连不上。 | 移除非测试态下的 `lockFixedPort` 覆盖；新增读取打包期注入的 `bundled-server-config.json` 作为初始默认值。 |
| **2** | `apps/desktop/src/renderer/views/login/login-page.tsx` **登录前没有服务器地址入口**，且 `ipc-handlers/account.ts:130` 的 `setEndpointSettings` 要求已登录 `SystemAdmin` | 新装客户端的员工还没登录，若 IP 变更或未预置地址，卡在登录页完全没法填 Mac mini 地址；普通员工也改不了服务器地址。 | 放开客户端本地连接指向 `setEndpointSettings` 权限（服务端模型配置仍锁死管理员）；在登录页底部增加精致的**「服务器状态与连接配置」折叠条 + 一键测速**。 |
| **3** | `apps/desktop/src/main/ipc-handlers/shell.ts:189` 的 `getDefaultWorkspace` 直接返回客户端本机的 `host.repoRoot`（打包后指向员工电脑的 `C:\...\app.asar` 或 `/Applications`） | Windows/Mac 员工创建定时任务或查工作区记忆时，把本机路径发给远端 Mac mini，Mac mini 校验目录不存在直接报 `400`。 | 当 `app.isPackaged` 或 `daemonUrl` 指向非本机远端服务器时，`getDefaultWorkspace` 返回空字符串 `""`（交由 Mac mini 使用服务端托管沙箱 `<data_dir>/workspaces/...`）。 |
| **4** | `apps/desktop` 仅有 `esbuild` 编译脚本，**缺少 `electron-builder` 打包配置、应用图标生成与 `asar` 路径适配** | 无法产出双击安装的 `.dmg` 和 Windows `Setup.exe`。 | 引入 `electron-builder` 配置 + 纯脚本自动生成高清多尺寸 `.icns` / `.ico` / `.png` 图标 + 预置服务器配置注入机制。 |
| **5** | `crates/ea-daemon/src/main.rs` 缺少管理员初始密码设置子命令、环境文件加载及 Mac mini 防休眠 `launchd` 服务脚本 | 局域网裸跑默认密码 `123456` 不安全；Mac mini 闲置 15 分钟系统休眠会导致全员断连、定时任务停摆。 | `ea-daemon` 扩展 `set-password` / `status` 子命令与 `--workspace-root` 参数；提供集成 `caffeinate -i -s` 防休眠的一键运维脚本 `deploy/mac-mini-daemon.sh`。 |

---

## 二、Phase 1：守护进程生产化增强（`crates/ea-daemon`）

修改文件：`crates/ea-daemon/src/main.rs`

1. **在 `Commands` 枚举中增强 `Serve` 参数并新增运维子命令**：
   - **`Serve` 新增可选参数**：
     - `--workspace-root <PATH>`（可重复传入或读取环境变量 `EA_WORKSPACE_ROOTS`，启动时自动合入 `GatewayState.config.workspace_roots`，方便在 Mac mini 上把 `/Users/mini/Repos` 共享给团队 Team Bot 检出 Worktree）；
     - `--allow-private-egress`（环境变量 `EA_ALLOW_PRIVATE_EGRESS=true`，启动时开启内网访问许可，方便连接公司内网 Gitea、Outlook 网关或局域网大模型如 Mac Studio `Qwen`）。
   - **新增 `SetPassword` 子命令**（供部署脚本在首次安装或忘记密码时安全改密）：
     ```rust
     /// Reset or initialize password for a directory principal (e.g. usr_alice / E1001)
     SetPassword {
         #[arg(long, env = "EA_DATA_DIR")]
         data_dir: Option<PathBuf>,
         /// Principal id or employee_id (defaults to "usr_alice")
         #[arg(long, default_value = "usr_alice")]
         principal: String,
         #[arg(long)]
         password: String,
     }
     ```
     实现：打开 `AgentStore::open(&resolved_data.join("enterprise_agent.db"))`，调用 `resolve_principal(&principal)` 找到账号后执行 `upsert_principal_with_password(&rec, Some(&password))`，打印更新成功信息。
   - **新增 `Status` 子命令**：
     - 请求本机 `http://127.0.0.1:{port}/api/health`（自动附带 `EA_AUTH_TOKEN`），输出存活状态、版本号、当前活跃会话数。

---

## 三、Phase 2：桌面客户端支持“预置远端服务器 + 登录页切换 + 远端路径隔离”（`apps/desktop`）

### 3.1 支持打包期预置 `bundled-server-config.json` 并修复重启丢失 `daemonUrl` Bug

修改文件：`apps/desktop/src/main/settings/index.ts` 与 `apps/desktop/src/main/index.ts`

1. **定义预置配置读取逻辑（`settings/index.ts`）**：
   - 在 `build/app/bundled-server-config.json`（由打包脚本自动生成，开发态可不存在）支持如下结构：
     ```json
     {
       "daemonUrl": "http://192.168.1.88:9800",
       "authToken": "ea_live_xxxxxxxxxxxx",
       "serverLabel": "公司 Mac mini 智能工作台"
     }
     ```
   - 修改 `HostSettingsStore.load` 的地址解析优先级（**彻底修掉重启覆盖 Bug**）：
     1. 若处于 `--smoke-test`（`options?.forceUrl`）：使用测试端口地址；
     2. 若环境变量设置了非空 `process.env.EA_DAEMON_URL`：使用环境变量；
     3. 若用户本地 `enterprise-agent-settings.json` 中已有非空的 `loaded.daemonUrl`：**严格保留用户保存的 `loaded.daemonUrl` 与 `loaded.authToken`**！
     4. 若用户首次安装打开（`loaded.daemonUrl` 不存在）：优先采用 `bundled-server-config.json` 中的 `daemonUrl` 与 `authToken`！
     5. 以上均无时（纯本地开发态）：回退到 `http://127.0.0.1:9800`。
2. **修改 `apps/desktop/src/main/index.ts`**：
   - 将第 58 行 `lockFixedPort: !isSmokeTest` 改为 `lockFixedPort: false`（仅 `isSmokeTest` 时锁定测试端口）。

### 3.2 远端模式下的客户端工作区路径隔离与无守护进程静默启动

1. **修改 `apps/desktop/src/main/ipc-handlers/shell.ts`（`getDefaultWorkspace`）**：
   ```ts
   function isLoopbackUrl(raw: string): boolean {
     try {
       const h = new URL(raw).hostname.replace(/^\[|\]$/g, '').toLowerCase();
       return h === '127.0.0.1' || h === 'localhost' || h === '::1';
     } catch {
       return false;
     }
   }

   // 在 createShellHandlers 中：
   getDefaultWorkspace: async () => {
     if (app.isPackaged || !isLoopbackUrl(host.settings.get().daemonUrl)) {
       // 远端 Mac mini 模式或已安装客户端模式：绝不将员工本机目录发往服务端，统一交由服务端托管沙箱
       return '';
     }
     return host.repoRoot;
   },
   ```
2. **修改 `apps/desktop/src/renderer/views/new-conversation-stage.tsx`**：
   - 当 `!isLocalDaemon`（连接远端 Mac mini）时，隐藏调用员工本机文件选择器的「浏览本地目录」按钮（第 364 行已判断 `isLocalDaemon`，进一步确保当 `app.isPackaged && !isLocalDaemon` 时默认选中 Mac mini 返回的 `GET /api/workspaces` 服务端仓库列表或服务端托管沙箱）。
3. **优化 `LocalDaemonSupervisor`（`apps/desktop/src/main/local-exec-health/index.ts`）**：
   - `findBinary()` 额外支持可选内置路径 `path.join(process.resourcesPath ?? '', 'bin', binaryName)`（兼容未来如需打全离线一体包）；
   - 当连接远端 Mac mini（`!isLoopback`）时，绝不尝试在员工电脑拉起本地 `ea-daemon` 进程，直接探测远端 `/api/health`。

### 3.3 登录页增加「服务器连接状态与一键配置」抽屉 + 放开本地连接设置权限

1. **修改 `apps/desktop/src/main/ipc-handlers/account.ts` & `shared/desktop-contracts/account.ts`**：
   - **移除 `setEndpointSettings` 中的 `requireSystemAdmin()`**：允许未登录状态及普通员工修改本机客户端所连接的 Mac mini 服务器地址（注：修改服务端全局模型/安全配置的 `updateDaemonConfig` 依然严格保持 `SystemAdmin` 鉴权！）。
   - **新增 `testDaemonEndpoint` RPC 方法**：
     - 参数：`{ daemonUrl: string, authToken?: string }`
     - 逻辑：请求 `{daemonUrl}/api/health`（带 `Authorization: Bearer {authToken}`，超时 3000ms），返回 `{ reachable: boolean, latencyMs: number, version?: string, authRequired?: boolean, error?: string }`。

2. **修改 `apps/desktop/src/renderer/views/login/login-page.tsx`**：
   - 在登录工牌底部（不破坏热敏打印工牌主视觉）新增一行优雅的服务器连接状态胶囊：
     - 正常连通 Mac mini 时：显示绿点 `● 已连接服务器 192.168.1.88:9800 (8ms)` + `[修改]` 按钮；
     - 未连通或地址错误时：**自动展开**服务器连接配置面板，显示红点 `● 无法连接服务器，请确认 Mac mini 地址`，提供：
       - `服务器地址 (Server URL)` 输入框（示例占位：`http://192.168.1.88:9800` 或 `http://mac-mini.local:9800`）
       - `网关访问密钥 (Gateway Token，选填)` 密码框
       - **「测试并保存连接」** 按钮（测通后绿字提示版本与延迟，立即允许下方输入工号密码登录！）。
   - 同时当已连接远端服务器时（非本机演示环境），自动隐藏或收起仅供本地开发调试的 `DEMO_EMPLOYEE_ACCOUNTS` 明文演示账号条（或仅在 `127.0.0.1` 开发态展示），让正式发给公司员工的安装包干净专业！

---

## 四、Phase 3：桌面客户端安装包工程化配置（`electron-builder`）

### 4.1 扩展 `apps/desktop/package.json` 与自动图标生成脚本

1. 在 `apps/desktop/package.json` 的 `devDependencies` 中添加 `"electron-builder": "^26.0.12"`（或当前稳定版 `^25.1.8`），并新增打包脚本：
   ```json
   "scripts": {
     "icon:gen": "node tools/generate-icons.mjs",
     "dist:mac": "npm run icon:gen && npm run build && electron-builder --mac",
     "dist:win": "npm run icon:gen && npm run build && electron-builder --win",
     "dist:all": "npm run icon:gen && npm run build && electron-builder --mac --win"
   }
   ```
2. **新建 `apps/desktop/electron-builder.yml`**：
   ```yaml
   appId: com.enterprise.agent.desktop
   productName: EnterpriseAgent
   copyright: Copyright © 2026 EnterpriseAgent
   asar: true
   directories:
     output: release
     buildResources: build-resources
   files:
     - build/app/**/*
     - package.json
   mac:
     category: public.app-category.productivity
     icon: build-resources/icon.png
     identity: null # 默认使用免证书 ad-hoc 签名；若有 Apple 开发者证书可通过环境变量自动启用
     extendInfo:
       NSUserNotificationAlertStyle: alert
     target:
       - target: dmg
         arch: [arm64, x64]
       - target: zip
         arch: [arm64]
   dmg:
     artifactName: "${productName}-${version}-${arch}.${ext}"
   win:
     icon: build-resources/icon.png
     target:
       - target: nsis
         arch: [x64]
   nsis:
     oneClick: false
     allowToChangeInstallationDirectory: true
     createDesktopShortcut: true
     createStartMenuShortcut: true
     shortcutName: EnterpriseAgent
     artifactName: "${productName}-Setup-${version}-${arch}.${ext}"
   ```
   > `electron-builder` 支持直接从一张 `512x512` / `1024x1024` 的 `build-resources/icon.png` 自动转换生成 macOS `.icns` 与 Windows `.ico`！
3. **新建零依赖图标生成脚本 `apps/desktop/tools/generate-icons.mjs`**：
   - 使用 Node 内置 `zlib` 生成一张干净精致的 `512x512` 品牌蓝（`#0D2EA0` 圆角底 + Boro 几何白色徽标）PNG 写入 `apps/desktop/build-resources/icon.png`（若用户自己放了自定义高清 `icon.png` 则跳过不覆盖），彻底免去手工准备图标文件的麻烦！

---

## 五、Phase 4：极简傻瓜式部署与打包脚本（`deploy/` 目录）

在仓库根目录新建 `deploy/` 目录，提供 **3 个开箱即用的一键脚本**：

### 5.1 脚本 1：Mac mini 服务端一键安装/升级/管理脚本 `deploy/mac-mini-daemon.sh`

赋予 `chmod +x deploy/mac-mini-daemon.sh`，支持以下极简命令：

```bash
# 1. 首次在 Mac mini 上一键部署（自动编译或使用同目录预编译二进制、生成安全 Token、设置管理员密码、写入 launchd 开机自启 + caffeinate 防休眠）
./deploy/mac-mini-daemon.sh install

# 2. 后续拉取新代码或放入新二进制后，一行命令平滑热更新并重启（数据库、附件与记忆 100% 保留）
./deploy/mac-mini-daemon.sh update

# 3. 查看运行状态、局域网 IP、mDNS 域名（xxx.local:9800）与客户端打包命令
./deploy/mac-mini-daemon.sh status

# 4. 实时查看日志 / 一键备份整个数据目录 / 重启 / 停止 / 卸载
./deploy/mac-mini-daemon.sh logs
./deploy/mac-mini-daemon.sh backup
./deploy/mac-mini-daemon.sh restart | stop | uninstall
```

**`mac-mini-daemon.sh install` 内部自动完成的细节（用户无需手改任何配置）**：
1. **目录标准化**：创建 `~/.enterprise-agent/`（下设 `bin/`、`data/`、`logs/`、`backups/`、`daemon.env`）。
2. **智能获取二进制**：若同目录已有预编译好的 `./ea-daemon`（适用于不想在 Mac mini 装 Rust 的场景），直接拷入 `~/.enterprise-agent/bin/ea-daemon`；否则自动执行 `cargo build --release -p ea-daemon` 并拷入。
3. **自动生成安全凭据**：若 `~/.enterprise-agent/daemon.env` 不存在：
   - 自动通过 `openssl rand -hex 24` 生成高强度网关密钥 `EA_AUTH_TOKEN`（`chmod 600`）；
   - 默认绑定 `EA_HOST=0.0.0.0`、`EA_PORT=9800`、`EA_ALLOW_PRIVATE_EGRESS=true`；
   - 支持可选交互（或 `--admin-password <密码>`、`--workspace-root <代码目录>` 参数）调用 `ea-daemon set-password` 初始化 `E1001 (usr_alice)` 管理员密码。
4. **注册 macOS 原生 `launchd` 服务 + 防休眠守护**：
   - 自动生成 `~/Library/LaunchAgents/com.enterprise.agent.daemon.plist`：
     - `ProgramArguments` 使用 `/usr/bin/caffeinate -i -s ~/.enterprise-agent/bin/ea-daemon serve ...` —— **确保只要守护进程运行，Mac mini 绝不会因为没人动鼠标而进入系统睡眠断网**！
     - `RunAtLoad = true`、`KeepAlive = true`（崩溃自动秒级拉起，Mac mini 断电重启自动恢复服务）；
     - 标准输出与错误日志自动落盘到 `~/.enterprise-agent/logs/daemon.log`。
   - 执行 `launchctl bootout`（如有旧实例）+ `launchctl bootstrap gui/$(id -u)` 启动服务，并轮询 `/api/health` 确认启动绿灯！
5. **自动探测局域网地址并打印“傻瓜式下一步指令”**：
   - 自动通过 `ipconfig getifaddr en0` / `en1` 和 `scutil --get LocalHostName` 获取 Mac mini 的局域网 IP（如 `192.168.1.88`）和 Bonjour 域名（如 `mac-mini.local`）；
   - 终端直接高亮输出可直接复制的客户端打包命令：
     ```text
     ============================================================
     ✅ EnterpriseAgent 守护进程已在 Mac mini 启动并设为开机自启！
     • 局域网地址 (IP)   : http://192.168.1.88:9800
     • 局域网域名 (mDNS) : http://mac-mini.local:9800
     • 网关密钥 (Token)  : ea_9f8a7b...
     • 管理员账号        : E1001

     👉 在开发机上执行以下一行命令，即可生成预置好本机地址的客户端安装包：
     ./deploy/build-client-installer.sh --server http://192.168.1.88:9800 --token ea_9f8a7b... --platform all
     ============================================================
     ```

### 5.2 脚本 2：（可选免编译）打包 Mac mini 独立部署压缩包 `deploy/pack-daemon-bundle.sh`

如果你的 Mac mini 是纯净机器、不想在上面装 Rust 工具链：
- 在你的主力 Mac 上运行 `./deploy/pack-daemon-bundle.sh`：
  - 自动编译 `target/release/ea-daemon`，与 `deploy/mac-mini-daemon.sh` 一起打成单个轻巧的 `release/ea-daemon-mac-mini-bundle.tar.gz`；
  - 拷到 Mac mini 解压执行 `./mac-mini-daemon.sh install`，**3 秒即可完成服务端上线**！

### 5.3 脚本 3：前端桌面安装包一键构建脚本 `deploy/build-client-installer.sh`（附 Windows `.ps1` 版）

赋予 `chmod +x deploy/build-client-installer.sh`，用法极简：

```bash
# 打包 macOS 安装包 (.dmg) + Windows 安装包 (.exe)，并自动把 Mac mini 地址和 Token 预置进安装包内！
./deploy/build-client-installer.sh \
  --server http://192.168.1.88:9800 \
  --token <Mac_mini_输出的_EA_AUTH_TOKEN> \
  --platform mac    # 可选: mac | win | all
```

脚本内部自动完成：
1. 校验 `--server` URL 格式，在 `apps/desktop/build/app/bundled-server-config.json` 写入预置服务器地址与 Token（打包结束后自动清理工作区临时敏感文件，防止误提交 Git，同时将 `bundled-server-config.json` 加入 `.gitignore`！）；
2. 自动运行 `npm install`（若缺依赖）、`npm run icon:gen`、`npm run build` 与 `npx electron-builder`；
3. 输出最终安装包路径（`apps/desktop/release/EnterpriseAgent-0.2.0-arm64.dmg` / `EnterpriseAgent-Setup-0.2.0-x64.exe`）。
   - **员工侧体验**：拿到安装包双击安装 -> 打开软件 -> **自动连上公司 Mac mini** -> 输入自己的工号密码直接进入工作台！

---

## 六、自动化测试与验收清单

1. **Rust 单测与集成测试（`crates/ea-daemon`）**：
   - 验证 `ea-daemon set-password` 子命令可正确初始化/重置指定工号密码并通过 `/api/auth/login` 登录校验；
   - 验证 `--workspace-root` 与 `--allow-private-egress` 参数正确注入运行态配置。
2. **Desktop 单测（`apps/desktop`）**：
   - 新增 `host-settings-remote.test.ts`：
     - 验证 `bundled-server-config.json` 在首次启动时生效；
     - 验证用户在登录页调用 `setEndpointSettings` 修改为 `http://192.168.1.88:9800` 并重启后，**地址被完整持久化保留，绝不被重置回 `127.0.0.1:9800`**；
     - 验证远端模式下 `getDefaultWorkspace` 返回 `""` 而非客户端本机路径；
     - 验证登录页在未连接服务器时可展开服务器配置面板完成 `testDaemonEndpoint` 测速并保存。
3. **打包产物与脚本校验**：
   - `bash -n deploy/mac-mini-daemon.sh`、`bash -n deploy/pack-daemon-bundle.sh`、`bash -n deploy/build-client-installer.sh` 语法检查零错误；
   - 运行 `cargo test --workspace`、`cd apps/desktop && npm test` 与构建测试全部通过。

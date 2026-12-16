# Rust 测试提速、分层执行与磁盘预算验证报告

> **依据指南**：[ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md](ENTERPRISE_ACCEPTANCE_AND_RUST_TEST_PERFORMANCE_DEV_GUIDE.md) 第 5～8 节（T0～T4）  
> **硬件与工具链基线**：macOS arm64、8 核、16 GiB 内存、`rustc 1.91.1 (ed61e7d7e 2025-11-07)`、`cargo 1.91.1 (ea2d97820 2025-10-10)`、`Python 3.12.7`、`cargo-nextest` 未安装

---

## 1. T0～T4 交付清单

| 阶段 | 交付物 | 核心机制与回退方式 |
| --- | --- | --- |
| **T0** | [scripts/rust-cache-report.py](../../scripts/rust-cache-report.py) | 只读盘点 `cargo metadata` 动态定位工作区与 `target_directory`；默认读取快照 + 磁盘余量；`--deep` 按 `(st_dev, st_ino)` 去重扫描并记录 `debug/deps` 条目数；`--preview-clean` 校验证书/进程/符号链接/工作区边界并提醒桌面 smoke 依赖 `ea-daemon`，绝不自动删文件 |
| **T0/T1** | [scripts/rust-test.py](../../scripts/rust-test.py)、[Makefile](../../Makefile) | 外部守护进程看门狗（30 秒无输出心跳 + 子进程清单、60 秒受控采样摘要、超时终止进程树 `exit=124`）；`NO_PROXY=localhost,127.0.0.1,::1` 自动注入；零命中失败守卫（`zero_match` `exit=2`）；禁止自动重试失败用例；`--scope case / related / workspace` 按 `git diff` + 反向依赖 + 显式跨层规则选中目标并自动对 `Cargo.toml`/`vendor` 变更升级范围；PowerShell 等价命令：`python scripts\rust-test.py --scope related --jobs 4` |
| **T0/T1 验证** | [scripts/test_rust_infra.py](../../scripts/test_rust_infra.py) | 独立夹具验证只读边界与路径拒止、模拟挂起进程看门狗杀树、非零失败保留及零命中拒止 |
| **T2** | [Cargo.toml](../../Cargo.toml#L81-L86) | 为 `[profile.dev]` 与 `[profile.test]` 启用 `debug = "line-tables-only"`（保持 panic 栈文件行号且 dev/test 共享同一套依赖产物；需要完整 DWARF 调试符号时设置 `CARGO_PROFILE_DEV_DEBUG=2 CARGO_PROFILE_TEST_DEBUG=2` 即可无需改代码恢复） |
| **T3** | `scripts/rust-test.py --runner isolated` | 通过 `cargo test --no-run --message-format=json` 获取精确测试可执行路径并 `cp -c` 到私有低文件数目录独立执行（`doctest` 保留 `cargo test --doc`） |
| **T4** | [crates/ea-daemon/src/main.rs](../../crates/ea-daemon/src/main.rs)、[apps/desktop/src/main/local-exec-health/index.ts](../../apps/desktop/src/main/local-exec-health/index.ts) | Daemon 启动分阶段 `phase="gateway_ready" / "background_started" / "listener_bound"` 与毫秒耗时打点；桌面监督器记录首日志耗时、最后阶段及进程提前退出码/信号，不再空等完 40 次轮询才报错 |

---

## 2. 实测性能与空间对照（同机、同约束、真实命令）

### 2.1 基线与 `line-tables-only` Profile 对照（代表套件：`ea-gateway --test continuous_chat --test stage_f_workflow_pilot_e2e`）

| 指标 | 默认 `debug = true`（Pass A） | `debug = "line-tables-only"`（Pass B） | 变化 |
| --- | ---: | ---: | ---: |
| **干净冷编译 + 首轮执行（墙钟）** | 编译 `178.4s`（2m58s，运行至 179.65s 触发 180s T0 预算终止） | 全流程 `162.84s`（其中编译 `154.0s` / 2m34s + 执行 `3.31s`） | 冷编译 **-24.4s (-13.7%)** |
| **暖态无改动运行（连续 2 次）** | `6.66s` / `4.11s` | `4.62s` | 同量级 |
| **编译后 `target/debug` 占用（inode 去重）** | `5.44 GiB`（deps `4.03 GiB` / inc `1.20 GiB` / build `202 MiB`） | `3.95 GiB`（deps `2.58 GiB` / inc `1.16 GiB` / build `202 MiB`） | 调试目录 **-27.4%**，deps **-36.1%** |
| **单二进制大小** | `177 MiB` / `173 MiB` | `168 MiB` / `165 MiB` | 体积减小并保留完整行号回溯 |
| **全 `11` 个 `ea-*` crate 编译与全套执行后峰值** | *清理前长期累计 ~175 GB / 635k deps 项（单套件启动 10–56s）* | 总 `target` `18.65 GiB`（`debug/deps 10.51 GiB`、`28,218` 项；余 `146.86 GiB`），34 组 `ea-*` 套件 `192` 通过 / `324.19s`（含 1m36s 编译） | 启动回归至 `0.94s–4.23s/套件`，仍保持 `30 GiB / 100k 项` 预警之下 |

### 2.2 T3：`standard` vs `isolated` 5 轮交替对照与选型结论

在清理后 `target/debug/deps` 约为 `11,425` 项时，交替执行 5 轮 `--test stage_f_workflow_pilot_e2e --test continuous_chat`：

- `standard` 墙钟（5 轮）：`[5.085, 4.577, 4.082, 4.079, 4.076]` 秒，**中位数 `4.082s`**。
- `isolated` 墙钟（5 轮）：`[10.674, 10.200, 10.162, 10.658, 11.226]` 秒，**中位数 `10.658s`**（单次 `--no-run --message-format=json` + 复制两个 168M 二进制与清理额外耗时 ~6.5s）。
- **负向对照验证**：`team_bot_shared_workspace_and_queue::team_bot_replies_to_duplicate_and_notifies_watcher_in_their_own_chat` 在 `standard`（`exit=101`, `0 passed; 1 failed`）与 `isolated`（`exit=101`, `0 passed; 1 failed`）上**完全一致复现第 437 行失败**。
- **选型结论**：在干净基线（`< 100k deps 项`）下，**日常默认保持 `standard` 路径**（比 `isolated` 快 2.6 倍）；仅当长期积攒导致 `deps_entries >= 100,000` 引发 `CFBundleGetMainBundle` 遍历退化时，显式启用 `--runner isolated`。

### 2.3 `xai-fsnotify` 与 `ea-daemon` 实测

- `xai-fsnotify` (`watcher::tests::integration::project_dir_nested_worktrees_cost_no_extra_watches`) 连续 3 轮通过：`1.06s`、`1.06s`、`1.05s`（测试执行 `0.39s / 0.37s / 0.40s`）。
- `ea-daemon`：单元测试 `0.56s`、CLI 测试 `5.36s`、版本健康测试 `3.57s`（实测分阶段日志：`gateway_ready=297ms`、`background_started=307ms`、`listener_bound=313ms`）。
- Desktop：T4 后 `npm run typecheck` + `npm run test:unit`（Node 65 项 + Vitest 21/21 文件 134/134 用例）全部通过。

---

## 3. 回退方式（独立于产品修复）

1. **回退调试符号设置**：移除 [Cargo.toml](../../Cargo.toml#L81-L86) 中 `[profile.dev]` / `[profile.test]` 两节，或临时导出 `CARGO_PROFILE_DEV_DEBUG=2 CARGO_PROFILE_TEST_DEBUG=2`。
2. **回退默认测试命令**：直接使用 `cargo test --workspace --locked --jobs 4 --no-fail-fast`，不影响任何测试逻辑。
3. **清理实验脚本**：删除 `scripts/rust-cache-report.py`、`scripts/rust-test.py`、`scripts/test_rust_infra.py` 并还原 `Makefile` 即可。

## 4. 产品修复后工作区复核（2026-12-16）

沿用上方机器与工具链，使用默认 standard、4 个构建任务，未指定用例过滤器、测试线程数或 watcher 后端。历史 macOS FSEvents 注册曾超时，本轮沿用默认配置，未切换 kqueue。没有清理、自动重试或单独创建 target。

```sh
python3 scripts/test_rust_infra.py
python3 scripts/rust-test.py --scope workspace --jobs 4 --no-fail-fast --timeout 1200
python3 scripts/rust-cache-report.py --deep
python3 scripts/rust-cache-report.py --preview-clean
```

独立基础设施夹具 3/3 通过。工作区使用 Cargo 的 `--locked --jobs 4 --no-fail-fast --workspace`。首次全量墙钟 656.584 秒，Cargo 编译约 152 秒，脚本汇总 4335 通过、1 失败、12 忽略，退出 101。唯一失败为 `department_routines::flow_b_oss_scheduled_maintenance_two_projects_and_idempotent_prs`，原用例预期 completed，实际因模型声明缺少工具证据进入 needs_review。补充本地真实执行、伪造回执拒止和存储引用保留验证后，该组 3/3 通过，再执行全量。

最终全量退出 0，墙钟 443.254 秒，Cargo 增量编译 52.96 秒，其余约 390.29 秒含运行、启动和调度。默认 FSEvents 相关用例通过。脚本汇总 214 份结果，4337 通过、0 失败、12 项已有忽略。Cargo 日志有 148 个测试目标和 65 组 Doc-tests，另有 stderr_redirect_roundtrip_body 子进程单独汇报 1 项通过、62 项过滤。去掉该嵌套汇报后外层共 4336 项通过。standard 将文档测试计入总数，JSON 单列 doctest_counts 为零，按原始日志复核文档测试为 8 通过、7 个示例原有忽略。其余 5 个忽略为 APFS 文件名限制与子进程辅助入口。本轮未新增忽略或跳过套件。

最终深扫按 inode 去重，target 合计 33.92 GiB，其中 debug 约 29.85 GiB，接近 30 GiB 预警线。deps 21.80 GiB、78578 项，incremental 7.49 GiB，release 3.20 GiB。磁盘剩余 130.44 GiB。预算状态 ok，结束后只读预览 Safe=True，未执行清理。

运行中预览给出 Safe=False，报告活动 Cargo 或 daemon，未执行清理。空间预警线为 30/60 GiB、deps 达 100000 项或可用空间不足 15 GiB。未在真实磁盘上注入满盘、权限或中断故障。

两轮代码、用例及编译缓存不同，不能据此宣称达到暖回归中位数降低 40%、相关测试降低 50% 或所有常规热测中位数不超过 10 秒。第 2 节冷编译和容量收益仅适用于代表套件。仍需在受控环境进行同集配对、多轮修改后峰值和稳态增长采样、故障恢复演练。桌面新结果与现场边界见[企业验收记录](ENTERPRISE_ACCEPTANCE_REMEDIATION_VALIDATION.md)。

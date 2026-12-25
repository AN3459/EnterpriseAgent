# EnterpriseAgent 工作约定

- 设计或改代码前先阅读 [系统关键设计](docs/dev-guides/SYSTEM_DESIGN.md)，对照真实调用链检查冲突。若需改变关键行为，先说明冲突与替代设计，再实施，并在同一变更中更新该文档和回归测试。
- 开发时遵守根目录的 [DEVELOPMENT_CONVENTIONS.md](DEVELOPMENT_CONVENTIONS.md)。
- 所有增量开发文档（`*_DEV_GUIDE.md` 等开发指南）均须同步维护中英文两份：中文版统一存放在 [docs/dev-guides/](docs/dev-guides/) 目录下，对应的同名英文版统一存放在 [docs/dev-guides/en/](docs/dev-guides/en/) 子目录下（两边技术细节与验收编号保持严格一致），不再散落于仓库根目录。
- 每次代码变更完成并通过适用的验证后，提交本次变更并推送到当前工作分支对应的远端。用户另有要求时，遵循用户的要求。

# 开发约定

- 在仓库根目录工作。首次运行先执行 `sh scripts/setup.sh`，提交前运行 `sh scripts/check.sh`。
- 保持 core 独立于终端。界面只处理输入和展示，应用入口负责组装。
- 修改状态转换时测试正常路径和重复输入。测试默认离线运行，不依赖真实模型或密钥。
- 依赖变更同步提交 Cargo.lock。避免提交密钥、本机会话和日志。
- 修改启动方式或用户可见行为时同步更新 README。

- 遵循 [开发流程](CONTRIBUTING.md)。修改内核前核对 [设计决策](docs/decisions.md) 和对应里程碑的验收条件。
- 接续实机反馈时先查 GitHub Issues 和对应里程碑，在实现 PR 中关联验收项，按 CONTRIBUTING.md 记录验证结果。

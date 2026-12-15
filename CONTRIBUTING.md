# 开发流程

1. 从 [当前架构](docs/architecture.md) 和 [设计决策](docs/decisions.md) 开始。从 [GitHub Issues](https://github.com/Atsva/ragent/issues) 选择一个可独立验收的行为，明确范围和完成条件。
2. 从最新 main 建立短分支，例如 feat/turn-runner。一个 PR 聚焦一个行为，重构与功能尽量分开。提交标题说明意图，例如 `test(core): cover cancellation during approval`。
3. 缺陷先补复现测试。状态变化覆盖正常、重复和异常输入，异步路径补取消和迟到事件测试。默认测试使用离线样本，不提交密钥、私人对话或日志。
4. 首次运行 `sh scripts/setup.sh`。提交前运行 `sh scripts/check.sh` 和 `git diff --check`。依赖变化同步 Cargo.lock。界面改动注明终端环境、复现步骤和观察结果。
5. PR 写明行为变化、验证结果和未覆盖风险。检查 Rust CI 后再合并。交付时更新对应验收项，用户可见变化写入 README，实现边界变化写入当前架构。

## 何时记录决策

改变模块职责、协议、权限或执行语义时，先在设计决策中追加下一个 ADR 编号，写明状态、问题、选择、取舍和验证方式。替代旧决策时双向注明编号，保留历史理由。局部实现细节留在代码和测试里。

## 实机反馈如何进入开发计划

1. 先在来源 PR 记录环境、版本和观察结果。查找已关闭与开放的 Issue，相同问题追加证据。当前 PR 已修复的问题随 PR 验收。
2. 需要后续处理时，用[实机反馈模板](.github/ISSUE_TEMPLATE/field-feedback.md)为每个独立问题建单。链接来源 PR 和测试评论，写清现象、影响、设计方向、验收条件及依赖。已排期的 Issue 关联 [Milestone](https://github.com/Atsva/ragent/milestones)，待定项留空。
3. 在实现 PR 的正文中用 `Refs #编号` 关联部分工作。覆盖全部验收条件且合并后可关闭时用 `Closes #编号`。来源 PR 仅作追溯。
4. 复审时对照验收项记录测试证据。仍需实机验证的 Issue 保持开放，验证通过后再关闭。架构取舍同步写入 ADR。

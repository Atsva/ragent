# ragent

极简的 Rust 终端 Agent。当前版本提供可交互的 Inline TUI，使用固定模拟回复演示流式输出。无需密钥，不向模型发送输入，也不执行工具。

## 运行

在交互式终端安装 [rustup](https://rustup.rs) 和系统 C 链接工具，进入仓库后执行以下命令。首次安装工具链和依赖需要联网。

```sh
sh scripts/setup.sh
cargo run --locked -p ragent
```

输入一条消息，按 Enter。回复生成期间可以编辑下一条消息。按 Esc 中断，草稿会保留，再按 Enter 发送。空输入时按 Ctrl+D 退出。

## 操作

| 按键 | 功能 |
|---|---|
| Ctrl+J / Shift+Enter | 换行，后者需要终端能区分按键 |
| ↑ ↓ | 多行移动，到边界后浏览历史，菜单中选择 |
| Ctrl+R | 用输入内容搜索本次运行的历史 |
| Ctrl+A / E | 行首、行尾 |
| Ctrl+U / K / W | 删除到行首、行尾、前一个词 |
| Alt+B / F | 按词移动 |
| Ctrl+C | 中断生成，空闲时清空输入 |
| Ctrl+L | 清屏 |
| ? | 空输入时显示帮助 |
| / | 选择 /help、/new、/history、/clear、/exit |
| @ | 补全当前目录下的路径，只插入文本 |
| Tab / Esc | 补全或关闭菜单 |

历史只保存在内存中。缩放后若需要重新查看本次会话，使用 `/history` 清屏并重印记录，终端滚动历史中可能保留原来的副本。`/new` 重置会话和输入历史，`/clear` 只清理显示区域。窗口小于 6 列或 4 行时暂停绘制，放大后恢复。首次启动会创建 ~/.ragent/welcomed 标记。设置 NO_COLOR 可关闭颜色。

## 开发

提交前执行 `sh scripts/check.sh`。参见[架构](docs/architecture.md)和[开发约定](AGENTS.md)。

连续缩放时画面会暂停刷新，停止约 120 毫秒后自动重绘当前会话的可见部分。此操作会替换屏幕上的旧画面，包括仍可见的 Shell 输出。输入与回复计时继续，完整记录可用 `/history` 查看。

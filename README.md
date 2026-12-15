# ragent

极简的 Rust 终端 Agent。支持 OpenAI 兼容的 Chat Completions 流式多轮对话。没有配置文件时使用离线模拟回复。默认纯聊天，可显式启用只读工作区。

## 运行

在交互式终端安装 [rustup](https://rustup.rs) 和系统 C 链接工具，进入仓库后执行以下命令。首次安装工具链和依赖需要联网。

```sh
sh scripts/setup.sh
cargo run --locked -p ragent
```

输入一条消息，按 Enter。回复生成期间可以编辑下一条消息。按 Esc 中断，草稿会保留，再按 Enter 发送。如果模型回合已完成，Esc 会保留尚未显示完的回复和用量。空输入时按 Ctrl+D 退出。

## 接入模型

在运行 ragent 的机器上执行以下命令。通过 SSH 使用时，配置文件和环境变量都在远端。复制命令会保留已有配置。

```sh
mkdir -p ~/.ragent
cp -n config.example.toml ~/.ragent/config.toml
```

编辑 `~/.ragent/config.toml`。示例默认选择 DeepSeek，也提供 OpenAI 和本机服务配置。模型 ID 请按服务商当前提供的名称填写。以 Bash 为例，密钥可在本次会话中隐藏输入。

```bash
read -rsp 'DeepSeek API key: ' DEEPSEEK_API_KEY && export DEEPSEEK_API_KEY
echo
cargo run --locked
```

- `model` 采用 `服务别名/模型ID`。临时覆盖可用 `cargo run -- --model openai/gpt-4.1-mini`，示例配置会读取 OPENAI_API_KEY。
- `base_url` 是 API 根路径，程序追加 `/chat/completions`。仅支持 HTTPS 或本机回环 HTTP。确认目标可信后再配置密钥。无需鉴权时可同时省略两个密钥字段。
- 每个服务商只能选一种方式。用 `api_key_env = "MY_API_KEY"` 引用已导出的环境变量，或将该行替换为 `api_key = "你的密钥"`。程序自动添加 Bearer 前缀，不读取 config.env。直接存储时建议先执行 `chmod 600 ~/.ragent/config.toml`，不要提交或分享含密钥的文件。
- `include_usage` 默认开启，底栏显示服务端返回的本轮输入和输出 token 数。若接口不接受 stream_options，设为 false。未返回用量时不显示估算值。
- `cargo run -- --mock` 强制离线。配置错误或缺少指定密钥时启动会报错。
- 发送消息会把本轮输入和之前成功完成的问答发往所选服务，可能产生费用。中断会断开本地请求，服务端可能已开始计费。失败或取消的轮次不会进入后续模型上下文。
- `/clear` 只清屏，`/new` 清空模型上下文。目前没有自动压缩，长对话可能超过模型限制。退出后记录不保存。

## 只读工作区（Unix）

在允许发送给所选模型服务的项目目录中启动。SSH 下工作区位于服务器上。服务需支持 Chat Completions 流式函数调用。

```sh
cargo run --locked -- --read-only
```

底栏显示 read-only。试试「请先列出当前目录，再读取 README.md 前 10 行，概括项目用途并注明行号」。对话显示工具名、相对路径和失败提示。每轮默认最多 16 次模型请求，每个探索步骤最多 16 个调用。各步骤都返回用量时显示总和。

可在 `~/.ragent/config.toml` 中加入独立配置表。预算按模型请求计数，一次请求返回多个工具调用也只占一步。

```toml
[agent]
max_steps = 16
```

`max_steps` 必须是正整数。剩余 3 和 2 步（含当前请求）时提醒模型尽快收尾。最后一步只允许回答，要求说明结论和未验证的部分。设为 1 时全程无法调用工具。若模型仍要求调用工具，本轮终止，不再追加请求。模型可以提前回答，增加预算可能增加用量。

**启用后，模型可直接列出目录和读取文本，无逐次确认。** 工具结果会发给所配服务，并在本次会话中随上下文重复发送。请只在可信、可分享的目录启用。程序跳过隐藏路径、符号链接、target、node_modules 和部分密钥文件名，未解析 .gitignore，无法识别所有敏感信息。只读模式不提供系统沙箱。退出后去掉参数即可恢复纯聊天。

- `list_dir` 默认列出当前目录，最多返回 200 项，扫描最多 4096 项。
- `read_file` 支持 1 MiB 以内的 UTF-8 普通文件。起始行从 1 计数，默认 120 行，最多 200 行。请求超过 200 行会自动按 200 行处理并提示。单次内容上限 16 KiB，截断时返回下一次的起始行。单行过长只预览可容纳的 UTF-8 前缀，继续读取会跳到下一行。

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

输入未知命令时，提示与上一条消息之间保留一个空行。

## 阅读长回复

模型回复支持标题、粗体、斜体、行内代码、列表、引用和链接。带语言标签的围栏代码块会显示语言名，保留缩进，按行高亮 Python、C、Rust 等语言。未知语言、超过 4096 字节的单行代码和 NO_COLOR 模式保留纯文本代码。

生成期间，已完成的行会进入终端滚动历史，可直接向上翻阅。未完成的代码行在换行或回复结束时着色。输入内容不会被解析为 Markdown。跨行强调、表格等复杂排版暂未支持。

中文正文中，粗体末尾为右括号等常见标点、后面紧接汉字时，也会识别成对的双星号。

## 开发文档

[当前架构](docs/architecture.md) · [设计决策](docs/decisions.md) · [开发流程](CONTRIBUTING.md) · [M3.1 验收计划](docs/milestones/m3.1.md) · [M3.2 实机测试](docs/milestones/m3.2.md) · [M3.2.5 计划](docs/milestones/m3.2.5.md)

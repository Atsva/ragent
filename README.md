# ragent

一个用 Rust 开发的极简终端 Agent。当前处于工程初始化阶段。运行程序会打印版本和就绪状态，随后退出。交互输入和模型调用尚未实现。

## 本地运行

安装 [rustup](https://rustup.rs) 和系统 C 链接工具，在仓库根目录执行以下命令。首次安装工具链需要联网，无需 API Key。

```sh
sh scripts/setup.sh
sh scripts/check.sh
cargo run --locked -p ragent
```

预期输出为 `ragent 0.1.0 · 就绪`。

[架构与下一阶段](docs/architecture.md) · [开发约定](AGENTS.md)

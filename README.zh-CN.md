# rpi-freehand

[English](README.md)

为 `rpi` 提供的 FreeHand 模式：只保留 shell 与 MCP 工具、一段约 130 词的极简提示词，以及一个会自动汇总模型自行启动的嵌套 `rpi` 运行用量的计量表。

Freehand（Microsoft Research）的核心原则只有一条：把 shell、模型自己的记忆和一个计量表交给模型，其余全部由模型决定。论文 *Freehand: The Bitter Lesson Comes to Agent Harnesses* 表明，在使用前沿模型时，这种做法在得分和成本上都优于携带长提示词与大量工具的 harness。`rpi-freehand` 把这套设置作为 Rust 原生扩展带到 `rpi`，可按次开启。它保留了 shell 与计量表，放行 MCP 工具，但有意省去了 Freehand 的可编辑对话记录（模型自行裁剪上下文）——部分原因是为了保住提示缓存。

这是 [seandavi/pi-freehand](https://github.com/seandavi/pi-freehand) 针对 `rpi` Rust Agent（`rpi-plugin-sdk =1.3.0`，`rpi 1.3.0`）的 Rust 移植。

> 仅建议配合高端前沿模型使用。Freehand 模式拿掉了提示词引导和小模型依赖的专用工具，把每个决定都交给模型。其他模型请勿开启 `--freehand`。

## 安装

从 Release 安装（为六个目标平台预构建，发布 `rpi-freehand-v<version>` 标签后可用）：

```sh
rpi install rpi-freehand --github sternelee/rpi-freehand
```

或从当前 checkout 自行构建：

```sh
git clone https://github.com/sternelee/rpi-freehand
cd rpi-freehand
RUSTFLAGS="-C strip=none" rpi install --path . --force
```

请全局安装，这样模型通过 bash 启动的 `rpi` 子进程也会加载它——用量汇总依赖这一点。

安装后在开启之前不会产生任何影响。

## 快速开始

```sh
rpi --freehand                                   # 交互模式
rpi --freehand -p "make the failing test pass"   # 无头模式；stdout 携带用量标记
RPI_FREEHAND=1 rpi                               # 等效于 --freehand；子进程自动继承

# 计量表会递减的预算，并传递给模型启动的任何 rpi
RPI_FREEHAND_BUDGET_USD=5 rpi --freehand
# ...并强制执行：预算耗尽后拒绝工具调用
RPI_FREEHAND_BUDGET_USD=5 RPI_FREEHAND_BUDGET_HARD=1 rpi --freehand

# 默认只保留 bash 与 MCP；可以追加，也可以替换
RPI_FREEHAND_TOOLS=+read,+edit rpi --freehand
RPI_FREEHAND_TOOLS=bash rpi --freehand
```

## 改变了什么

| | 默认 `rpi` | 开启 `--freehand` 的 `rpi` |
| --- | --- | --- |
| 系统提示词 | rpi 完整提示词：工具指南、规则、文档指针 | 适配后的 FreeHand 运行时描述（约 130 词），替换前言与工具指南 |
| 工具 | `read`、`bash`、`edit`、`write`、`docs` 及扩展工具 | `bash` 与 MCP 工具；模型自行决定超时并构建所需的一切 |
| 反馈 | 对话记录中没有 | 每轮结束后追加一行计量表：轮次、上下文、tokens 与缓存比例、成本、预算、耗时、深度 |
| 子 Agent | 扩展工具（如 `delegate_task`） | 通过 bash 运行 `rpi -p "…"`；用量在任意深度向上汇总 |
| 预算 | 无 | 可选的美元与 token 预算，可只报告或强制，与子进程共享 |

其他一切仍是 rpi：会话、`/model`、主题、footer、`/session` 总量、压缩设置以及其它扩展的 UI。该模式改变的是模型看到的内容，而不是你看到的内容。

提示词只替换 rpi 的前言（连同工具列表、规则、文档指针，以及自定义 `--system-prompt` / `SYSTEM.md`）。rpi 追加的部分依旧保留：工作目录、`AGENTS.md` 项目上下文、skills、`APPEND_SYSTEM.md` 以及其它扩展的段落。

## 工具

Freehand 模式是一层覆盖在 rpi 工具选择之上的掩码。每次提示前，扩展读取 rpi 当前激活的工具，并把掩码不保留的工具全部停用；它从不主动启用工具。默认保留 `bash` 与 MCP：

- 名为 `mcp__*` 的工具（pi 风格的直接 MCP 暴露）；
- rpi 的 MCP 适配器工具（`mcp_list`、`mcp_call`、`mcp_resource`）；
- `codemode` 与 `tool_search`，这是 rpi 访问未直接声明 MCP 服务器的方式。

没有 MCP 服务器时就只剩 `bash`。

`RPI_FREEHAND_TOOLS` 是逗号分隔的工具名列表，`*` 匹配任意字符。仅由 `+name` 组成的列表会追加到默认值；其它任何列表则替换默认值。由于掩码只会收窄，rpi 自身的设置继续生效：`--tools`、`--exclude-tools` 和扩展工具加载仍然决定有哪些工具可保留。掩码之后才出现的工具（例如延迟连接的 MCP 服务器）会在第一次调用时被拒绝，并从下一轮提示中移除。

**无头模式说明：** `rpi -p` 不会派发 `SessionStart`，因此掩码无法在首个请求的工具声明构建前生效。提示词仍然只列出 bash/MCP，对其它工具的调用会在工具调用边界被拒绝；交互模式与 RPC 会话会在首个提示前完成掩码。

## 嵌套运行与用量汇总

Freehand 中没有 subagent 工具。模型需要帮手时，从 shell 启动另一个 agent，例如：

```sh
rpi --freehand -p "inspect the failing test and report the cause"
```

`rpi-freehand` 把计量闭环补齐：

- **向下，启动时。** 扩展在进程环境中设置 `RPI_FREEHAND=1`、`RPI_FREEHAND_DEPTH=<depth + 1>` 以及各项预算的剩余值，bash 工具会将其复制给子进程。子进程因此以相同模式启动、知道自己的深度并获得剩余预算。
- **向上，通过 bash 输出。** print 模式的子进程在最终答案确定时向 stdout 写一行：

  ```text
  [freehand:usage] {"v":1,"id":"…","provider":"anthropic","model":"claude-haiku-4-5","turns":2,"depth":1,"complete":true,"input":10,"output":171,"cacheRead":6863,"cacheWrite":3118,"tokens":10162,"cost":0.00054,"costMode":"known"}
  ```

  每个非最终轮次结束后它还会向 stderr 写一行部分标记（`"complete":false`）。子进程被终止或超时会留下最后一行部分标记，父进程以此为准。
- **只计一次。** 父进程在工具输出中查找标记行，每个子进程 id 只保留最新报告（完整报告优先于部分报告），并且只累加相较该子进程上次报告新增的部分。标记行会从模型看到的输出中移除，替换为每个子进程一行摘要：

  ```text
  [child run] 10.2k tokens · $0.00 · 2 turns
  [child run (cut short)] 48.0k tokens · $0.31 · 9 turns
  ```

  每份报告包含子进程自身用量加上它收集到的所有子进程用量，因此总量可在任意深度无重复地向上汇总。

标记格式与 `pi-freehand` 共用，因此任一扩展的父进程都能解析另一扩展的子进程报告。

与 pi-freehand 不同，rpi 的扩展 ABI 没有 `appendUsage` action，因此子进程用量会计入计量表、工具结果摘要以及父进程预算，但不会并入 rpi 自身的 footer / `/session` 总量。

## 配置

所有配置均通过环境变量设置，因此可无额外管道地传递给子进程。`RPI_FREEHAND_*` 为标准名称；`PI_FREEHAND_*` 作为兼容 pi-freehand 的别名同样被读取，并在给子进程写入时一并设置。

| 变量 | 默认值 | 含义 |
| --- | --- | --- |
| `RPI_FREEHAND=1` | 未设置 | 开启该模式。`--freehand` 会设置它，子进程因此继承。 |
| `RPI_FREEHAND_TOOLS` | bash 与 MCP | 掩码保留的工具：逗号分隔的名称或 `*` 模式。只有 `+name` 条目会追加到默认值。 |
| `RPI_FREEHAND_DEPTH` | 0 | 父进程为子进程设置；通常无需手动修改。 |
| `RPI_FREEHAND_MAX_DEPTH` | 未设置 | 超过该深度的进程会拒绝所有工具调用。`1` 允许一层子进程。 |
| `RPI_FREEHAND_BUDGET_USD` | 未设置 | 美元预算。计量表显示剩余值；子进程获得剩余预算。 |
| `RPI_FREEHAND_BUDGET_TOKENS` | 未设置 | token 预算（按报告的 total tokens），处理方式相同。 |
| `RPI_FREEHAND_BUDGET_HARD=1` | 未设置 | 任一预算耗尽后拒绝工具调用。未设置时预算仅作报告。 |
| `RPI_FREEHAND_PRICE_AS=provider/id` | 未设置 | 对只报告 tokens、不报告美元的模型（如订阅桥接，目录费率为零）按该模型费率估价。显示为估计：`≈$0.42`。参考模型费率从 agent home 的 `models.json` 读取。 |

### 成本与上下文如何计算

对每条助手消息，按以下顺序计算：

1. provider 报告的成本（`usage.cost.total`，宿主知道费率时会从模型目录填入）；
2. 否则取 agent home 的 `models.json`（`~/.rpi/agent/models.json` 或 `$RPI_CODING_AGENT_DIR/models.json`）中该模型的费率；
3. 否则若 `RPI_FREEHAND_PRICE_AS` 指向 `models.json` 中的模型，则按其费率估算（`≈`）；
4. 否则为未知（`cost n/a`）。

成本未知时无法跟踪美元预算，计量表显示 `budget $? left`，且不会把预算传递给子进程。未知优先于估算，估算优先于已知：一个未知的子进程会让总量变为未知。

计量表的上下文大小取上一条助手消息报告的 total tokens；窗口大小来自 `models.json` 中对应模型条目的 `contextWindow`。窗口未知时显示 `ctx 41.2k`（不带分母）；尚无消息完成时显示 `ctx ?`。

## 为什么不编辑记忆

Freehand 允许模型重写自己的对话记录。`rpi-freehand` 有意保持历史仅追加，提示缓存是主要原因之一。Provider 以前缀方式缓存提示：每次只追加的轮次都能以极低价格从缓存重读之前的对话。只要在对话记录中编辑任意位置，从该处起的前缀就发生变化，下一次请求将失去该处之后所有内容的缓存，并需以更高价格重新写入缓存。长时间运行中，大部分提示 token 都是缓存读取（计量表的 `% cached`），因此频繁整理上下文的模型很容易在丢失的缓存上花费更多。编辑功能未来可能作为可选项加入。

## 安全

Freehand 模式有意移除了护栏。开启前请阅读：

- 模型以你的权限运行 shell 命令：你的文件、网络、凭据和环境。
- 默认情况下你的 MCP 服务器保持可达，并拥有其原有访问权限。`RPI_FREEHAND_TOOLS=bash` 可只保留 bash。
- 子进程继承该模式与你的环境，包括 API key。设置 `RPI_FREEHAND_MAX_DEPTH` 限制深度，设置 `RPI_FREEHAND_BUDGET_HARD=1` 与预算限制花费。
- 预算在每次工具调用前检查，而不是在模型响应过程中检查；子进程只在启动时获知预算。因此每个运行中的进程最多可能超支一轮。
- 标记是从命令输出中解析的。命令可以伪造标记来虚增计量表，但无法减少真实花费——rpi 自身的记录仍然会记录真实用量。
- 对不信任的代码或仓库，请在容器或虚拟机中运行 rpi。

## 与 pi-freehand 的差异

- `rpi-freehand` 是由 `rpi` 加载的 Rust cdylib，而非 TypeScript pi 包。
- 环境变量主名称为 `RPI_FREEHAND_*`（接受 `PI_FREEHAND_*` 作为别名）。
- print 模式下完整用量标记在最后一条助手消息确定时写出，因此位于宿主向 stdout 打印最终答案之前；按行解析的解析器不依赖其位置。
- 无头 print 模式下 rpi 不派发 `SessionStart`，因此工具掩码在首次 `ToolCall` 时生效，而不是在首个请求前（见“工具”一节）。
- 成本/上下文窗口查询读取 `models.json`，而非宿主模型注册表句柄；内置目录模型仅在宿主报告成本为零时显示 `cost n/a`，`≈` 估算要求参考模型出现在 `models.json` 中。
- 由于 rpi 插件 ABI 没有 `appendUsage` action，子进程用量不会并入 rpi 的 footer / `/session` 总量；它在计量表、子进程摘要行和共享预算中完整计入。

## 开发

```sh
cargo test
cargo build --release
```

纯逻辑模块（`config`、`tally`、`marker`、`meter`、`prompt`、`pricing`、`catalog`、`process`）不依赖宿主类型，无需 rpi 即可单元测试。`src/engine.rs` 保存每进程状态并以纯 JSON 信封测试；`src/lib.rs` 是 ABI 接线（事件、钩子、运行时 action）。

## 致谢

- Freehand 设计、提示词与论文：Zezi Zeng、Yuke Zhao、Muzhao Tian、Yifan Yang、Qi Dai、Bei Liu、Kai Qiu、Bohan Zhuang、Jihua Zhu、Chong Luo（Microsoft Research），MIT — <https://github.com/microsoft/FreeHand>。
- 本移植所参考的 pi 扩展：`seandavi/pi-freehand`（MIT）。
- rpi 与插件 SDK：<https://github.com/pi-rust/pi-rust>。

`rpi-freehand` 是独立项目，与 Microsoft 或 pi/rpi 作者无关联，也未获其背书。

## 许可证

MIT — 见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。

# rpi-freehand

[简体中文](README.zh-CN.md)

A FreeHand mode for rpi: bash and your MCP tools, a ~130-word prompt, and a
meter that also counts the `rpi` runs the model starts on its own.

Freehand (Microsoft Research) is an agent harness built on one rule: give the
model a shell, its own memory, and a meter, and let it decide everything else.
Its paper, *Freehand: The Bitter Lesson Comes to Agent Harnesses*, reports that
with frontier models this beats harnesses that ship long prompts and dozens of
tools, on score and on cost. `rpi-freehand` brings that setup to `rpi` as a
Rust-native extension you can switch on per run. It keeps the shell and the
meter, lets your MCP tools through, and leaves out Freehand's editable
transcript (the model pruning its own context), partly to keep the prompt
cache intact.

This is a Rust port of [seandavi/pi-freehand](https://github.com/seandavi/pi-freehand)
for the `rpi` Rust agent (`rpi-plugin-sdk =1.3.0`, `rpi 1.3.0`).

> Use it only with high-end frontier models. Freehand mode takes away the
> prompt guidance and the specialized tools that smaller models lean on, and
> leaves every decision to the model. For any other model, run rpi without
> `--freehand`.

## Install

From a release (prebuilt for six targets, once a `rpi-freehand-v<version>` tag
is published):

```sh
rpi install rpi-freehand --github sternelee/rpi-freehand
```

Or build the current checkout yourself:

```sh
git clone https://github.com/sternelee/rpi-freehand
cd rpi-freehand
RUSTFLAGS="-C strip=none" rpi install --path . --force
```

Install it globally so the `rpi` processes the model starts through bash load
it too; that is what makes usage roll-up work.

Installed, it does nothing until you turn it on.

## Quick start

```sh
rpi --freehand                             # interactive, Freehand mode
rpi --freehand -p "make the failing test pass"   # headless; stdout carries a usage marker
RPI_FREEHAND=1 rpi                         # same as --freehand; inherited by child processes

# A budget the meter counts down, passed on to any rpi the model starts
RPI_FREEHAND_BUDGET_USD=5 rpi --freehand
# ...and enforced: tool calls are refused once it is spent
RPI_FREEHAND_BUDGET_USD=5 RPI_FREEHAND_BUDGET_HARD=1 rpi --freehand

# Tools: bash and MCP by default; add to that, or replace it
RPI_FREEHAND_TOOLS=+read,+edit rpi --freehand
RPI_FREEHAND_TOOLS=bash rpi --freehand
```

## What changes

| | rpi (default) | rpi with `--freehand` |
| --- | --- | --- |
| System prompt | rpi's full prompt: tool guides, guidelines, docs pointers | FreeHand's runtime description, adapted (about 130 words), in place of the preamble and tool guides |
| Tools | `read`, `bash`, `edit`, `write`, `docs`, plus extension tools | `bash` and your MCP tools; the model sets its own timeouts and builds whatever else it needs |
| Feedback | none in the transcript | a meter line after every turn: turn, context, tokens and cache share, cost, budget, elapsed, depth |
| Sub-agents | extension tools such as `delegate_task` | `rpi -p "…"` from bash; usage comes back up and is counted, at any depth |
| Budget | none | optional dollar and token budgets, reported or enforced, shared with children |

Everything else is still rpi: sessions, `/model`, themes, the footer, `/session`
totals, compaction settings and your other extensions' UI. The mode changes
what the model sees, not what you see.

The prompt replaces only rpi's preamble (and with it its tool list, rules and
docs pointers, plus any custom `--system-prompt` / `SYSTEM.md`). rpi still adds
the rest: the working directory, `AGENTS.md` project context, your skills,
`APPEND_SYSTEM.md`, and sections from other extensions.

## Tools

Freehand mode is a mask over rpi's tool selection. Before each prompt the
extension reads rpi's active tools and deactivates every tool the mask does not
keep. It never activates one. By default the mask keeps `bash` and MCP:

- tools named `mcp__*` (pi-style direct MCP exposure),
- rpi's MCP adapter tools (`mcp_list`, `mcp_call`, `mcp_resource`),
- `codemode` and `tool_search`, which is how rpi reaches MCP servers that are
  not declared directly.

Without MCP servers that is `bash` alone.

`RPI_FREEHAND_TOOLS` is a comma-separated list of tool names, where `*` matches
any characters. A list of only `+name` entries adds to the default; any other
list replaces it. Because the mask only narrows, rpi's own settings keep
working: `--tools`, `--exclude-tools` and extension tool loading still decide
what there is to keep. A tool that appears after the mask ran (for example a
late-connecting MCP server) is refused at its first call and removed from the
next prompt.

**Headless note:** `rpi -p` does not fire `SessionStart`, so the mask cannot
run before the first request's tool declarations are built. The prompt still
names only bash/MCP, and a call to any other tool is refused at the tool-call
boundary; interactive and RPC sessions mask before the first prompt.

## Nested runs and usage roll-up

In Freehand there are no subagent tools. If the model wants a helper, it runs
another agent from the shell — for example:

```sh
rpi --freehand -p "inspect the failing test and report the cause"
```

`rpi-freehand` closes the accounting loop:

- **Down, at spawn.** The extension sets `RPI_FREEHAND=1`,
  `RPI_FREEHAND_DEPTH=<depth + 1>` and whatever is left of each budget in the
  process environment, which the bash tool copies to its children. A child
  starts in the same mode, knows its depth and gets the remaining budget.
- **Up, through bash output.** A child in print mode writes one line to stdout
  when its final answer settles:

  ```text
  [freehand:usage] {"v":1,"id":"…","provider":"anthropic","model":"claude-haiku-4-5","turns":2,"depth":1,"complete":true,"input":10,"output":171,"cacheRead":6863,"cacheWrite":3118,"tokens":10162,"cost":0.00054,"costMode":"known"}
  ```

  It also writes a partial (`"complete":false`) marker to stderr after every
  non-final turn. A killed or timed-out child leaves the last partial line,
  which is what the parent keeps.
- **Counted once.** The parent finds marker lines in tool output, keeps the
  newest report per child id (a complete report beats a partial one), and adds
  only what is new since that child's last report. Markers are removed from
  what the model sees and replaced with one line per child:

  ```text
  [child run] 10.2k tokens · $0.00 · 2 turns
  [child run (cut short)] 48.0k tokens · $0.31 · 9 turns
  ```

  Each report carries the child's own usage plus everything its children
  reported, so totals roll up through any depth without double counting.

The marker format is shared with `pi-freehand`, so a child run of either
extension can be read by either parent.

Unlike pi-freehand, rpi's extension ABI has no `appendUsage` action, so child
usage is rolled into the meter, the tool-result summary and the parent's
budget, but is not added to rpi's own footer / `/session` totals.

## Configuration

Everything is set through the environment, so it reaches child processes
without extra plumbing. `RPI_FREEHAND_*` is canonical; `PI_FREEHAND_*` is
accepted as an alias for compatibility with pi-freehand and is also written
alongside the canonical variables for children.

| Variable | Default | Meaning |
| --- | --- | --- |
| `RPI_FREEHAND=1` | unset | Turn the mode on. `--freehand` sets it, so children inherit the mode. |
| `RPI_FREEHAND_TOOLS` | bash and MCP | The tools the mask keeps: names or `*` patterns, comma-separated. Only `+name` entries are added to the default. |
| `RPI_FREEHAND_DEPTH` | 0 | Set by the parent for each child; you normally leave it alone. |
| `RPI_FREEHAND_MAX_DEPTH` | unset | A process deeper than this refuses every tool call. `1` allows one level of children. |
| `RPI_FREEHAND_BUDGET_USD` | unset | Dollar budget. The meter shows what is left; children receive what is left. |
| `RPI_FREEHAND_BUDGET_TOKENS` | unset | Token budget (reported total tokens), handled the same way. |
| `RPI_FREEHAND_BUDGET_HARD=1` | unset | Refuse tool calls once either budget is spent. Without it, budgets are only reported. |
| `RPI_FREEHAND_PRICE_AS=provider/id` | unset | Price models that report tokens but no dollars (zero catalog rates, e.g. a subscription bridge) at this model's rates. Shown as an estimate: `≈$0.42`. The reference model's rates are read from the agent home's `models.json`. |

### How cost and context are worked out

For each assistant message, in order:

1. the cost the provider reported (`usage.cost.total`, which the host fills
   from its model catalog when it knows the rates);
2. otherwise the model's rates from `models.json` in the agent home
   (`~/.rpi/agent/models.json` or `$RPI_CODING_AGENT_DIR/models.json`);
3. otherwise, if `RPI_FREEHAND_PRICE_AS` names a model in `models.json`, its
   rates, marked estimated (`≈`);
4. otherwise unknown (`cost n/a`).

With an unknown cost a dollar budget cannot be tracked, so the meter shows
`budget $? left` and it is not passed to children. Unknown beats estimated
beats known: one unknown child makes the total unknown.

The meter's context size is the last assistant message's reported total tokens;
the window comes from the same model entry in `models.json` (`contextWindow`).
When the window is unknown the meter shows `ctx 41.2k` without the denominator;
when no message has completed yet it shows `ctx ?`.

## Why no memory editing

Freehand lets the model rewrite its own transcript. `rpi-freehand`
deliberately keeps history append-only, and the prompt cache is a large part
of why. Providers cache the prompt as a prefix: each turn that only appends
re-reads the earlier conversation from cache, at a fraction of the input price.
An edit anywhere in the transcript changes the prefix from that point on, so
the next request misses the cache for everything after the edit and pays to
write it to cache again. In long runs most prompt tokens are cache reads (the
meter's `% cached`), so a model that tidies its context often can easily spend
more on lost cache than it saves in context. Editing may come later as an
opt-in.

## Security

Freehand mode removes guardrails on purpose. Read this before you turn it on.

- The model runs shell commands with your permissions: your files, network,
  credentials and environment.
- Your MCP servers stay reachable by default, with whatever access they have.
  `RPI_FREEHAND_TOOLS=bash` leaves only bash.
- Children inherit the mode and your environment, including any API keys. Set
  `RPI_FREEHAND_MAX_DEPTH` to bound how deep that goes, and
  `RPI_FREEHAND_BUDGET_HARD=1` with a budget to bound what it spends.
- Budgets are checked before each tool call, not during a model response, and
  a child only learns of the budget at spawn. Expect to overshoot by up to one
  turn per running process.
- Markers are parsed from command output. A command could print a forged marker
  and inflate the meter; it cannot reduce what was really spent, which rpi's
  own accounting still records.
- For code or repositories you do not trust, run rpi in a container or VM.

## Differences from pi-freehand

- `rpi-freehand` is a Rust cdylib loaded by `rpi`, not a TypeScript pi package.
- Environment variables primary name is `RPI_FREEHAND_*` (`PI_FREEHAND_*` is
  accepted as an alias).
- In print mode the complete usage marker is written when the final assistant
  message settles, which is before the host prints the final answer text to
  stdout; line-oriented parsers do not depend on its position.
- In headless print mode, rpi does not dispatch `SessionStart`, so tool
  masking is enforced at the first `ToolCall` instead of before the first
  request (see Tools above).
- Cost / context-window lookups read `models.json` instead of a host model
  registry handle; built-in catalog models show `cost n/a` only if the host
  reported zero cost, and `≈` estimates require the reference model in
  `models.json`.
- Child usage is not appended to rpi's footer / `/session` totals because the
  rpi plugin ABI has no `appendUsage` action; it is fully counted in the meter,
  the child summary line and the shared budget.

## Development

```sh
cargo test
cargo build --release
```

The pure modules (`config`, `tally`, `marker`, `meter`, `prompt`, `pricing`,
`catalog`, `process`) have no host types and are unit tested without rpi.
`src/engine.rs` holds the per-process state and is tested with plain JSON
envelopes; `src/lib.rs` is the ABI wiring (events, hooks, runtime actions).

## Credits

- Freehand design, prompt and paper: Zezi Zeng, Yuke Zhao, Muzhao Tian, Yifan
  Yang, Qi Dai, Bei Liu, Kai Qiu, Bohan Zhuang, Jihua Zhu and Chong Luo
  (Microsoft Research), MIT — <https://github.com/microsoft/FreeHand>.
- The pi extension this port follows: `seandavi/pi-freehand` (MIT).
- rpi and the plugin SDK: <https://github.com/pi-rust/pi-rust>.

`rpi-freehand` is an independent project. It is not affiliated with or
endorsed by Microsoft or the pi/rpi authors.

## License

MIT — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

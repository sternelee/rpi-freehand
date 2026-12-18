# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Initial standalone release: a FreeHand-style mode for `rpi` (Rust-native
  extension, `rpi-plugin-sdk =1.3.0`), ported from
  [seandavi/pi-freehand](https://github.com/seandavi/pi-freehand).
- `--freehand` / `RPI_FREEHAND=1` activation, inherited by child processes.
- Tool mask that keeps `bash` and MCP tools (`mcp__*`, `mcp_*`, `codemode`,
  `tool_search`) by default; `RPI_FREEHAND_TOOLS` adds (`+name`) or replaces it.
- Adapted FreeHand system prompt replacing rpi's preamble while preserving the
  working directory, `AGENTS.md`, skills and appended sections.
- Per-turn meter appended to the turn's last tool result: turn, context,
  tokens and cache share, cost, budget, elapsed time and depth.
- Nested run usage roll-up through `[freehand:usage]` stdout/stderr markers,
  with child summaries replacing markers in tool output, shared budgets and
  `RPI_FREEHAND_MAX_DEPTH` / `RPI_FREEHAND_BUDGET_USD` /
  `RPI_FREEHAND_BUDGET_TOKENS` / `RPI_FREEHAND_BUDGET_HARD` /
  `RPI_FREEHAND_PRICE_AS` configuration.
- Cost/context lookup from the agent home's `models.json`.

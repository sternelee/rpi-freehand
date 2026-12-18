//! rpi-freehand — a FreeHand-style mode for rpi.
//!
//! After FreeHand (Microsoft Research, MIT): "give the model a shell, its own
//! memory, and a meter, and let it decide everything else."
//! <https://github.com/microsoft/FreeHand>
//! Ported to rpi as a Rust-native extension following pi-freehand
//! (<https://github.com/seandavi/pi-freehand>, MIT).
//!
//! This version keeps the shell and the meter, and lets MCP tools through.
//! Editable memory is left out on purpose: rewriting earlier turns changes
//! the prompt prefix and throws away the provider's prompt cache from the edit
//! onward.
//!
//! This file is the ABI wiring: it holds the process-global state and connects
//! rpi's events, hooks and runtime actions to the pure modules (config, tally,
//! marker, meter, prompt, pricing, catalog). See README.md for behavior and
//! environment variables.
#![forbid(unsafe_code)]
// The SDK's `export_plugin!` macro owns the C entrypoint safety contract.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod catalog;
mod config;
mod engine;
mod marker;
mod meter;
mod pricing;
mod process;
mod prompt;
mod tally;

use catalog::Catalog;
use config::{keeps, read_config_process};
use engine::State;
use marker::format_marker;
use rpi_plugin_sdk::callbacks::free_string;
use rpi_plugin_sdk::{
    EventTag, FreeStringFn, PluginApi, RuntimeActionFn, RuntimeActionId, StbString, StbStringRef,
    EVENT_HANDLER_ABORT, EVENT_HANDLER_CONTINUE,
};
use serde_json::{json, Value};
use std::ffi::c_void;
use std::io::{IsTerminal, Write};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Process-lifetime host function pointers. The action bridge's opaque
/// `user_data` is passed per callback by the host so a `/reload` that swaps
/// the bridge is picked up without stale pointers.
#[derive(Clone, Copy)]
struct HostFns {
    action: RuntimeActionFn,
    free: FreeStringFn,
}

static HOST: OnceLock<HostFns> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn install_host(host: HostFns) -> bool {
    let installed = HOST.get_or_init(|| host);
    installed.action as usize == host.action as usize
        && installed.free as usize == host.free as usize
}

fn host_fns() -> Option<HostFns> {
    HOST.get().copied()
}

fn with_state<R>(default: R, body: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|poison| poison.into_inner());
    match guard.as_mut() {
        Some(state) => body(state),
        None => default,
    }
}

fn args_vec() -> Vec<String> {
    std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

fn env_is_one(key: &str) -> bool {
    std::env::var(key).map(|v| v == "1").unwrap_or(false)
}

fn env_depth() -> Option<u32> {
    for key in ["RPI_FREEHAND_DEPTH", "PI_FREEHAND_DEPTH"] {
        if let Ok(value) = std::env::var(key) {
            if let Ok(n) = value.trim().parse::<u32>() {
                return Some(n);
            }
        }
    }
    None
}

fn detect_active(args: &[String]) -> bool {
    env_is_one("RPI_FREEHAND") || env_is_one("PI_FREEHAND") || process::args_have_freehand(args)
}

fn generate_self_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}-{:x}", std::process::id(), nanos)
}

fn set_env_pair(key: &str, value: &str) {
    std::env::set_var(format!("RPI_FREEHAND_{key}"), value);
    std::env::set_var(format!("PI_FREEHAND_{key}"), value);
}

fn remove_env_pair(key: &str) {
    std::env::remove_var(format!("RPI_FREEHAND_{key}"));
    std::env::remove_var(format!("PI_FREEHAND_{key}"));
}

/// Pass what is left of the budget down to children: the bash tool copies the
/// process environment at spawn.
fn update_child_env(state: &State) {
    if !state.active {
        return;
    }
    let remaining = state.remaining();
    if state.cfg.budget_usd.is_some() {
        match remaining.usd {
            Some(left) => set_env_pair("BUDGET_USD", &format!("{:.4}", left.max(0.0))),
            // Cost unknown: do not claim a remaining dollar budget.
            None => remove_env_pair("BUDGET_USD"),
        }
    }
    if state.cfg.budget_tokens.is_some() {
        if let Some(left) = remaining.tokens {
            set_env_pair(
                "BUDGET_TOKENS",
                &format!("{}", left.max(0.0).floor() as u64),
            );
        }
    }
}

/// Initialize the process-global state once. A reload in the same process
/// re-runs `register`; the depth/id/totals must survive it, and the depth env
/// must not be bumped a second time.
fn init_state() {
    let mut guard = STATE.lock().unwrap_or_else(|poison| poison.into_inner());
    if guard.is_some() {
        return;
    }
    let args = args_vec();
    let active = detect_active(&args);
    let depth = env_depth().unwrap_or(0);
    let cfg = read_config_process();
    let force_tui = env_is_one("RPI_FORCE_TUI");
    let print_like = process::is_print_mode(
        &args,
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
        force_tui,
    );
    let state = State::new(
        active,
        cfg,
        depth,
        generate_self_id(),
        Instant::now(),
        Catalog::load_process(),
        print_like,
    );
    if active {
        // Children inherit the mode and their depth through the environment.
        std::env::set_var("RPI_FREEHAND", "1");
        std::env::set_var("PI_FREEHAND", "1");
        let child_depth = depth.saturating_add(1).to_string();
        std::env::set_var("RPI_FREEHAND_DEPTH", &child_depth);
        std::env::set_var("PI_FREEHAND_DEPTH", &child_depth);
        update_child_env(&state);
    }
    *guard = Some(state);
}

// ---------------------------------------------------------------------------
// Host runtime actions
// ---------------------------------------------------------------------------

fn call_action(user_data: *mut c_void, id: RuntimeActionId, args: Value) -> Result<Value, String> {
    let host = host_fns().ok_or_else(|| "host functions unavailable".to_string())?;
    let encoded = args.to_string();
    let mut out = StbString::empty();
    let rc = (host.action)(
        u32::from(id),
        StbStringRef::from_str(&encoded),
        &mut out,
        user_data,
    );
    let text = rpi_plugin_sdk::stb_take!(out, Some(host.free));
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if rc != 0 {
        let error = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("runtime action failed");
        return Err(error.to_string());
    }
    Ok(value)
}

fn active_tools(user_data: *mut c_void) -> Result<Vec<String>, String> {
    let value = call_action(user_data, RuntimeActionId::GetActiveTools, json!({}))?;
    Ok(value
        .get("tools")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default())
}

/// Deactivate every active tool the mask does not keep; returns the ones left.
/// It never activates a tool.
fn mask_tools(user_data: *mut c_void) -> Result<Vec<String>, String> {
    let patterns = with_state(None, |state| {
        if state.active {
            Some(state.cfg.tools.clone())
        } else {
            None
        }
    });
    let Some(patterns) = patterns else {
        return Ok(Vec::new());
    };
    let before = active_tools(user_data)?;
    let kept: Vec<String> = before
        .iter()
        .filter(|name| keeps(&patterns, name))
        .cloned()
        .collect();
    if kept.len() != before.len() {
        call_action(
            user_data,
            RuntimeActionId::SetActiveTools,
            json!({ "tools": kept }),
        )?;
    }
    Ok(kept)
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

rpi_plugin_sdk::event_handler! {
    /// Mask the active tools before the first prompt in interactive and RPC
    /// hosts. Headless print mode does not dispatch SessionStart; there the
    /// mask is enforced at the ToolCall boundary.
    fn on_session_start(_event, data) {
        if !with_state(false, |state| state.active) {
            return EVENT_HANDLER_CONTINUE;
        }
        let _ = mask_tools(data);
        with_state((), |state| update_child_env(state));
        EVENT_HANDLER_CONTINUE
    }
}

rpi_plugin_sdk::event_handler! {
    /// Count usage, note which tool call closes the turn, update the budget
    /// environment for children, and in print mode emit the child-usage marker.
    fn on_message_end(event, _data) {
        let Some(text) = event.message_text() else {
            return EVENT_HANDLER_CONTINUE;
        };
        let Ok(payload) = serde_json::from_str::<Value>(&text) else {
            return EVENT_HANDLER_CONTINUE;
        };
        let outcome = with_state(None, |state| {
            if !state.active {
                return None;
            }
            let message = state.on_message(&payload)?;
            update_child_env(state);
            Some((
                message.is_final,
                state.print_like,
                state.depth,
                format_marker(&state.marker_payload(true)),
                format_marker(&state.marker_payload(false)),
            ))
        });
        let Some((is_final, print_like, depth, complete, partial)) = outcome else {
            return EVENT_HANDLER_CONTINUE;
        };
        if print_like {
            if is_final {
                with_state((), |state| state.marker_written = true);
                let mut stdout = std::io::stdout().lock();
                let _ = writeln!(stdout, "{complete}");
                let _ = stdout.flush();
            } else if depth > 0 {
                // pi's bash tool kills a timed-out command's process group, so
                // no exit hook runs; the last partial line is what the parent
                // keeps.
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(stderr, "\n{partial}");
            }
        }
        EVENT_HANDLER_CONTINUE
    }
}

rpi_plugin_sdk::event_handler! {
    /// Refuse calls at too deep a level, or once a hard budget is spent, and
    /// re-mask/refuse tools outside the mask (tools can appear after the mask
    /// ran, e.g. a late-connecting MCP server).
    fn on_tool_call(event, data) {
        let info = with_state(None, |state| {
            if !state.active {
                return None;
            }
            let spent = state.cfg.hard && state.spent().is_some();
            Some((state.depth, state.cfg.clone(), spent))
        });
        let Some((depth, cfg, spent)) = info else {
            return EVENT_HANDLER_CONTINUE;
        };
        if cfg.max_depth.is_some_and(|max| depth > max) {
            return EVENT_HANDLER_ABORT;
        }
        if spent {
            return EVENT_HANDLER_ABORT;
        }
        let _ = mask_tools(data);
        let Some(call) = event.tool_call() else {
            return EVENT_HANDLER_CONTINUE;
        };
        if !keeps(&cfg.tools, &call.tool_name) {
            return EVENT_HANDLER_ABORT;
        }
        if call.tool_name == "bash" {
            with_state((), |state| update_child_env(state));
        }
        EVENT_HANDLER_CONTINUE
    }
}

rpi_plugin_sdk::event_handler! {
    /// Killed, timed out or errored before a final answer: still report what
    /// was spent. stdout is reserved in print mode, so this goes to stderr.
    fn on_session_shutdown(_event, _data) {
        let marker = with_state(None, |state| {
            if !state.active
                || state.marker_written
                || !state.print_like
                || (state.turns == 0 && state.children.is_empty())
            {
                return None;
            }
            state.marker_written = true;
            Some(format_marker(&state.marker_payload(false)))
        });
        if let Some(marker) = marker {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "\n{marker}");
        }
        EVENT_HANDLER_CONTINUE
    }
}

// ---------------------------------------------------------------------------
// Return-channel hooks
// ---------------------------------------------------------------------------

rpi_plugin_sdk::string_handler! {
    /// Replace the rpi preamble with the Freehand prompt while keeping the
    /// host's appended sections (working directory, AGENTS.md, skills).
    fn on_before_agent_start(event_json, out, data) {
        if !with_state(false, |state| state.active) {
            out.write("{}".to_string());
            return 0;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(event_json) else {
            out.write("{}".to_string());
            return 0;
        };
        let current = parsed
            .get("systemPrompt")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // The prompt's tool line names the kept tools. GetActiveTools also
        // covers print mode, where SessionStart did not run to mask first.
        let tools = active_tools(data).unwrap_or_else(|_| vec!["bash".to_string()]);
        let next = with_state(String::new(), |state| state.prompt_for(current, &tools));
        if next.is_empty() || next == current {
            out.write("{}".to_string());
            return 0;
        }
        out.write(json!({ "systemPrompt": next }).to_string());
        0
    }
}

rpi_plugin_sdk::string_handler! {
    /// Read child markers out of tool output, roll them up, and put the meter
    /// on the turn's last result.
    fn on_tool_result(event_json, out, _data) {
        if !with_state(false, |state| state.active) {
            out.write("{}".to_string());
            return 0;
        }
        let Ok(envelope) = serde_json::from_str::<Value>(event_json) else {
            out.write("{}".to_string());
            return 0;
        };
        let patch = with_state(None, |state| state.transform_tool_result(&envelope));
        match patch {
            Some(patch) => out.write(patch.to_string()),
            None => out.write("{}".to_string()),
        };
        0
    }
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

fn register_flag(api: &PluginApi) {
    if let Some(register_flag) = api.register_flag {
        let _ = register_flag(
            StbStringRef::from_str("freehand"),
            StbStringRef::from_str(
                "FreeHand mode: bash and MCP tools only, a minimal prompt, a meter",
            ),
        );
    }
}

fn register(api: &PluginApi) -> i32 {
    if !install_host(HostFns {
        action: api.runtime_action,
        free: api.free_string,
    }) {
        return 1;
    }
    register_flag(api);
    init_state();

    let Some(register_event_handler) = api.register_event_handler else {
        return 1;
    };
    let events: [(EventTag, rpi_plugin_sdk::EventHandlerFn); 4] = [
        (EventTag::SessionStart, on_session_start),
        (EventTag::MessageEnd, on_message_end),
        (EventTag::ToolCall, on_tool_call),
        (EventTag::SessionShutdown, on_session_shutdown),
    ];
    for (tag, handler) in events {
        let rc = register_event_handler(tag, handler, api.user_data);
        if rc != 0 {
            return rc;
        }
    }

    if let Some(register_prompt) = api.register_before_agent_start {
        let rc = register_prompt(on_before_agent_start, free_string, api.user_data);
        if rc != 0 {
            return rc;
        }
    }

    // Optional on hosts that predate the tool_result transform slot (-1):
    // the extension still masks tools, swaps the prompt and emits markers.
    let rc = rpi_plugin_sdk::register_tool_result(api, on_tool_result, api.user_data);
    if rc != 0 && rc != -1 {
        return rc;
    }
    0
}

rpi_plugin_sdk::export_shared_plugin!(register);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_prefix_matches_pi_freehand() {
        assert_eq!(marker::MARKER, "[freehand:usage]");
    }
}

//! The system prompt, adapted from FreeHand's `src/freehand/prompt.md`
//! (<https://github.com/microsoft/FreeHand>, MIT, © Microsoft Corporation) by
//! way of pi-freehand (MIT, seandavi/pi-freehand).
//!
//! Changes from the original: the editable-context paragraph is removed
//! (history stays append-only so the prompt cache survives), the tool line
//! names the tools the mask left active, and the meter sentence says where
//! the line goes and mentions the budget when one is set.

pub struct PromptOptions {
    pub budget: bool,
    /// The tools to name: the active ones the mask left, without MCP tools.
    pub tools: Vec<String>,
}

pub fn build_prompt(opts: &PromptOptions) -> String {
    let mut parts: Vec<String> = vec![
        "You are a coding agent. You run inside a minimal framework: one loop that sends this conversation to you, executes the tools you call, and appends their results. Nothing else is decided for you. How you approach the task, how you use your context, and so on are all yours to manage. We do not restrict how you complete the task; your goal is to complete it as efficiently and accurately as possible, giving it your best effort.".into(),
    ];
    if !opts.tools.is_empty() {
        parts.push(format!(
            "{}: {}.",
            if opts.tools.len() == 1 {
                "Tool"
            } else {
                "Tools"
            },
            opts.tools.join(", ")
        ));
    }
    let budget = if opts.budget { ", the budget left" } else { "" };
    parts.push(format!(
        "After each turn the framework appends one line to the last tool result with the turn number, the current context size, tokens and cost so far{budget}, and elapsed time. When the task is done, reply without calling a tool: that reply ends the task, so say what was produced and where."
    ));
    parts.join("\n\n")
}

/// Replace the rpi preamble of a composed system prompt with the Freehand
/// prompt, keeping everything rpi adds after it: the working-directory line,
/// APPEND_SYSTEM.md, project context (AGENTS.md), and the skills listing.
/// A custom prompt (for example `--system-prompt` or SYSTEM.md) is replaced
/// as a whole, as pi-freehand does; any recognized project-context / skills
/// tail is preserved.
pub fn replace_prompt(current: &str, freehand: &str) -> String {
    const RPI_PREAMBLE_START: &str = "You are an expert coding assistant operating inside rpi";
    const CWD_PREFIX: &str = "Current working directory: ";
    const CONTEXT_MARKERS: &[&str] = &["\n\n<project_context>", "\n\nThe following skills"];

    if current.starts_with(RPI_PREAMBLE_START) {
        if let Some(cwd_at) = current.find(CWD_PREFIX) {
            // Find the start of the line holding the working directory.
            let line_start = current[..cwd_at].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let suffix = &current[line_start..];
            return format!("{freehand}\n\n{suffix}");
        }
        return freehand.to_string();
    }

    if let Some(at) = CONTEXT_MARKERS
        .iter()
        .filter_map(|marker| current.find(marker))
        .min()
    {
        return format!("{freehand}{}", &current[at..]);
    }

    freehand.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_names_tools_and_budget() {
        let single = build_prompt(&PromptOptions {
            budget: false,
            tools: vec!["bash".into()],
        });
        assert!(single.contains("\n\nTool: bash.\n\n"));
        assert!(single.contains("tokens and cost so far, and elapsed time."));
        let many = build_prompt(&PromptOptions {
            budget: true,
            tools: vec!["bash".into(), "codemode".into()],
        });
        assert!(many.contains("Tools: bash, codemode."));
        assert!(many.contains("tokens and cost so far, the budget left, and elapsed time."));
        let none = build_prompt(&PromptOptions {
            budget: false,
            tools: Vec::new(),
        });
        assert!(!none.contains("\n\nTool"));
    }

    #[test]
    fn replace_prompt_keeps_cwd_context_and_skills() {
        let current = "You are an expert coding assistant operating inside rpi, a coding agent harness. \
You help users by reading files, executing commands, editing code, and writing new files.\n\n\
Available tools:\n- bash — Run a command\n\nGuidelines:\n- Be concise\n\n\
Current working directory: /work/project\n\nAPPENDED RULES\n\n<project_context>\n<project_instructions path=\"/work/project/AGENTS.md\">\n# rules\n</project_instructions>\n\n\
The following skills provide specialized instructions for specific tasks.\n";
        let next = replace_prompt(current, "FREEHAND");
        assert!(next.starts_with("FREEHAND\n\nCurrent working directory: /work/project"));
        assert!(next.contains("APPENDED RULES"));
        assert!(next.contains("<project_instructions"));
        assert!(next.contains("The following skills"));
        assert!(!next.contains("You are an expert coding assistant"));
    }

    #[test]
    fn replace_prompt_keeps_context_tail_of_custom_prompt() {
        let current = "CUSTOM PROMPT\n\n<project_context>\n# AGENTS\n</project_context>";
        let next = replace_prompt(current, "FREEHAND");
        assert_eq!(
            next,
            "FREEHAND\n\n<project_context>\n# AGENTS\n</project_context>"
        );
        let bare = replace_prompt("CUSTOM PROMPT", "FREEHAND");
        assert_eq!(bare, "FREEHAND");
    }
}

//! CLI/environment detection helpers. Pure: takes arguments and TTY facts as
//! parameters so tests do not depend on the test runner's terminal.

/// Whether the process arguments request Freehand mode (`--freehand`). Also
/// accepts `--freehand=true` / `--freehand=1`; `--freehand=false` is off.
pub fn args_have_freehand<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for arg in args {
        let arg = arg.as_ref();
        if arg == "--" {
            break;
        }
        if arg == "--freehand" {
            return true;
        }
        if let Some(value) = arg.strip_prefix("--freehand=") {
            let value = value.trim().to_ascii_lowercase();
            if !matches!(value.as_str(), "0" | "false" | "no" | "off" | "") {
                return true;
            }
        }
    }
    false
}

/// Decide whether the host is in a headless text-output mode (print or
/// console-like) where the child-usage marker belongs on stdout/stderr instead
/// of corrupting the TUI. Mirrors `rpi`'s `resolve_mode` rules closely enough
/// for marker placement: RPC/JSON/server modes produce machine output on
/// stdout, the TUI owns the terminal, and print mode is selected by `-p`,
/// `--print`, `--mode text`, piped stdin, or non-TTY stdout.
pub fn is_print_mode<I, S>(args: I, stdin_tty: bool, stdout_tty: bool, force_tui: bool) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_string()).collect();
    let mut mode: Option<String> = None;
    let mut print_flag = false;
    let mut console = false;
    let mut server_like = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--mode" {
            if let Some(next) = args.get(i + 1) {
                mode = Some(next.to_ascii_lowercase());
                i += 1;
            }
        } else if let Some(value) = arg.strip_prefix("--mode=") {
            mode = Some(value.to_ascii_lowercase());
        } else if arg == "-p" || arg == "--print" {
            print_flag = true;
        } else if arg == "--console" {
            console = true;
        } else if arg == "--server"
            || arg == "--webserver"
            || arg == "--web"
            || arg == "--http"
            || arg == "--connect"
        {
            server_like = true;
        }
        i += 1;
    }
    if server_like || matches!(mode.as_deref(), Some("rpc") | Some("json")) {
        return false;
    }
    if console {
        return false;
    }
    if force_tui {
        return false;
    }
    if print_flag {
        return true;
    }
    !(stdin_tty && stdout_tty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_freehand_argument_forms() {
        assert!(args_have_freehand(["rpi", "--freehand"]));
        assert!(args_have_freehand(["rpi", "--freehand=true"]));
        assert!(args_have_freehand(["rpi", "--freehand=1"]));
        assert!(!args_have_freehand(["rpi"]));
        assert!(!args_have_freehand(["rpi", "--freehand=false"]));
        assert!(!args_have_freehand(["rpi", "--freehand=0"]));
        assert!(!args_have_freehand(["rpi", "--", "--freehand"]));
        assert!(args_have_freehand(["rpi", "--freehand=0", "--freehand"]));
    }

    #[test]
    fn print_mode_follows_rpi_resolution_rules() {
        assert!(is_print_mode(["rpi", "-p"], true, true, false));
        assert!(is_print_mode(["rpi", "--print"], true, true, false));
        assert!(!is_print_mode(["rpi", "--mode", "text"], true, true, false));
        assert!(is_print_mode(["rpi", "--mode", "text"], true, false, false));
        assert!(is_print_mode(["rpi"], false, true, false));
        assert!(is_print_mode(["rpi"], true, false, false));
        assert!(!is_print_mode(["rpi"], true, true, false));
        assert!(!is_print_mode(
            ["rpi", "--mode", "json"],
            true,
            false,
            false
        ));
        assert!(!is_print_mode(["rpi", "--mode=rpc"], false, false, false));
        assert!(!is_print_mode(["rpi", "--server"], false, false, false));
        assert!(!is_print_mode(["rpi", "--console"], false, false, false));
        assert!(!is_print_mode(["rpi", "-p"], false, false, true));
    }
}

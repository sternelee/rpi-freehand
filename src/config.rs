//! Environment-derived configuration. Pure: reads through a passed-in env
//! accessor so tests never touch the process environment.

/// What the tool mask keeps by default: bash, MCP tools (both pi-style
/// `mcp__server__tool` names and rpi's `mcp_list` / `mcp_call` / `mcp_resource`
/// adapter tools), and the two indirection tools nested MCP tools can be
/// reached through (`codemode`, `tool_search`).
pub const DEFAULT_TOOLS: &[&str] = &[
    "bash",
    "mcp__*",
    "mcp_*",
    "*mcp_resource*",
    "codemode",
    "tool_search",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Name patterns (`*` matches any characters) of the tools left active;
    /// every other tool is deactivated.
    pub tools: Vec<String>,
    /// Refuse every tool call when this process is deeper than this.
    pub max_depth: Option<u32>,
    pub budget_usd: Option<f64>,
    pub budget_tokens: Option<f64>,
    /// Refuse tool calls once a budget is spent; otherwise the meter only reports.
    pub hard: bool,
    /// Model whose rates price token-only (zero-rate) usage, as an estimate.
    pub price_as: Option<(String, String)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tools: default_tools(),
            max_depth: None,
            budget_usd: None,
            budget_tokens: None,
            hard: false,
            price_as: None,
        }
    }
}

pub fn default_tools() -> Vec<String> {
    DEFAULT_TOOLS.iter().map(|s| (*s).to_string()).collect()
}

/// A finite number, or `None` for unset, blank or unparseable values.
pub fn num(v: Option<&str>) -> Option<f64> {
    let v = v?;
    if v.trim().is_empty() {
        return None;
    }
    let n: f64 = v.trim().parse().ok()?;
    n.is_finite().then_some(n)
}

/// Whether a tool name matches one of the `*` patterns (anchored, `*` matches
/// any sequence including the empty string).
pub fn keeps(patterns: &[String], name: &str) -> bool {
    patterns.iter().any(|pattern| wildcard_match(pattern, name))
}

/// Anchored glob match where `*` matches any sequence of characters.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// A list of only `+name` entries adds to the default; any other list replaces it.
pub fn read_tools(v: Option<&str>) -> Vec<String> {
    let list: Vec<String> = v
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if list.is_empty() {
        return default_tools();
    }
    let names: Vec<String> = list
        .iter()
        .map(|s| s.strip_prefix('+').unwrap_or(s).to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if list.iter().all(|s| s.starts_with('+')) {
        let mut out = default_tools();
        out.extend(names);
        out
    } else {
        names
    }
}

/// Read a Freehand environment variable: `RPI_FREEHAND_<key>` (canonical), then
/// `PI_FREEHAND_<key>` (compatibility with pi-freehand).
pub fn env_value(env: &dyn Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    env(&format!("RPI_FREEHAND_{key}")).or_else(|| env(&format!("PI_FREEHAND_{key}")))
}

pub fn read_config(env: &dyn Fn(&str) -> Option<String>) -> Config {
    let tools = read_tools(env_value(env, "TOOLS").as_deref());
    let max_depth = num(env_value(env, "MAX_DEPTH").as_deref())
        .filter(|n| *n >= 0.0)
        .map(|n| n.trunc() as u32);
    let price_as = env_value(env, "PRICE_AS").and_then(|pa| {
        let i = pa.find('/')?;
        if i == 0 || i + 1 >= pa.len() {
            return None;
        }
        Some((pa[..i].to_string(), pa[i + 1..].to_string()))
    });
    Config {
        tools,
        max_depth,
        budget_usd: num(env_value(env, "BUDGET_USD").as_deref()),
        budget_tokens: num(env_value(env, "BUDGET_TOKENS").as_deref()),
        hard: env_value(env, "BUDGET_HARD").as_deref() == Some("1"),
        price_as,
    }
}

pub fn read_config_process() -> Config {
    read_config(&|key| std::env::var(key).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |key: &str| map.get(key).cloned()
    }

    #[test]
    fn wildcard_matches_anchored_patterns() {
        assert!(wildcard_match("bash", "bash"));
        assert!(!wildcard_match("bash", "bashy"));
        assert!(!wildcard_match("bashy", "bash"));
        assert!(wildcard_match("mcp__*", "mcp__docs__search"));
        assert!(wildcard_match("*mcp_resource*", "x_mcp_resource_y"));
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(wildcard_match("a**b", "ab"));
        assert!(!wildcard_match("a*b", "ac"));
    }

    #[test]
    fn keeps_filters_by_pattern_list() {
        let patterns = read_tools(None);
        assert!(keeps(&patterns, "bash"));
        assert!(keeps(&patterns, "mcp__docs__search"));
        assert!(keeps(&patterns, "mcp_resource"));
        assert!(keeps(&patterns, "mcp_list"));
        assert!(keeps(&patterns, "codemode"));
        assert!(!keeps(&patterns, "read"));
        assert!(!keeps(&patterns, "edit"));
    }

    #[test]
    fn read_tools_defaults_adds_or_replaces() {
        assert_eq!(read_tools(None), default_tools());
        assert_eq!(read_tools(Some("  ")), default_tools());
        let added = read_tools(Some("+read,+web_*"));
        assert!(keeps(&added, "bash"));
        assert!(keeps(&added, "read"));
        assert!(keeps(&added, "web_search"));
        let replaced = read_tools(Some("bash"));
        assert_eq!(replaced, vec!["bash"]);
        assert!(!keeps(&replaced, "mcp_list"));
    }

    #[test]
    fn num_parses_finite_values_only() {
        assert_eq!(num(None), None);
        assert_eq!(num(Some("")), None);
        assert_eq!(num(Some("  ")), None);
        assert_eq!(num(Some("abc")), None);
        assert_eq!(num(Some("infinite")), None);
        assert_eq!(num(Some("2.5")), Some(2.5));
    }

    #[test]
    fn config_prefers_rpi_vars_and_falls_back_to_pi_vars() {
        let env = env_of(&[
            ("PI_FREEHAND_TOOLS", "bash"),
            ("PI_FREEHAND_BUDGET_USD", "5"),
            ("RPI_FREEHAND_BUDGET_USD", "2.5"),
            ("RPI_FREEHAND_MAX_DEPTH", "1"),
            ("PI_FREEHAND_BUDGET_HARD", "1"),
            ("RPI_FREEHAND_PRICE_AS", "anthropic/claude-haiku-4-5"),
        ]);
        let cfg = read_config(&env);
        assert_eq!(cfg.tools, vec!["bash"]);
        assert_eq!(cfg.budget_usd, Some(2.5));
        assert_eq!(cfg.max_depth, Some(1));
        assert!(cfg.hard);
        assert_eq!(
            cfg.price_as,
            Some(("anthropic".into(), "claude-haiku-4-5".into()))
        );
    }

    #[test]
    fn price_as_requires_provider_and_id() {
        let env = env_of(&[("RPI_FREEHAND_PRICE_AS", "noslash")]);
        assert_eq!(read_config(&env).price_as, None);
        let env = env_of(&[("RPI_FREEHAND_PRICE_AS", "a/")]);
        assert_eq!(read_config(&env).price_as, None);
        let env = env_of(&[("RPI_FREEHAND_PRICE_AS", "/b")]);
        assert_eq!(read_config(&env).price_as, None);
    }
}

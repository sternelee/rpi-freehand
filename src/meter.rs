//! The meter line appended to the last tool result of each turn. Pure: no host types.

use crate::tally::{fmt_cost, fmt_elapsed, fmt_tok, Tally};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContextInfo {
    pub tokens: Option<u64>,
    pub window: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeterInput {
    pub turns: u64,
    pub context: Option<ContextInfo>,
    pub total: Tally,
    pub self_tally: Tally,
    pub child_runs: usize,
    pub budget_usd: Option<f64>,
    pub budget_tokens: Option<f64>,
    /// What is left; usd is `None` when a dollar budget is set but cost is unknown.
    pub remaining: Remaining,
    pub elapsed_ms: u64,
    pub depth: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Remaining {
    pub usd: Option<f64>,
    pub tokens: Option<f64>,
}

pub fn meter_line(m: &MeterInput) -> String {
    let t = &m.total;
    let ctx = match m.context {
        Some(c) => match (c.tokens, c.window) {
            (Some(tokens), Some(window)) => {
                format!("ctx {}/{}", fmt_tok(tokens as f64), fmt_tok(window as f64))
            }
            (Some(tokens), None) => format!("ctx {}", fmt_tok(tokens as f64)),
            _ => "ctx ?".to_string(),
        },
        None => "ctx ?".to_string(),
    };
    let prompt = t.input + t.cache_read + t.cache_write;
    let cached = if prompt > 0 {
        ((100.0 * t.cache_read as f64) / prompt as f64).round() as u64
    } else {
        0
    };
    let mut bits = vec![
        format!("turn {}", m.turns),
        ctx,
        format!("tokens {} ({}% cached)", fmt_tok(t.tokens as f64), cached),
    ];
    if m.child_runs > 0 {
        bits.push(format!(
            "{} (self {}, {} child run{})",
            fmt_cost(t),
            fmt_cost(&m.self_tally),
            m.child_runs,
            if m.child_runs > 1 { "s" } else { "" }
        ));
    } else {
        bits.push(fmt_cost(t));
    }
    if m.budget_usd.is_some() {
        bits.push(match m.remaining.usd {
            Some(left) => format!("budget ${left:.2} left"),
            None => "budget $? left".into(),
        });
    }
    if m.budget_tokens.is_some() {
        let left = m.remaining.tokens.unwrap_or(0.0).max(0.0);
        bits.push(format!("budget {} tok left", fmt_tok(left)));
    }
    bits.push(fmt_elapsed(m.elapsed_ms));
    if m.depth > 0 {
        bits.push(format!("depth {}", m.depth));
    }
    format!("[meter] {}", bits.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::CostMode;

    fn tally(tokens: u64, cost: f64, mode: CostMode) -> Tally {
        Tally {
            input: tokens / 2,
            output: 0,
            cache_read: tokens / 2,
            cache_write: 0,
            tokens,
            cost,
            cost_mode: mode,
        }
    }

    #[test]
    fn formats_a_plain_meter_line() {
        let line = meter_line(&MeterInput {
            turns: 7,
            context: Some(ContextInfo {
                tokens: Some(41_200),
                window: Some(200_000),
            }),
            total: tally(233_000, 0.62, CostMode::Known),
            self_tally: tally(233_000, 0.62, CostMode::Known),
            child_runs: 0,
            budget_usd: None,
            budget_tokens: None,
            remaining: Remaining::default(),
            elapsed_ms: 190_000,
            depth: 0,
        });
        assert_eq!(
            line,
            "[meter] turn 7 · ctx 41.2k/200.0k · tokens 233.0k (50% cached) · $0.62 · 3m10s"
        );
    }

    #[test]
    fn includes_child_runs_budgets_and_depth() {
        let total = Tally {
            input: 100,
            output: 100,
            cache_read: 800,
            cache_write: 0,
            tokens: 1_000,
            cost: 0.5,
            cost_mode: CostMode::Known,
        };
        let self_tally = Tally {
            input: 50,
            output: 50,
            cache_read: 400,
            cache_write: 0,
            tokens: 500,
            cost: 0.2,
            cost_mode: CostMode::Known,
        };
        let line = meter_line(&MeterInput {
            turns: 2,
            context: Some(ContextInfo {
                tokens: Some(1000),
                window: None,
            }),
            total,
            self_tally,
            child_runs: 2,
            budget_usd: Some(5.0),
            budget_tokens: Some(10_000.0),
            remaining: Remaining {
                usd: Some(4.38),
                tokens: Some(9000.0),
            },
            elapsed_ms: 10_000,
            depth: 1,
        });
        assert_eq!(
            line,
            "[meter] turn 2 · ctx 1.0k · tokens 1.0k (89% cached) · $0.50 (self $0.20, 2 child runs) · budget $4.38 left · budget 9.0k tok left · 10s · depth 1"
        );
    }

    #[test]
    fn unknown_cost_shows_question_mark_budget() {
        let total = tally(1000, 0.0, CostMode::Unknown);
        let line = meter_line(&MeterInput {
            turns: 1,
            context: None,
            total: total.clone(),
            self_tally: total,
            child_runs: 0,
            budget_usd: Some(5.0),
            budget_tokens: None,
            remaining: Remaining::default(),
            elapsed_ms: 0,
            depth: 0,
        });
        assert!(line.contains("ctx ?"));
        assert!(line.contains("cost n/a"));
        assert!(line.contains("budget $? left"));
    }
}

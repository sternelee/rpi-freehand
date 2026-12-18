//! Usage arithmetic and formatting. Pure: no host types.

use serde::{Deserialize, Serialize};

/// Whether a dollar figure is reported by the provider, estimated from a
/// reference model, or not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostMode {
    #[default]
    Known,
    Estimated,
    Unknown,
}

/// One process's usage: its own plus everything it collected from children.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Reported total tokens.
    pub tokens: u64,
    /// Dollars, where known or estimated.
    pub cost: f64,
    #[serde(default)]
    pub cost_mode: CostMode,
}

pub fn zero() -> Tally {
    Tally::default()
}

/// Combine cost modes: anything unknown makes the sum unknown; any estimate
/// makes it an estimate.
pub fn worse(a: CostMode, b: CostMode) -> CostMode {
    if a == CostMode::Unknown || b == CostMode::Unknown {
        CostMode::Unknown
    } else if a == CostMode::Estimated || b == CostMode::Estimated {
        CostMode::Estimated
    } else {
        CostMode::Known
    }
}

/// Add `t` into `into`, in place.
pub fn add(into: &mut Tally, t: &Tally) {
    into.input += t.input;
    into.output += t.output;
    into.cache_read += t.cache_read;
    into.cache_write += t.cache_write;
    into.tokens += t.tokens;
    into.cost += t.cost;
    into.cost_mode = worse(into.cost_mode, t.cost_mode);
}

pub fn fmt_tok(n: f64) -> String {
    if n >= 1e6 {
        format!("{:.2}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}k", n / 1e3)
    } else if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

pub fn fmt_cost(t: &Tally) -> String {
    if t.cost_mode == CostMode::Unknown {
        return "cost n/a".into();
    }
    let prefix = if t.cost_mode == CostMode::Estimated {
        "≈"
    } else {
        ""
    };
    format!("{prefix}${:.2}", t.cost)
}

pub fn fmt_elapsed(ms: u64) -> String {
    let s = ((ms as f64) / 1000.0).round() as u64;
    let m = s / 60;
    if m > 0 {
        format!("{m}m{:02}s", s % 60)
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
        cost: f64,
        mode: CostMode,
    ) -> Tally {
        Tally {
            input,
            output,
            cache_read,
            cache_write,
            tokens: input + output + cache_read + cache_write,
            cost,
            cost_mode: mode,
        }
    }

    #[test]
    fn add_and_worse_modes() {
        let mut total = zero();
        add(&mut total, &tally(10, 5, 100, 20, 0.5, CostMode::Known));
        add(&mut total, &tally(1, 2, 3, 4, 0.25, CostMode::Estimated));
        assert_eq!(total.input, 11);
        assert_eq!(total.output, 7);
        assert_eq!(total.cache_read, 103);
        assert_eq!(total.cache_write, 24);
        assert_eq!(total.tokens, 145);
        assert!((total.cost - 0.75).abs() < 1e-12);
        assert_eq!(total.cost_mode, CostMode::Estimated);

        add(&mut total, &tally(0, 0, 0, 0, 0.0, CostMode::Unknown));
        assert_eq!(total.cost_mode, CostMode::Unknown);
        assert_eq!(worse(CostMode::Unknown, CostMode::Known), CostMode::Unknown);
        assert_eq!(worse(CostMode::Known, CostMode::Known), CostMode::Known);
    }

    #[test]
    fn formats_tokens_costs_and_elapsed() {
        assert_eq!(fmt_tok(0.0), "0");
        assert_eq!(fmt_tok(999.0), "999");
        assert_eq!(fmt_tok(1000.0), "1.0k");
        assert_eq!(fmt_tok(10200.0), "10.2k");
        assert_eq!(fmt_tok(1_234_567.0), "1.23M");
        let known = tally(0, 0, 0, 0, 1.236, CostMode::Known);
        assert_eq!(fmt_cost(&known), "$1.24");
        let estimated = tally(0, 0, 0, 0, 0.42, CostMode::Estimated);
        assert_eq!(fmt_cost(&estimated), "≈$0.42");
        let unknown = tally(0, 0, 0, 0, 0.0, CostMode::Unknown);
        assert_eq!(fmt_cost(&unknown), "cost n/a");
        assert_eq!(fmt_elapsed(0), "0s");
        assert_eq!(fmt_elapsed(190_000), "3m10s");
        assert_eq!(fmt_elapsed(61_000), "1m01s");
    }
}

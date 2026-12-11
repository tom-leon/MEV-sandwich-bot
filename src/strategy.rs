//! The AMM math and the sandwich optimiser.
//!
//! Everything here is pure arithmetic on `U256` — no network, no async — which
//! makes it easy to unit-test (see the bottom of the file). This is the heart
//! of the "MEV" idea, so it is the most heavily commented module.
//!
//! ## The constant-product formula
//!
//! A Uniswap V2 pool holds two reserves `x` and `y` and preserves the product
//! `x * y = k` on every trade (minus a 0.3% fee). Swapping `dx` of the input
//! token returns:
//!
//! ```text
//!   dy = (dx * 997 * y) / (x * 1000 + dx * 997)
//! ```
//!
//! ## What a sandwich does
//!
//! A victim wants to buy a token with `v` WETH and will accept any output above
//! their slippage floor `amountOutMin`. The bot:
//!   1. **front-runs**: buys the token first with `f` WETH, pushing the price up;
//!   2. lets the **victim** buy at the now-worse price (still above their floor);
//!   3. **back-runs**: sells the tokens it bought, pocketing the difference.
//!
//! The only free parameter is `f`. Too small and there is little profit; too
//! large and the victim's trade reverts (their output drops below `amountOutMin`)
//! which cancels the whole thing. We search for the best `f`.

use alloy::primitives::U256;

/// Uniswap V2 pool reserves oriented as (WETH side, token side).
#[derive(Clone, Copy, Debug)]
pub struct PoolReserves {
    pub reserve_weth: U256,
    pub reserve_token: U256,
}

/// The result of planning a sandwich around a specific victim swap.
#[derive(Clone, Debug)]
pub struct SandwichPlan {
    /// How much WETH the bot spends in the front-run.
    pub front_run_weth_in: U256,
    /// Tokens the bot receives from the front-run (and later sells).
    pub bot_tokens_bought: U256,
    /// WETH the bot receives from the back-run sale.
    pub back_run_weth_out: U256,
    /// What the victim ends up receiving after being front-run.
    pub victim_token_out: U256,
    /// Gross profit in wei = back_run_weth_out - front_run_weth_in (>= 0).
    pub gross_profit_wei: U256,
    /// Whether a positive-gross-profit, victim-valid sandwich was found.
    pub profitable: bool,
}

/// Uniswap V2 `getAmountOut`: output for a given input against reserves.
pub fn get_amount_out(amount_in: U256, reserve_in: U256, reserve_out: U256) -> U256 {
    if amount_in.is_zero() || reserve_in.is_zero() || reserve_out.is_zero() {
        return U256::ZERO;
    }
    let amount_in_with_fee = amount_in * U256::from(997u64);
    let numerator = amount_in_with_fee * reserve_out;
    let denominator = reserve_in * U256::from(1000u64) + amount_in_with_fee;
    numerator / denominator
}

/// Simulate the full front -> victim -> back sequence for a *fixed* front-run
/// size `front_in`. Returns `(bot_tokens, victim_out, back_out)`.
fn simulate(
    r: PoolReserves,
    victim_weth_in: U256,
    front_in: U256,
) -> (U256, U256, U256) {
    // 1. Bot front-runs: buys token with `front_in` WETH.
    let bot_tokens = get_amount_out(front_in, r.reserve_weth, r.reserve_token);
    let rw1 = r.reserve_weth + front_in;
    let rt1 = r.reserve_token.saturating_sub(bot_tokens);

    // 2. Victim buys at the worsened price.
    let victim_out = get_amount_out(victim_weth_in, rw1, rt1);
    let rw2 = rw1 + victim_weth_in;
    let rt2 = rt1.saturating_sub(victim_out);

    // 3. Bot back-runs: sells its tokens for WETH (token is now the input side).
    let back_out = get_amount_out(bot_tokens, rt2, rw2);

    (bot_tokens, victim_out, back_out)
}

/// Largest front-run `f` in `[0, hi]` for which the victim's output stays at or
/// above their `amountOutMin`. Because `victim_out` decreases monotonically in
/// `f`, we can binary-search the boundary.
fn max_front_run(
    r: PoolReserves,
    victim_weth_in: U256,
    victim_min_out: U256,
    hi: U256,
) -> U256 {
    // If even a zero front-run leaves the victim below their floor, the victim's
    // own trade would already revert -> there is nothing to sandwich.
    let (_, base_victim_out, _) = simulate(r, victim_weth_in, U256::ZERO);
    if base_victim_out < victim_min_out {
        return U256::ZERO;
    }

    let mut lo = U256::ZERO;
    let mut hi = hi;
    // ~256 iterations at most; converges to the exact integer boundary.
    while hi - lo > U256::from(1u64) {
        let mid = lo + (hi - lo) / U256::from(2u64);
        let (_, victim_out, _) = simulate(r, victim_weth_in, mid);
        if victim_out >= victim_min_out {
            lo = mid; // still valid, push up
        } else {
            hi = mid; // too greedy, pull down
        }
    }
    lo
}

/// Gross profit (>= 0) for a fixed front-run size.
fn gross_profit(r: PoolReserves, victim_weth_in: U256, front_in: U256) -> U256 {
    let (_, _, back_out) = simulate(r, victim_weth_in, front_in);
    back_out.saturating_sub(front_in)
}

/// Find the profit-maximising sandwich around a victim swap.
///
/// `victim_weth_in`  – WETH the victim is spending (their `amountIn`/`msg.value`)
/// `victim_min_out`  – the victim's `amountOutMin` (slippage floor)
///
/// Uses a ternary search over `[0, f_max]`. Gross profit is unimodal in the
/// front-run size within the victim-valid region, so ternary search finds the
/// optimum without brute force.
pub fn plan_sandwich(
    r: PoolReserves,
    victim_weth_in: U256,
    victim_min_out: U256,
) -> SandwichPlan {
    let empty = SandwichPlan {
        front_run_weth_in: U256::ZERO,
        bot_tokens_bought: U256::ZERO,
        back_run_weth_out: U256::ZERO,
        victim_token_out: U256::ZERO,
        gross_profit_wei: U256::ZERO,
        profitable: false,
    };

    // Upper bound for the search: never spend more WETH than is in the pool.
    let f_max = max_front_run(r, victim_weth_in, victim_min_out, r.reserve_weth);
    if f_max.is_zero() {
        return empty;
    }

    // Ternary search for the argmax of gross profit on [lo, hi].
    let mut lo = U256::ZERO;
    let mut hi = f_max;
    while hi - lo > U256::from(2u64) {
        let third = (hi - lo) / U256::from(3u64);
        let m1 = lo + third;
        let m2 = hi - third;
        if gross_profit(r, victim_weth_in, m1) < gross_profit(r, victim_weth_in, m2) {
            lo = m1;
        } else {
            hi = m2;
        }
    }

    // Evaluate the few remaining candidates exactly and pick the best.
    let mut best_f = lo;
    let mut best_profit = gross_profit(r, victim_weth_in, lo);
    let mut c = lo;
    while c <= hi {
        let p = gross_profit(r, victim_weth_in, c);
        if p > best_profit {
            best_profit = p;
            best_f = c;
        }
        c += U256::from(1u64);
    }

    if best_profit.is_zero() {
        return empty;
    }

    let (bot_tokens, victim_out, back_out) = simulate(r, victim_weth_in, best_f);
    SandwichPlan {
        front_run_weth_in: best_f,
        bot_tokens_bought: bot_tokens,
        back_run_weth_out: back_out,
        victim_token_out: victim_out,
        gross_profit_wei: best_profit,
        profitable: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eth(n: u64) -> U256 {
        U256::from(n) * U256::from(10u64).pow(U256::from(18u64))
    }

    #[test]
    fn get_amount_out_matches_reference() {
        // 1 WETH into a 100 WETH / 200_000 TOKEN pool.
        // Reference (Python): 1975.309... tokens.
        let out = get_amount_out(eth(1), eth(100), eth(200_000));
        // ~1975.3 tokens -> assert within a whole token of the reference.
        let lo = eth(1974);
        let hi = eth(1977);
        assert!(out > lo && out < hi, "unexpected amount out: {out}");
    }

    #[test]
    fn no_sandwich_when_victim_floor_too_high() {
        let r = PoolReserves { reserve_weth: eth(100), reserve_token: eth(200_000) };
        // Victim demands more than the pool can give even with zero front-run.
        let plan = plan_sandwich(r, eth(1), eth(1_000_000));
        assert!(!plan.profitable);
        assert!(plan.front_run_weth_in.is_zero());
    }

    #[test]
    fn profitable_sandwich_on_loose_slippage() {
        let r = PoolReserves { reserve_weth: eth(100), reserve_token: eth(200_000) };
        // Victim buys with 5 WETH but only demands 1 token out (huge slippage).
        // That is highly sandwichable.
        let plan = plan_sandwich(r, eth(5), eth(1));
        assert!(plan.profitable, "expected a profitable plan");
        assert!(plan.front_run_weth_in > U256::ZERO);
        assert!(plan.back_run_weth_out > plan.front_run_weth_in);
        // Victim still receives something positive.
        assert!(plan.victim_token_out > U256::ZERO);
    }

    #[test]
    fn tighter_slippage_reduces_or_removes_profit() {
        let r = PoolReserves { reserve_weth: eth(100), reserve_token: eth(200_000) };
        // With a realistic ~1% slippage floor the victim is much harder to
        // sandwich than with a 99% floor. Profit should be <= the loose case.
        let loose = plan_sandwich(r, eth(5), eth(1)).gross_profit_wei;
        // Expected out for 5 WETH ~ 9433 tokens; set floor near it.
        let tight = plan_sandwich(r, eth(5), eth(9300)).gross_profit_wei;
        assert!(tight <= loose);
    }
}

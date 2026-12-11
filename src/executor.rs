//! Turning a `SandwichPlan` into action.
//!
//! Two modes, chosen by `Config::execute`:
//!
//!   * **dry-run (default)** – we only log what we *would* do. Nothing is signed
//!     or broadcast. This is where you should live while learning.
//!
//!   * **testnet execution** – we actually broadcast the front-run and back-run.
//!
//! IMPORTANT / HONEST CAVEAT: this executor sends the two legs as *ordinary,
//! sequential* transactions (front-run at a bumped gas price, back-run after).
//! That is NOT how a competitive mainnet sandwich works — real ones submit an
//! atomic Flashbots *bundle* so the two legs can't be separated or reordered by
//! other searchers. On a public testnet there's little competition, so the
//! sequential approach is fine for *learning*, but it can lose money if the
//! back-run fails after the front-run lands. Never point this at mainnet.

use std::time::{SystemTime, UNIX_EPOCH};

use alloy::primitives::{Address, U256};
use alloy::providers::DynProvider;
use eyre::Result;
use tracing::{info, warn};

use crate::abi::{IERC20, IUniswapV2Router};
use crate::config::Config;
use crate::decoder::VictimSwap;
use crate::strategy::SandwichPlan;

/// Human-readable ETH string for a wei amount (approximate, for logging only).
fn eth_str(wei: U256) -> String {
    let whole = wei / U256::from(10u64).pow(U256::from(18u64));
    let frac = (wei % U256::from(10u64).pow(U256::from(18u64)))
        / U256::from(10u64).pow(U256::from(14u64)); // 4 decimal places
    format!("{whole}.{:04}", frac.to::<u64>())
}

fn deadline(secs_ahead: u64) -> U256 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    U256::from(now + secs_ahead)
}

/// Act on a profitable plan.
pub async fn execute(
    provider: &DynProvider,
    cfg: &Config,
    bot: Option<Address>,
    victim: &VictimSwap,
    plan: &SandwichPlan,
) -> Result<()> {
    let net_note = format!(
        "front-run {} WETH -> buy {} token -> back-run for {} WETH (gross +{} WETH)",
        eth_str(plan.front_run_weth_in),
        plan.bot_tokens_bought,
        eth_str(plan.back_run_weth_out),
        eth_str(plan.gross_profit_wei),
    );

    if !cfg.execute {
        info!(target: "executor", "DRY-RUN — would sandwich: {net_note}");
        return Ok(());
    }

    let bot = match bot {
        Some(b) => b,
        None => {
            warn!(target: "executor", "EXECUTE set but no bot address; skipping");
            return Ok(());
        }
    };

    warn!(target: "executor", "EXECUTING on-chain (testnet): {net_note}");

    let router = IUniswapV2Router::new(cfg.router, provider.clone());

    // Out-bid the victim on the front-run so it lands first.
    let bump = cfg.gas_bump_gwei.saturating_mul(1_000_000_000);
    let front_gas_price = victim.victim_gas_price.saturating_add(bump);

    // --- Leg 1: front-run buy (WETH -> token) --------------------------------
    let buy_path = vec![cfg.weth, victim.token];
    let front_receipt = router
        .swapExactETHForTokens(
            U256::ZERO, // amountOutMin=0: we accept any output on our own buy
            buy_path,
            bot,
            deadline(60),
        )
        .value(plan.front_run_weth_in)
        .gas_price(front_gas_price)
        .send()
        .await?
        .get_receipt()
        .await?;
    info!(target: "executor", "front-run mined in block {:?}", front_receipt.block_number);

    // --- Approve the router to spend the bought tokens (needed to sell) -------
    let token = IERC20::new(victim.token, provider.clone());
    token
        .approve(cfg.router, U256::MAX)
        .send()
        .await?
        .get_receipt()
        .await?;

    // --- Leg 2: back-run sell (token -> WETH) --------------------------------
    // Sell the exact balance we actually received (re-read to avoid dust drift).
    let bal = token.balanceOf(bot).call().await?;
    let sell_amount = if bal < plan.bot_tokens_bought { bal } else { plan.bot_tokens_bought };
    let sell_path = vec![victim.token, cfg.weth];
    let back_receipt = router
        .swapExactTokensForETH(
            sell_amount,
            U256::ZERO, // amountOutMin=0 for the teaching bot; set a floor in production
            sell_path,
            bot,
            deadline(60),
        )
        .send()
        .await?
        .get_receipt()
        .await?;
    info!(target: "executor", "back-run mined in block {:?}", back_receipt.block_number);

    Ok(())
}

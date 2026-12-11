//! Turn a raw pending transaction into a structured "victim buy" — or nothing.
//!
//! We only care about transactions that (a) call our configured Uniswap V2
//! router and (b) are buying some token using WETH. Those are the swaps a
//! WETH-funded bot can sandwich.

use alloy::consensus::Transaction as _; // brings `.to()`, `.input()`, `.value()` into scope
use alloy::primitives::{Address, U256};
use alloy::rpc::types::Transaction;
use alloy::sol_types::SolCall;

use crate::abi::IUniswapV2Router as R;
use crate::config::Config;

/// A decoded, sandwichable swap: someone spending `weth_in` to buy `token`,
/// willing to accept as little as `min_out` of it.
#[derive(Clone, Debug)]
pub struct VictimSwap {
    /// WETH the victim is spending.
    pub weth_in: U256,
    /// Victim's slippage floor (`amountOutMin`).
    pub min_out: U256,
    /// The token the victim is buying (last hop of the path).
    pub token: Address,
    /// Full swap path.
    pub path: Vec<Address>,
    /// Effective gas price the victim paid (wei/gas), used to out-bid them.
    pub victim_gas_price: u128,
}

/// Attempt to decode `tx` into a `VictimSwap`. Returns `None` unless the tx is a
/// WETH -> token buy through the configured router for an allowlisted token.
pub fn decode_victim(tx: &Transaction, cfg: &Config) -> Option<VictimSwap> {
    // Must be aimed at our router.
    if tx.to() != Some(cfg.router) {
        return None;
    }

    let input = tx.input();
    // Effective gas price: legacy `gas_price`, else the EIP-1559 max fee.
    let victim_gas_price = tx.gas_price().or_else(|| Some(tx.max_fee_per_gas())).unwrap_or(0);

    // Case 1: swapExactETHForTokens — ETH in via msg.value.
    if let Ok(c) = R::swapExactETHForTokensCall::abi_decode(input) {
        return build(cfg, tx.value(), c.amountOutMin, c.path, victim_gas_price);
    }

    // Case 2: swapExactTokensForTokens — WETH in via the amountIn argument.
    if let Ok(c) = R::swapExactTokensForTokensCall::abi_decode(input) {
        // Only sandwichable (by a WETH-funded bot) when the input token is WETH.
        if c.path.first() == Some(&cfg.weth) {
            return build(cfg, c.amountIn, c.amountOutMin, c.path, victim_gas_price);
        }
    }

    // Everything else (sells, exotic paths, etc.) is ignored in this teaching bot.
    None
}

fn build(
    cfg: &Config,
    weth_in: U256,
    min_out: U256,
    path: Vec<Address>,
    victim_gas_price: u128,
) -> Option<VictimSwap> {
    // Sanity: path must start at WETH and have a destination token.
    let first = path.first()?;
    let token = *path.last()?;
    if first != &cfg.weth || &token == &cfg.weth || weth_in.is_zero() {
        return None;
    }
    if !cfg.is_target(&token) {
        return None;
    }
    Some(VictimSwap { weth_in, min_out, token, path, victim_gas_price })
}

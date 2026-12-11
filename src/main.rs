//! mev-sandwich-bot — an educational, testnet-only Uniswap V2 sandwich bot.
//!
//! Pipeline (see the README for the full explanation):
//!
//!   mempool  ->  decode victim buy  ->  read pool reserves
//!            ->  optimise sandwich   ->  check net profit  ->  dry-run / execute
//!
//! Runs in DRY-RUN by default: it detects and simulates opportunities but never
//! signs or sends a transaction unless you explicitly set EXECUTE=true (and
//! provide a throwaway testnet key). Please read the README before doing that.

mod abi;
mod config;
mod decoder;
mod executor;
mod pool;
mod strategy;

use std::sync::Arc;

use alloy::network::EthereumWallet;
use alloy::primitives::{Address, U256};
use alloy::providers::{DynProvider, Provider, ProviderBuilder, WsConnect};
use alloy::signers::local::PrivateKeySigner;
use eyre::Result;
use futures_util::StreamExt;
use tracing::{error, info, warn};

use crate::config::Config;

/// Rough gas budget for the two sandwich legs (front-run + back-run + approve).
/// Used only to sanity-check net profitability before acting.
const SANDWICH_GAS_UNITS: u128 = 300_000;

#[tokio::main]
async fn main() -> Result<()> {
    // Structured logging; level from RUST_LOG (default info).
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cfg = Arc::new(Config::from_env()?);

    // Derive the bot's address from the key (if any) so we can set swap `to`.
    let bot_address: Option<Address> = match &cfg.private_key {
        Some(pk) => {
            let signer: PrivateKeySigner = pk.parse()?;
            Some(signer.address())
        }
        None => None,
    };

    // Build the provider. If a key is present we attach a wallet so the same
    // provider can also sign/broadcast; otherwise it's read-only.
    let ws = WsConnect::new(cfg.ws_rpc_url.clone());
    let provider: DynProvider = match &cfg.private_key {
        Some(pk) => {
            let signer: PrivateKeySigner = pk.parse()?;
            let wallet = EthereumWallet::from(signer);
            ProviderBuilder::new().wallet(wallet).connect_ws(ws).await?.erased()
        }
        None => ProviderBuilder::new().connect_ws(ws).await?.erased(),
    };

    let chain_id = provider.get_chain_id().await?;
    banner(&cfg, chain_id, bot_address);

    // Subscribe to pending transaction hashes in the mempool.
    let sub = provider.subscribe_pending_transactions().await?;
    let mut stream = sub.into_stream();
    info!("listening to the mempool…");

    while let Some(tx_hash) = stream.next().await {
        // Handle each candidate concurrently so a slow RPC call doesn't stall
        // the whole mempool stream.
        let provider = provider.clone();
        let cfg = cfg.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_pending(&provider, &cfg, bot_address, tx_hash).await {
                // Most errors here are benign (dropped tx, decode miss); debug-log.
                tracing::debug!("skip {tx_hash}: {e}");
            }
        });
    }

    Ok(())
}

/// Full processing of a single pending transaction hash.
async fn handle_pending(
    provider: &DynProvider,
    cfg: &Config,
    bot: Option<Address>,
    tx_hash: alloy::primitives::TxHash,
) -> Result<()> {
    // Fetch the full transaction. It may already be gone; that's fine.
    let Some(tx) = provider.get_transaction_by_hash(tx_hash).await? else {
        return Ok(());
    };

    // Is it a WETH -> token buy through our router?
    let Some(victim) = decoder::decode_victim(&tx, cfg) else {
        return Ok(());
    };

    info!(
        "victim buy: {} WETH -> token {} (minOut {})",
        victim.weth_in, victim.token, victim.min_out
    );

    // Read the current pool reserves.
    let Some(reserves) =
        pool::fetch_reserves(provider, cfg.factory, cfg.weth, victim.token).await?
    else {
        warn!("no WETH/{} pair found; skipping", victim.token);
        return Ok(());
    };

    // Optimise the sandwich.
    let plan = strategy::plan_sandwich(reserves, victim.weth_in, victim.min_out);
    if !plan.profitable {
        info!("no profitable sandwich for this victim");
        return Ok(());
    }

    // Net profit = gross - estimated gas cost of our two legs.
    let gas_price = provider.get_gas_price().await?;
    let gas_cost = U256::from(gas_price) * U256::from(SANDWICH_GAS_UNITS);
    let net = plan.gross_profit_wei.saturating_sub(gas_cost);

    info!(
        "candidate: gross {} wei, est. gas {} wei, net {} wei (threshold {} wei)",
        plan.gross_profit_wei, gas_cost, net, cfg.min_profit_wei
    );

    if net < cfg.min_profit_wei {
        info!("net profit below threshold; skipping");
        return Ok(());
    }

    // Act (dry-run or real testnet execution).
    if let Err(e) = executor::execute(provider, cfg, bot, &victim, &plan).await {
        error!("execution failed: {e}");
    }
    Ok(())
}

fn banner(cfg: &Config, chain_id: u64, bot: Option<Address>) {
    info!("──────────────────────────────────────────────");
    info!(" mev-sandwich-bot (educational / testnet only)");
    info!("──────────────────────────────────────────────");
    info!(" chain id      : {chain_id}");
    info!(" router        : {}", cfg.router);
    info!(" factory       : {}", cfg.factory);
    info!(" weth          : {}", cfg.weth);
    info!(" bot address   : {}", bot.map(|a| a.to_string()).unwrap_or_else(|| "(detect-only)".into()));
    info!(" mode          : {}", if cfg.execute { "EXECUTE (sends txs!)" } else { "DRY-RUN (safe)" });
    info!(" min net profit: {} wei", cfg.min_profit_wei);
    if cfg.execute {
        warn!(" EXECUTE=true — this will broadcast real transactions on chain {chain_id}!");
    }
    info!("──────────────────────────────────────────────");
}

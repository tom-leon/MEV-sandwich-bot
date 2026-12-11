//! Runtime configuration, loaded from environment variables (and a `.env`
//! file if present). See `.env.example` for documentation of every field.

use alloy::primitives::{Address, U256};
use eyre::{eyre, Result, WrapErr};

/// All configuration the bot needs to run.
#[derive(Clone, Debug)]
pub struct Config {
    /// WebSocket RPC endpoint (`wss://...`).
    pub ws_rpc_url: String,
    /// Uniswap V2 router address.
    pub router: Address,
    /// Uniswap V2 factory address.
    pub factory: Address,
    /// Wrapped native token (WETH) address.
    pub weth: Address,
    /// Optional allowlist of token addresses to target. Empty = target all.
    pub target_tokens: Vec<Address>,
    /// Optional bot private key (0x-prefixed). `None` = detect-only mode.
    pub private_key: Option<String>,
    /// Master safety switch. When false, the bot never signs or sends a tx.
    pub execute: bool,
    /// Minimum simulated net profit, in wei, to consider an opportunity real.
    pub min_profit_wei: U256,
    /// Extra gas price (gwei) added to the victim's gas price for the front-run.
    pub gas_bump_gwei: u128,
}

impl Config {
    /// Load configuration from the process environment.
    pub fn from_env() -> Result<Self> {
        // Best-effort load of a local .env file; ignore if absent.
        let _ = dotenvy::dotenv();

        let ws_rpc_url = req("WS_RPC_URL")?;

        let router = parse_addr("ROUTER_ADDRESS")?;
        let factory = parse_addr("FACTORY_ADDRESS")?;
        let weth = parse_addr("WETH_ADDRESS")?;

        let target_tokens = std::env::var("TARGET_TOKENS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<Address>().wrap_err_with(|| format!("bad TARGET_TOKENS entry: {s}")))
            .collect::<Result<Vec<_>>>()?;

        let private_key = std::env::var("PRIVATE_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty());

        let execute = std::env::var("EXECUTE")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false);

        let min_profit_wei: U256 = std::env::var("MIN_PROFIT_WEI")
            .unwrap_or_else(|_| "0".into())
            .parse()
            .wrap_err("MIN_PROFIT_WEI must be an integer number of wei")?;

        let gas_bump_gwei: u128 = std::env::var("GAS_BUMP_GWEI")
            .unwrap_or_else(|_| "2".into())
            .parse()
            .wrap_err("GAS_BUMP_GWEI must be an integer")?;

        // Refuse to execute without a key: fail loudly rather than silently.
        if execute && private_key.is_none() {
            return Err(eyre!(
                "EXECUTE=true but PRIVATE_KEY is empty. Provide a THROWAWAY testnet key or set EXECUTE=false."
            ));
        }

        Ok(Self {
            ws_rpc_url,
            router,
            factory,
            weth,
            target_tokens,
            private_key,
            execute,
            min_profit_wei,
            gas_bump_gwei,
        })
    }

    /// True when a token is an eligible sandwich target.
    pub fn is_target(&self, token: &Address) -> bool {
        self.target_tokens.is_empty() || self.target_tokens.contains(token)
    }
}

fn req(key: &str) -> Result<String> {
    std::env::var(key).wrap_err_with(|| format!("missing required env var {key}"))
}

fn parse_addr(key: &str) -> Result<Address> {
    req(key)?
        .parse::<Address>()
        .wrap_err_with(|| format!("{key} is not a valid address"))
}

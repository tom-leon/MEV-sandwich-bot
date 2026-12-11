//! Reading live pool state (the pair address and its reserves) from chain.

use alloy::primitives::{Address, U256};
use alloy::providers::DynProvider;
use eyre::Result;

use crate::abi::{IUniswapV2Factory, IUniswapV2Pair};
use crate::strategy::PoolReserves;

/// Look up the WETH/token pair and return its reserves oriented as
/// (WETH side, token side). Returns `Ok(None)` if the pair does not exist.
pub async fn fetch_reserves(
    provider: &DynProvider,
    factory: Address,
    weth: Address,
    token: Address,
) -> Result<Option<PoolReserves>> {
    // 1. Resolve the pair address from the factory.
    let factory = IUniswapV2Factory::new(factory, provider.clone());
    let pair_addr = factory.getPair(weth, token).call().await?;
    if pair_addr == Address::ZERO {
        return Ok(None);
    }

    // 2. Read reserves and token ordering from the pair.
    let pair = IUniswapV2Pair::new(pair_addr, provider.clone());
    let reserves = pair.getReserves().call().await?;
    let token0 = pair.token0().call().await?;

    // 3. Orient reserves so that `reserve_weth` really is the WETH side.
    let (reserve_weth, reserve_token): (U256, U256) = if token0 == weth {
        (reserves.reserve0, reserves.reserve1)
    } else {
        (reserves.reserve1, reserves.reserve0)
    };

    Ok(Some(PoolReserves { reserve_weth, reserve_token }))
}

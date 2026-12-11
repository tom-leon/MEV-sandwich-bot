//! Solidity bindings, generated at compile time by alloy's `sol!` macro.
//!
//! We only declare the fragments of each interface we actually use. The macro
//! turns each `function ...` into:
//!   * a `<name>Call` struct with the decoded arguments, and
//!   * `abi_decode` / `abi_encode` helpers (via the `SolCall` trait),
//! and turns `getReserves` etc. into callable contract methods.

use alloy::sol;

// --- Uniswap V2 Router (the subset of swap functions we decode/build) -------
sol! {
    #[allow(missing_docs)]
    #[sol(rpc)]
    interface IUniswapV2Router {
        function swapExactTokensForTokens(
            uint256 amountIn,
            uint256 amountOutMin,
            address[] path,
            address to,
            uint256 deadline
        ) external returns (uint256[] amounts);

        function swapExactETHForTokens(
            uint256 amountOutMin,
            address[] path,
            address to,
            uint256 deadline
        ) external payable returns (uint256[] amounts);

        function swapExactTokensForETH(
            uint256 amountIn,
            uint256 amountOutMin,
            address[] path,
            address to,
            uint256 deadline
        ) external returns (uint256[] amounts);
    }
}

// --- Uniswap V2 Factory ------------------------------------------------------
sol! {
    #[allow(missing_docs)]
    #[sol(rpc)]
    interface IUniswapV2Factory {
        function getPair(address tokenA, address tokenB) external view returns (address pair);
    }
}

// --- Uniswap V2 Pair ---------------------------------------------------------
sol! {
    #[allow(missing_docs)]
    #[sol(rpc)]
    interface IUniswapV2Pair {
        // NOTE: on-chain these are uint112/uint32, but ABI encodes every uint in
        // a 32-byte word, so decoding them as uint256 is correct and hands us
        // ready-to-use `U256` values (no width juggling).
        function getReserves() external view returns (uint256 reserve0, uint256 reserve1, uint256 blockTimestampLast);
        function token0() external view returns (address);
        function token1() external view returns (address);
    }
}

// --- ERC20 (just what the back-run needs) -----------------------------------
sol! {
    #[allow(missing_docs)]
    #[sol(rpc)]
    interface IERC20 {
        function approve(address spender, uint256 amount) external returns (bool);
        function balanceOf(address owner) external view returns (uint256);
    }
}

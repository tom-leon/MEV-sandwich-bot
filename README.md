# mev-sandwich-bot

An **educational, testnet-only** MEV sandwich bot for Uniswap V2, written in Rust with [alloy](https://alloy.rs). It exists to teach the mechanics of MEV — mempool listening, transaction decoding, AMM math, and profit simulation — not to run on mainnet.

It runs in **dry-run mode by default**: it watches the mempool, finds sandwichable swaps, computes the optimal attack size, and logs what it *would* do. It never signs or broadcasts a transaction unless you explicitly opt in.

> ⚠️ **Read [Safety & ethics](#safety--ethics) before you touch `EXECUTE=true`.** Sandwiching extracts value from ordinary users. This project is for understanding how it works (and how to defend against it), on a testnet, with throwaway funds.

---

## What is a sandwich attack?

A decentralized exchange like Uniswap V2 prices trades with the **constant-product formula** `x · y = k`. Every buy moves the price up; every sell moves it down. When you submit a swap you also set `amountOutMin` — a slippage floor. If you'd receive less than that, the trade reverts.

Pending transactions sit in a public **mempool** before they're mined, so anyone can see a large pending buy. A sandwich exploits this in three steps:

1. **Front-run** — the bot buys the token *first*, pushing the price up.
2. **Victim** — the victim's buy executes at the now-worse price (still above their `amountOutMin`, or the whole thing reverts).
3. **Back-run** — the bot immediately sells what it bought, at the price the victim just pushed even higher, pocketing the difference.

The bot's only real decision is **how much to spend on the front-run** (`f`): too little and there's no profit; too much and the victim's trade reverts, cancelling everything. This bot searches for the profit-maximizing `f`.

---

## Architecture

```
                 ┌─────────────┐
   mempool  ───► │  main.rs    │  subscribes to pending tx hashes
                 └──────┬──────┘
                        │ full tx
                 ┌──────▼──────┐
                 │ decoder.rs  │  is this a WETH→token buy on our router?
                 └──────┬──────┘
                        │ VictimSwap { weth_in, min_out, token }
                 ┌──────▼──────┐
                 │  pool.rs    │  read live reserves (factory → pair → getReserves)
                 └──────┬──────┘
                        │ PoolReserves
                 ┌──────▼──────┐
                 │ strategy.rs │  optimise front-run size, simulate profit
                 └──────┬──────┘
                        │ SandwichPlan { front_run_in, gross_profit, … }
                 ┌──────▼──────┐
                 │ executor.rs │  DRY-RUN log  ─or─  testnet broadcast
                 └─────────────┘
```

| File | Responsibility |
|------|----------------|
| `src/main.rs` | Wiring: provider, mempool subscription, per-tx pipeline, profit gate. |
| `src/config.rs` | Load & validate config from env / `.env`. |
| `src/abi.rs` | `sol!` bindings for the router, factory, pair, and ERC-20. |
| `src/decoder.rs` | Decode a pending tx into a `VictimSwap` (or ignore it). |
| `src/pool.rs` | Fetch and orient the pool's reserves. |
| `src/strategy.rs` | The AMM math + the sandwich optimiser (**heavily commented; has unit tests**). |
| `src/executor.rs` | Dry-run logging or sequential testnet execution. |

The interesting part is `strategy.rs` — start there.

---

## The math (in `strategy.rs`)

Uniswap V2's output for an input `dx` against reserves `(x, y)`, with the 0.3% fee:

```
dy = (dx · 997 · y) / (x · 1000 + dx · 997)
```

The optimiser:

1. **Bounds the search.** Because the victim's output *decreases* as the front-run grows, a binary search finds `f_max`, the largest front-run that still keeps the victim above their `amountOutMin` (beyond it, the victim reverts and there's no sandwich).
2. **Maximizes profit.** Gross profit is unimodal in `f` over `[0, f_max]`, so a ternary search finds the optimum without brute force.
3. **Simulates** the full front → victim → back sequence at that `f` and reports gross profit.

`main.rs` then subtracts an estimated gas cost and only proceeds if net profit clears `MIN_PROFIT_WEI`.

---

## Prerequisites

- **Rust** (stable, 1.85+): install via <https://rustup.rs>.
- A **WebSocket** testnet RPC URL (`wss://…`) — pending-tx subscriptions need WebSockets. Free tiers at Alchemy or Infura work; a local node is even better.
- For execution only: a **throwaway** wallet with **testnet** ETH (e.g. from a Sepolia faucet).

---

## Setup

```bash
cd mev-sandwich-bot
cp .env.example .env
# edit .env — at minimum set WS_RPC_URL and the router/factory/WETH addresses
```

Build and test:

```bash
cargo build
cargo test        # runs the strategy unit tests — start here to confirm the math
```

Run (dry-run — safe, the default):

```bash
cargo run --release
```

You'll see a startup banner, then a live log of victim buys, plans, and simulated profits. Nothing is broadcast.

---

## Configuration

All configuration is via environment variables (see `.env.example` for the annotated list). The key ones:

- `WS_RPC_URL` — `wss://` testnet endpoint.
- `ROUTER_ADDRESS`, `FACTORY_ADDRESS`, `WETH_ADDRESS` — the Uniswap V2 (or fork) contracts on your network.
- `TARGET_TOKENS` — optional allowlist of token addresses to watch.
- `EXECUTE` — `false` (default) = dry-run; `true` = broadcast (testnet only).
- `PRIVATE_KEY` — throwaway testnet key; required only when `EXECUTE=true`.
- `MIN_PROFIT_WEI`, `GAS_BUMP_GWEI` — profit floor and front-run gas premium.

### A note on Sepolia

The addresses in `.env.example` are the **canonical Ethereum-mainnet** Uniswap V2 addresses, shown as a reference. Uniswap V2 is **not** deployed at the same addresses on every testnet, and Sepolia's mempool has little to no DEX flow to sandwich. For realistic practice you have two good options:

1. **Fork mainnet locally** with [Anvil](https://book.getfoundry.sh/anvil/) (`anvil --fork-url <mainnet-rpc>`) and replay real swaps against it. This gives you real liquidity with zero real-world impact.
2. **Deploy a Uniswap V2 fork** (router + factory + a test pair) to Sepolia yourself, then generate your own victim swaps to watch the full loop end-to-end.

Update `ROUTER_ADDRESS` / `FACTORY_ADDRESS` / `WETH_ADDRESS` to match whichever you choose.

---

## Enabling execution (testnet)

Only after you've read the code and understand it:

```bash
# .env
EXECUTE=true
PRIVATE_KEY=0x<throwaway-testnet-key>
```

**Honest limitation:** this executor broadcasts the front-run and back-run as *ordinary, sequential* transactions (front-run at a bumped gas price). That is **not** how a competitive mainnet sandwich works. Real ones bundle both legs atomically via [Flashbots](https://docs.flashbots.net/) so no one can slip a transaction between them or reorder them. On a quiet testnet the sequential approach is fine for *learning*, but it can lose money if the back-run fails after the front-run lands. **Never point this at mainnet.**

---

## Ideas for extending it (great learning exercises)

- Add a **Flashbots bundle** submission path so the two legs are atomic.
- Support **Uniswap V3** (concentrated liquidity changes the math entirely).
- Handle **multi-hop** paths instead of only direct WETH↔token pairs.
- Replace the estimated gas cost with a real **`eth_estimateGas` / simulation** (e.g. `debug_traceCall` or a local fork) so profit checks are exact.
- Add **nonce management** and mempool de-duplication for higher throughput.

---

## Safety & ethics

- **This is a learning tool.** Sandwiching is a real cost borne by everyday DEX users — it's why "MEV protection" and private mempools exist. Understanding the attack is also how you learn to defend against it (tight slippage, MEV-protected RPCs, batch auctions).
- **Testnet and forks only.** Use throwaway keys that never hold mainnet value. Never commit a real key.
- **Running this on mainnet is not supported** and is a good way to lose money to more sophisticated searchers, or to harm real users. Don't.
- Nothing here is financial advice.

## License

MIT — for educational use.

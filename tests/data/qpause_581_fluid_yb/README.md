# Записи решения 581, этап 2 (Р2-1) — Fluid DEX Lite и YieldBasis VirtualPool (Ethereum)

Только чтение, скрипт — `rec_fluid_yb.py` (rpc.py — из ../qpause_581_llamma; аргументы: блок, адрес узла, `fluid`/`yb`).
sha256 — `sha256.txt`. Записано 19.12.2026.

- `fluid_25928919.json.gz` — блок 25 928 919, архивный публичный узел https://eth-mainnet.public.blastapi.io: обе пары
  DexLite (getAllDexes резолвера 0x99b1…d564), readFromStorage ядра 0xbbcb…6e00 слотов keccak(abi.encode(dexId, 2|3|4)),
  timestamp блока, estimateSwapSingle обеих сторон на 9 суммах 10^(decimals−2) … 10^(decimals+6) (ответ узла как есть).
  Почему не текущий блок: с блока ≤ 26 494 988 пары не инициализированы — estimateSwapSingle «Estimation Failed — Wrong
  Error» (ядро: DexNotInitialized), то же в tests/data/first_run_dex_2026-11-26/fluid_dex_lite_ethereum.json.gz (reference);
  живые пары — блок 25 928 919 той же записи (active).
- `yb_26666082.json.gz` — блок 26 666 082, https://ethereum-rpc.publicnode.com: все рынки фабрики 0x370a…00c0 с virtual_pool:
  AMM get_state, fee, is_killed, STABLECOIN, price() оракула, decimals/balances(0,1)/totalSupply пула залога, coins и
  get_dy(i, 1 − i, q) виртуального пула на 9 суммах.
- `yb_crypto_26693112.json.gz` — блок 26 693 112, https://ethereum-rpc.publicnode.com, скрипт `rec_yb_crypto.py`: 8 разных
  cryptopool фабрики — геттеры, которые читает их VIEW (precisions, balances, price_scale, A, gamma, D, future_A_gamma_time,
  last_timestamp, packed_fee_params), MATH/VIEW/POLICY, коды пула, MATH и VIEW, get_dy обеих сторон на 9 суммах.

Тесты — tests/qpause_581_fluid_yb.rs, tests/qpause_581_yb_crypto.rs.

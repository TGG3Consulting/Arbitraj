# Решение 750 — USDT ↔ MARSCOIN ↔ SPCXB на живых пулах BSC

- chainId: 56
- Блок 141981885, хеш `0xd433947cf36ff2ddb797ca00b56df39dc41c1c297c249fcd5a8432af0bd099ff`, время 1798459960 (finalized)
- Узел: https://bsc-rpc.publicnode.com (reth-bsc/v1.0.1-287abd0/linux) — публичный
- universal_router: 0xd9c500dff816a1da21a48a732d3498bf09dc9aeb
- permit2: 0x31c2f6fcff4f8759b3bd5bf0e1084a055615c768
- Кошелёк `0xca24cd4244fc0bcd37f258c4657870f024750fb4`, исполнитель `0xe4d57c2f21b30e2b04e3cfb33e17bdfcefe0abd0` (адреса из хеша, ключа нет), код исполнителя — contracts/out/v7
- Источник: `scripts/record_mids_bsc.py`

Это новое состояние пулов, не блок сорванных сделок 28.12.2026. responses.json — состояние (tests/route_common load); cells.json — сделки: input — данные с минимумом бота (допуск 0,5 %), input_exact — с минимумом = полученному (прошло), above_* — минимум + 1 (откат), quoted — выходы шагов по квотерам на расчётный вход бота (налог пула учтён), swaps — пулы по порядку событий обмена, left — остатки входа, выхода и промежуточной на роутере / исполнителе. pools.json: back — лучший прямой пул «SPCXB — USDT» фабрик PancakeSwap и Uniswap, taxes — налог общего пула V2 по сторонам: один обмен, «квотер − пришло». Монеты продажи переведены кошельку от держателя (хранилище WooFi, пул V3 вне пути) в той же симуляции. Транзакций нет.

# wallet_flush_2026-12-11 — записи живого узла BSC 11.12.2026 для решения 576 (бывш. 517 release-1216)

Источник: эксперимент 11.12.2026 (только чтение, свой узел BSC `Geth/v1.8.2-54afaff4-20261103` — строка `version`):
подписка WS `eth_subscribe logs` Transfer USDT (0x55d3…7955), на каждый выбранный лог — `eth_getTransactionReceipt`,
`eth_blockNumber` в момент готовности квитанции, `eth_call balanceOf` на N, N−1, latest. Полная запись — 1351 событие
за 1804 с (3,7 МБ zstd, не в репозитории); итог: квитанция готова у всех 1351 с первого запроса, голова узла в этот
момент = N у всех 1351, ошибок `eth_call` на N — 0, расхождений balanceOf(N)−balanceOf(N−1) с логами — 0.

Здесь — строки первых трёх событий как есть (ev 1–3, блоки 138786857, 138786860, 138786863), без правок:

| k / tag | Что |
|---|---|
| `version` | ответ `web3_clientVersion` |
| `log` | лог из подписки WS: block, tx, from, to, value, logIndex, removed, t_recv_ms |
| `rpc` / `receipt` | ответ `eth_getTransactionReceipt` (поле resp обрезано записью до 300 символов; blockHash в нём есть) |
| `rpc` / `bn_at_ready` | `eth_blockNumber` сразу после готовности квитанции |
| `rpc` / `bn_after` | `eth_blockNumber` после чтений balanceOf |
| `rpc` / `balN#1` (ev 1) | `eth_call balanceOf` на N — адрес токена в params[0] |

Кто читает: `src/venues/bsc_dex/wallet/events_ready_tests.rs`.

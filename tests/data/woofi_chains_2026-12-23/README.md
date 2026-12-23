# WooFi шагом WOO исполнителя — BSC, Arbitrum, Base (23.12.2026, решение 596, R-E)

Снято `scripts/record_woo_chain.py` с публичных узлов (bsc-rpc.publicnode.com, arb1.arbitrum.io, base-rpc.publicnode.com),
только чтение: `eth_call`, `eth_getStorageAt`, `eth_getCode`, `eth_simulateV1`; каждый файл — один блок (`selector`).

| Файл | Сеть | Исполнитель | Обменов |
| --- | --- | --- | --- |
| `bsc_v5.json`, `bsc_v6.json` | 56 | v5, v6 | 8 + 8 |
| `arbitrum_v5.json`, `arbitrum_v6.json` | 42161 | v5, v6 | 8 + 8 |
| `base_v6.json` | 8453 | v6 | 4 (у второго токена слот баланса не найден) |

Base v5 — `tests/data/first_run_dex_2026-11-26/woofi_base.json`. Ethereum: по адресу WooPPV2 кода нет — записи нет.
Код исполнителя (`contracts/out/`, SHA-256 — в файле) и баланс отправителя — подмена состояния; пул, оракул и токены —
из сети. `*.raw.json.gz` — все запросы и ответы узла по порядку (код исполнителя заменён его SHA-256). Суммы — `SHA256SUMS`.
Справочники адресов — learn.woo.org, страницы bnb-smart-chain, arbitrum-one, base (WooPPV2.2, IntegrationHelper).

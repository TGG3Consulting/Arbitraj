# WooFi шагом WOO исполнителя — BSC, Arbitrum, Base (23.12.2026, решение 596, R-E)

Снято `scripts/record_woo_chain.py` с публичных узлов (bsc-rpc.publicnode.com, arbitrum-one-rpc.publicnode.com, base-rpc.publicnode.com),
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

`bsc_reads.json` — чтения пары WBNB / USDT перед сделкой (`pools/load_woo.rs`) по одному запросу с ответами, один блок;
`scripts/record_woo_reads.py`, каждый ответ сразу сверен со вторым узлом (bsc-dataseed.bnbchain.org) — равны.

## Arbitrum: два узла

Узлы хранят состояние Arbitrum недолго, поэтому запись снята на свежем блоке и сразу повторена на втором публичном узле:
первый — arbitrum-one-rpc.publicnode.com, второй — arb1.arbitrum.io (`scripts/repeat_record.py`;
`*.repeat.json`). Подтверждено одним вторым узлом; третьим — нет. Сверены все запросы по хешу блока: у eth_simulateV1 — родительский блок и status, returnData, gasUsed каждого вызова, у прочих —
ответ целиком. Сами ответы — `*.raw.json.gz`.

| Файл | Блок, хеш | Запросов | SHA-256 ответов первого узла | SHA-256 ответов второго узла |
| --- | --- | --- | --- | --- |
| `arbitrum_v5.json` | 536004414, `0x03bfd651e79950233712a6b0e1fdec4c3a365015b2b50889c8b0c986c27ddd92` | 49, равны 49 | `385e2f750f666b3d3ae2eb321339f94ba02ba9f22be64df010b7d2d2b9dd94f4` | `385e2f750f666b3d3ae2eb321339f94ba02ba9f22be64df010b7d2d2b9dd94f4` |
| `arbitrum_v6.json` | 536004558, `0x0cb52fe0a5b7efc234af95d3b36fb2a6f266aa199415c6c5a19858a47cf6377b` | 49, равны 49 | `0cff4c2d62e7d77834b39c2610aa74b69522a0311e9ce49945223db45c01a2a1` | `0cff4c2d62e7d77834b39c2610aa74b69522a0311e9ce49945223db45c01a2a1` |

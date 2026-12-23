# WooFi шагом WOO исполнителя — BSC, Arbitrum, Base (23.12.2026, решение 596, R-E)

Снято `scripts/record_woo_chain.py` с публичных узлов (bsc-rpc.publicnode.com, arbitrum-one-rpc.publicnode.com, base-rpc.publicnode.com),
только чтение: `eth_call`, `eth_getStorageAt`, `eth_getCode`, `eth_simulateV1`; каждый файл — один блок (`selector`).

| Файл | Сеть | Исполнитель | Обменов |
| --- | --- | --- | --- |
| `bsc_v5.json`, `bsc_v6.json` | 56 | v5, v6 | 8 + 8 |
| `arbitrum_v5.json`, `arbitrum_v6.json` | 42161 | v5, v6 | 8 + 8 |
| `base_v6.json` | 8453 | v6 | 4 (у второго токена слот баланса не найден) |
| `bsc_v7.json`, `base_v7.json`, `arbitrum_v7.json` | 56, 8453, 42161 | v7 (`contracts/out/v7`: фронт, движок, модуль) | 8, 4, 8 |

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

## Исполнитель v7: два узла

Код — `contracts/out/v7` из claude/release-1223 (2b745f275); движок и модуль подставлены на свои адреса, их адреса — в слотах 2 и 3
фронта. SHA-256 кода (как в `contracts/out/v7/ArbExecutor.sha256` и в каждом файле, поле `runtime`):

- `contracts/out/v7/ArbExecutor.bin-runtime` — `59938705274380aac13a5e7207be8091b81ab3c9c27efb8bddab6828a245a25c`
- `contracts/out/v7/ArbExecutorV6Engine.bin-runtime` — `7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5`
- `contracts/out/v7/ArbExecutorV7Native.bin-runtime` — `64147c4e4785f1bc5727ddac404db30b32c0fd8880580152b6a6425adc182b68`

Каждая запись сразу повторена на втором публичном узле, сверены все запросы по хешу блока; третьим узлом — нет.

| Файл | Блок, хеш | Узлы | Запросов | SHA-256 ответов первого узла | SHA-256 ответов второго узла |
| --- | --- | --- | --- | --- | --- |
| `bsc_v7.json` | 141092119, `0x14a0b6619d4d8dd28f07278d2cdaf87bb9fbe12814be847ac9b9c2e090fcf0f1` | bsc-rpc.publicnode.com, bsc-dataseed.bnbchain.org | 51, равны 51 | `4ddb455cc6507a4839ebb4d1fb8bbaf62f16737b83d840328f0e5ca515868332` | `4ddb455cc6507a4839ebb4d1fb8bbaf62f16737b83d840328f0e5ca515868332` |
| `base_v7.json` | 74344424, `0x13ded0809c2cfdeb727b2ea82a97da21f357f3ccca16c7a9b6bf271a2f1af5e4` | base-rpc.publicnode.com, mainnet.base.org | 31, равны 31 | `0ad366f6c1a4388769ec34f6efaae1f860b6b9a792cfb4fb49da480c9d4a7c84` | `0ad366f6c1a4388769ec34f6efaae1f860b6b9a792cfb4fb49da480c9d4a7c84` |
| `arbitrum_v7.json` | 536085002, `0xc259f96ece7e04e9766fa44453683592a45659cdca8a53754a133e595f7675be` | arbitrum-one-rpc.publicnode.com, arb1.arbitrum.io | 50, равны 50 | `c2d032532e0c89d577005b13b1a21d901b28b79999d33b2e8aeb4a7a3cf0c6f2` | `c2d032532e0c89d577005b13b1a21d901b28b79999d33b2e8aeb4a7a3cf0c6f2` |

Запись открывает только шаг WOO и только там, где v7 уже принят записью приёмки (`executor_v7_bsc_live_2026-12-23`): сейчас
BSC. Base и Arbitrum вшиты и откроются вместе с приёмкой v7 в этих сетях (`exec/executor/woo_proof.rs`).

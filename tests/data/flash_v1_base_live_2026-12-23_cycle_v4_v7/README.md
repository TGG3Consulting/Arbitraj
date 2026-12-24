# Заёмщик FlashCycle с исполнителем v7 · base · cycle_v4_v7

- chainId: 8453
- Блок 74306650, хеш `0x93c7e25ce29c884ce646816b8d3e1060bd47cce0b1899a7ad08ac064fd7354b9`
- Узел записи: https://base-rpc.publicnode.com; повтор: https://mainnet.base.org — равны 15 из 15 проб (replay.json)
- База `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x88a43bbdf9d098eec7bceda4e2494615dfd9bb9c:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:0x4200000000000000000000000000000000000006:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `19:0x498581ff718922c3f8e6a244956af099b2652b2b:0x4200000000000000000000000000000000000006:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:10000:v4key=0x0000000000000000000000000000000000000000,0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913,500,10,0x0000000000000000000000000000000000000000`
- Покрытие: 20000000 + комиссия, от `0x4e65fe4dba92790696d040ac24aa414708f5c0ab`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0xA238Dd80C259a72e81d7e4664a9801593F98d1c5 | прошёл | -6111671 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -5611671 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | -5611671 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x498581ff718922c3f8e6a244956af099b2652b2b | execution reverted AlreadyUnlocked() | — | — | execution reverted | execution reverted |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | -5611671 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `7471153bd07551838958826b38157e98148dceee6d88d5e96c4cc2a81f4ea08b`
- sha256 lenders.json: `1cf6c253ba2dd2bcabccb0a5ab4192ecd7e244917678bb7df299e367a21bd3f8`
- sha256 raw_rpc.json.gz: `4dbcce3026b3803bc93404f5991b6a7983579d37886145caf8c2c0ece7b3a32b`
- sha256 replay.json: `c61b05aff749ca575b8ee400eef0ac035e2217f2a76363cac5b3fdd9edc22f09`

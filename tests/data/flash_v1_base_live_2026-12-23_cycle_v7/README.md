# Заёмщик FlashCycle с исполнителем v7 · base · cycle_v7

- chainId: 8453
- Блок 74306595, хеш `0x62483399a61c6ca0d5c906ac67cb1b0fa3ac2e859232b453634a436f9c236075`
- Узел записи: https://base-rpc.publicnode.com; повтор: https://mainnet.base.org — равны 15 из 15 проб (replay.json)
- База `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x88a43bbdf9d098eec7bceda4e2494615dfd9bb9c:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:0x4200000000000000000000000000000000000006:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0xd0b53d9277642d899df5c87a3966a349a798f224:0x4200000000000000000000000000000000000006:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:10000:0x`
- Покрытие: 20000000 + комиссия, от `0x4e65fe4dba92790696d040ac24aa414708f5c0ab`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0xA238Dd80C259a72e81d7e4664a9801593F98d1c5 | прошёл | -4976636 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -4476636 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | -4476636 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x498581ff718922c3f8e6a244956af099b2652b2b | прошёл | -4476636 | — | execution reverted: repay | execution reverted: profit |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | -4476636 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `98127efe95661bf337faf52688958e7262f94a61248f5d5adc1f60d49ca6e4a5`
- sha256 lenders.json: `be0de727c51cbb54eac9e703620860af39daa61ab9364ed09eba041b6c4cc3a5`
- sha256 raw_rpc.json.gz: `f524fd405affdb6329f6e8353acbc802ac2b718a7cfa700e8af59799c4f9679b`
- sha256 replay.json: `5d043cf1897142c5b7acccd20c94064e0e04c46ce907eafe4e3c1a3cb8f030f5`

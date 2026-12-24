# Заёмщик FlashCycle с исполнителем v7 · base · cycle_tip_v7

- chainId: 8453
- Блок 74306705, хеш `0x2060a3db1c2acef169c194af4cc5d4ad8779226ff3f534e560bdff3276824af8`
- Узел записи: https://base-rpc.publicnode.com; повтор: https://mainnet.base.org — равны 15 из 15 проб (replay.json)
- База `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x88a43bbdf9d098eec7bceda4e2494615dfd9bb9c:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:0x4200000000000000000000000000000000000006:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0xd0b53d9277642d899df5c87a3966a349a798f224:0x4200000000000000000000000000000000000006:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:10000:0x`
- Покрытие: 20000000 + комиссия, от `0x4e65fe4dba92790696d040ac24aa414708f5c0ab`; чистая прибыль — без покрытия и газа
- Чаевые внутри займа: 1000000000000000 wei на условный `0xa24eb8f26aaf42882d28bc244e7a40b9c8371607`; кошельку подставлен ровно этот баланс натива
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0xA238Dd80C259a72e81d7e4664a9801593F98d1c5 | прошёл | -5019315 | ушли | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -4519315 | ушли | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | -4519315 | ушли | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x498581ff718922c3f8e6a244956af099b2652b2b | прошёл | -4519315 | ушли | execution reverted: repay | execution reverted: profit |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | -4519315 | ушли | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `18486d956c60218188a2d788aa4acdc2d0cfc01d32ba8eee359fee24ce805e01`
- sha256 lenders.json: `9180682adb80c4154934475009e0b23c253b6fc4b7c05a17ee6833aa9f53c803`
- sha256 raw_rpc.json.gz: `a39224beb6c6b8719a85fb2864a51f2a0f217aa6db32db8ad35c6c603ebebd2e`
- sha256 replay.json: `bccd3953804d165147b9e4a9253b63a083681614f978bca3e6b7052d9a1c7998`

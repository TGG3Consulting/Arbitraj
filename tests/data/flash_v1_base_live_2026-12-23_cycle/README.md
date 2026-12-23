# Круг через два пула внутри займа FlashCycle · base

- chainId: 8453
- Блок 74214650, хеш `0x60cf7d66935d2c3476955b1d25615082af537b58ba11ea286ab1c4e06b64bf6b`
- RPC: https://base-rpc.publicnode.com (публичный узел, только чтение)
- База: `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, займ 1000000000; исполнитель v5
- Шаги (kind 0 — пара V2, kind 1 — пул V3 500):
  - `0:0x88a43bbdf9d098eec7bceda4e2494615dfd9bb9c:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:0x4200000000000000000000000000000000000006:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0xd0b53d9277642d899df5c87a3966a349a798f224:0x4200000000000000000000000000000000000006:0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913:10000:0x`
- Покрытие: 10000000 + комиссия, от постороннего держателя `0x4e65fe4dba92790696d040ac24aa414708f5c0ab` (aToken базы Aave V3); подменены только коды заёмщика и исполнителя
- Кошелёк симуляции — условный, не кошелёк владельца

Чистая прибыль = прибыль CycleDone − покрытие, без газа. Все суммы — единицы базы.

| Кредитор | Круг | Покрытие | CycleDone | Чистая | Без покрытия, minProfit > 0 | С покрытием, minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|---|
| aave_v3 0xA238Dd80C259a72e81d7e4664a9801593F98d1c5 | прошёл | 10500000 | 3530840 | -6969160 | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 10000000 | 3530840 | -6469160 | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | 10000000 | 3530840 | -6469160 | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x498581ff718922c3f8e6a244956af099b2652b2b | прошёл | 10000000 | 3530840 | -6469160 | execution reverted: repay | execution reverted: profit |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | 10000000 | 3530840 | -6469160 | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `7c310117dd4362df1d47b65b3fca9a1c0a8bcf1a1e8ce4ee40a081a96ebe558e`
- sha256 lenders.json: `53147a354252571af96ed8e653e9c51f6fbc3892d3c577bc1d297d5fdd178aa8`
- sha256 raw_rpc.json: `cd8cafcf95e4adf98a6a69819db37cba9bbe19ee2c8120a947ee0f594c2f5fd6`

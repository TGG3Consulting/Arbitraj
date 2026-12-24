# Заёмщик FlashCycle с исполнителем v7 · arbitrum · cycle_tip_v7

- chainId: 42161
- Блок 536123438 (номер L2), хеш `0x56e6d5608bcb28a71355a592df8f195fcb8581e893f9f8113508d0e0ef8d05eb`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 15 из 15 проб (replay.json)
- База `0xaf88d065e77c8cC2239327C5EDb3A432268e5831`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0xf64dfe17c8b87f012fcf50fbda1d62bfa148366a:0xaf88d065e77c8cC2239327C5EDb3A432268e5831:0x82aF49447D8a07e3bd95BD0d56f35241523fBab1:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0xc6962004f452be9203591991d15f6b388e09e8d0:0x82aF49447D8a07e3bd95BD0d56f35241523fBab1:0xaf88d065e77c8cC2239327C5EDb3A432268e5831:10000:0x`
- Покрытие: 100000000 + комиссия, от `0x724dc807b04555b71ed48a6896b6f41593b8c637`; чистая прибыль — без покрытия и газа (пара V2 мелкая: около 20 655 USDC)
- Чаевые внутри займа: 1000000000000000 wei на условный `0xa24eb8f26aaf42882d28bc244e7a40b9c8371607`; кошельку подставлен ровно этот баланс натива
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 371057463 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | -46878322 | ушли | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -46378322 | ушли | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | — | нет | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | -46378322 | ушли | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | -46378322 | ушли | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `e4e8dd034e0a4a8611223e5744ce93d3dffb7850223e779cf70fd94ef122814a`
- sha256 lenders.json: `711a8a01461dbc3382286597718002afff64d9babbd60c271b2f0eb6d7e24abe`
- sha256 raw_rpc.json.gz: `204f67c81a11f3edf9cbe037501eb3a371e41b13309f4d9aa598c7190908aaf6`
- sha256 replay.json: `e67ab5410a27441da84eda42f2470cf009e4cdc0daf530034dc4b78662dd9b52`

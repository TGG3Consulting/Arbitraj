# Заёмщик FlashCycle с исполнителем v7 · arbitrum · cycle_v7

- chainId: 42161
- Блок 536124465 (номер L2), хеш `0xa42aad74ea3c69d703286a41690f399a6026505942f986c5ec116ee0ce15ef02`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb-one.api.pocket.network — равны 15 из 15 проб (replay.json)
- База `0xaf88d065e77c8cC2239327C5EDb3A432268e5831`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0xf64dfe17c8b87f012fcf50fbda1d62bfa148366a:0xaf88d065e77c8cC2239327C5EDb3A432268e5831:0x82aF49447D8a07e3bd95BD0d56f35241523fBab1:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0xc6962004f452be9203591991d15f6b388e09e8d0:0x82aF49447D8a07e3bd95BD0d56f35241523fBab1:0xaf88d065e77c8cC2239327C5EDb3A432268e5831:10000:0x`
- Покрытие: 100000000 + комиссия, от `0x724dc807b04555b71ed48a6896b6f41593b8c637`; чистая прибыль — без покрытия и газа (пара V2 мелкая: около 20 655 USDC)
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 371057463 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | -46915039 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -46415039 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | — | — | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | -46415039 | — | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | -46415039 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `e4892e2a263e0a73f1011355c1521c63b218ef68bd1fcf85557d226e31c804b5`
- sha256 lenders.json: `bfe0230eac22cd9cdc5679166ea9c7e73fbafb7015a1a5833c15cad94d188d90`
- sha256 raw_rpc.json.gz: `7eac99514de9f76bfc18bab6941d4b4d53fde78c11e605340448a7382f75b767`
- sha256 replay.json: `3966e7bfbd17a5129d661c4f747c66a286d9e5571081b24528da3191dee5c018`

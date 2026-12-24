# Заёмщик FlashCycle с исполнителем v6 · arbitrum · cycle_v6

- chainId: 42161
- Блок 536122420 (номер L2), хеш `0xdbda43b239417551cd5e25eb3874931026342531d7313ad14024658aa4813010`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 15 из 15 проб (replay.json)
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
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | -46967534 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -46467534 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | — | — | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | -46467534 | — | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | -46467534 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `66ee20cc4f5933f32f4a6eb18affceed8e1e8d1b3d7c3ad2e5e9f2070ae57957`
- sha256 lenders.json: `f7dc14e96bc139aba47ae358c2eb5043f7e015dada9dd920cfb6af7c9e0b5805`
- sha256 raw_rpc.json.gz: `01a07f785c29d9a19b8b3bc3da4d80235f1f66fae3a8a796cc1294e30432d21f`
- sha256 replay.json: `2741097a6ab2ada8e251bb0a8be35412c17547dc750421592108569315e3ec10`

# Заёмщик FlashCycle с исполнителем v7 · arbitrum · cycle_v4_v7

- chainId: 42161
- Блок 536124572 (номер L2), хеш `0x33da58104dca5c2f805c2a42b0659b08a5d071f5c11ee3eefa219bd7f0645f77`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb-one.api.pocket.network — равны 15 из 15 проб (replay.json)
- База `0xaf88d065e77c8cC2239327C5EDb3A432268e5831`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0xf64dfe17c8b87f012fcf50fbda1d62bfa148366a:0xaf88d065e77c8cC2239327C5EDb3A432268e5831:0x82aF49447D8a07e3bd95BD0d56f35241523fBab1:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `19:0x360e68faccca8ca495c1b759fd9eee466db9fb32:0x82aF49447D8a07e3bd95BD0d56f35241523fBab1:0xaf88d065e77c8cC2239327C5EDb3A432268e5831:10000:0x0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000af88d065e77c8cc2239327c5edb3a432268e583100000000000000000000000000000000000000000000000000000000000001f4000000000000000000000000000000000000000000000000000000000000000a0000000000000000000000000000000000000000000000000000000000000000`
- Покрытие: 100000000 + комиссия, от `0x724dc807b04555b71ed48a6896b6f41593b8c637`; чистая прибыль — без покрытия и газа (пара V2 мелкая: около 20 655 USDC)
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 371057463 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | -47788513 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -47288513 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | — | — | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | execution reverted `0x5090d6c6` AlreadyUnlocked() | — | — | execution reverted `0x5090d6c6` AlreadyUnlocked() | execution reverted `0x5090d6c6` AlreadyUnlocked() |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | -47288513 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `c345d12e635ad73895d98a9df669217a46ecb6a926201c9ca70dd7ab3b645d12`
- sha256 lenders.json: `4e35dea3f47973fa801348bace39323cab05f93f5c44a70c0d9e49e31ca43573`
- sha256 raw_rpc.json.gz: `9a3fe0abbf1a0390e45dfd3836d9258dcc3e6e61cfe784f8884621f8890a37cb`
- sha256 replay.json: `e5a9779402a50a0b76c737c982f1eafa6bb3f31d98ea00bc44e77656a0651c53`

# Заёмщик FlashCycle с исполнителем v5 · arbitrum · cycle

- chainId: 42161
- Блок 536122296 (номер L2), хеш `0x84bffbb7d66e0fe87b23b1c041b95edca39316304da6df664c1e3f9808683ff5`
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

- sha256 summary.json: `929ff3fa4fd72b4fea087291a5afea989f9215a2f19ef09023f982f256c7a6a7`
- sha256 lenders.json: `5dd16676c46da07a42243c2458ad091053f481fe3fff5895269a4bb6f6d4fa57`
- sha256 raw_rpc.json.gz: `1262cb74b0d6f8ca64984df32d9a2b311e58c98e4ff6459e7f29cfce91f23e94`
- sha256 replay.json: `01d711219344fcacd86eab46180d452ac2b19c7c173b0827da215f7a42c262e9`

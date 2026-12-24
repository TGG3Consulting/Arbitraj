# Заёмщик FlashCycle с исполнителем v5 · arbitrum · usd

- chainId: 42161
- Блок 536122222 (номер L2), хеш `0x5c475c72c4082820ca3d6d75e4c5e8fee91e30ebe76184ab4fd33b5727fcd4cf`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 5 из 5 проб (replay.json)
- База `0xaf88d065e77c8cC2239327C5EDb3A432268e5831`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 371057463 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Комиссия | Газ L2 |
|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | 500000 | 234353 |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 0 | 185696 |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | 0 | 58866 |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | 0 | 173848 |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | 0 | 190837 |

- sha256 summary.json: `85f3055ba726b60d0974362c3cfe12d82dbcd79eaac22060b50cfce1ae8358ad`
- sha256 lenders.json: `e7bd3d0a1aacbc27de52c48f755f5873870730e89eb5dcda093b9bc3a88481f3`
- sha256 raw_rpc.json.gz: `1a2a2f9f04fb33fa6e007ef391f70835930b2efbc3d272bca35db2cb0edeaf1d`
- sha256 replay.json: `1cd1c4461d0a2e897fb247c62f2ed904bf7e18efa0800b0493ac51dbb6dab0f2`

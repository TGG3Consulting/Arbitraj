# Заёмщик FlashCycle с исполнителем v6 · arbitrum · usd_v6

- chainId: 42161
- Блок 536122340 (номер L2), хеш `0xd29e81297d2316ffaf137d9d5d429d2e7840db7bbf77371fa1550437242cb7a7`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 5 из 5 проб (replay.json)
- База `0xaf88d065e77c8cC2239327C5EDb3A432268e5831`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 371057463 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Комиссия | Газ L2 |
|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | 500000 | 238808 |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 0 | 190151 |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | 0 | 58866 |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | 0 | 178304 |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | 0 | 195292 |

- sha256 summary.json: `5c159fc2dd0efd9da78d0dc6a57c34e725d557a5b6b20f8246622a1f4d973c90`
- sha256 lenders.json: `3be50ed5aa117abbba6b1ca0b590cedfe06e87a482a566a6919f31a6836835d8`
- sha256 raw_rpc.json.gz: `cba40cc69be78562face92a6baac1a773b105e2f054a31ead2e30e8b41f09191`
- sha256 replay.json: `ad49c2e31b0fee57da8e59b474bc0914ad859ac7d9e69e1a39defa812792d2ad`

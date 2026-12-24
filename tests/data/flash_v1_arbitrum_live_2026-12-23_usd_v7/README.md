# Заёмщик FlashCycle с исполнителем v7 · arbitrum · usd_v7

- chainId: 42161
- Блок 536123061 (номер L2), хеш `0x9a8ca88554a2fd704f7d54fa3d1a0669b17e8f35101194e3514bd8481fa57bc9`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 5 из 5 проб (replay.json)
- База `0xaf88d065e77c8cC2239327C5EDb3A432268e5831`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 371057463 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Комиссия | Газ L2 |
|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | 500000 | 238968 |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 0 | 190311 |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | 0 | 58866 |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | 0 | 178464 |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | 0 | 195452 |

- sha256 summary.json: `10d85d0e8605ae75a17bc1f856ada9502d096aff8b951f65989ac1b0c52022db`
- sha256 lenders.json: `615e8a45f2ab0277d713c580fa82ebc5eb4e04d415333d9806acca6d2ca44619`
- sha256 raw_rpc.json.gz: `54d5470654b82a428d302f66f6e5de3d89a473a96aed0df9f327ce266faef324`
- sha256 replay.json: `28cca4282180fe73299a103af24f30424f4e7d99f0b9a2efe0a78099133f16c9`

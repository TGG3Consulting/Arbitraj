# Заёмщик FlashCycle с исполнителем v7 · arbitrum · wnative_v7

- chainId: 42161
- Блок 536123077 (номер L2), хеш `0x47bf305b363ee8c67509538425f6155e46eae6226661302e1424cabd185ad078`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 5 из 5 проб (replay.json)
- База `0x82aF49447D8a07e3bd95BD0d56f35241523fBab1`, займ 1000000000000000000 (единицы токена); кошелёк симуляции условный
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 428931683466831655 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Комиссия | Газ L2 |
|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | 500000000000000 | 234849 |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 0 | 186756 |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | 0 | 59066 |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | 0 | 174909 |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | 0 | 193090 |

- sha256 summary.json: `a94d94045bcdff213b22d36ace26d753959f33265ed8bbdc072fec785f483315`
- sha256 lenders.json: `850f4dacb20aec9ffa541625a966424f91a500116b71c02de323a6acdc36db74`
- sha256 raw_rpc.json.gz: `597fe07725262c0f42fda9dbd46e7d1817ce0c0903b2d3d90b69b29903be530d`
- sha256 replay.json: `429d20e1f00cf9d57230d6f262944a9e34a8c2944f100374b2c489d26f441a2b`

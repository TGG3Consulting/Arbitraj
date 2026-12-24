# Заёмщик FlashCycle с исполнителем v6 · arbitrum · wnative_v6

- chainId: 42161
- Блок 536122358 (номер L2), хеш `0x8ca4e9a17d4919e88e4bb115f5eb0a5f1632da40ad89e6a1160250db16162bd9`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 5 из 5 проб (replay.json)
- База `0x82aF49447D8a07e3bd95BD0d56f35241523fBab1`, займ 1000000000000000000 (единицы токена); кошелёк симуляции условный
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 428931683466831655 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Комиссия | Газ L2 |
|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | 500000000000000 | 234689 |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 0 | 186596 |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | 0 | 59066 |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | 0 | 174749 |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | 0 | 192930 |

- sha256 summary.json: `81feef493c69fe0d47e2a15c574a53b8cf1e10c9307db6f562f4c245161265d8`
- sha256 lenders.json: `36551cc5da49ce100c5c143f784eee094761808b4ab362aab845a5f3552a27a1`
- sha256 raw_rpc.json.gz: `81b6cf70561be4225ddc856cdfc66f235c21a0fe7ae794c37d60f720ff8cac13`
- sha256 replay.json: `d011a0946fd141fb54ba82a837149110f70093ddfe260fac8137d27cf43f04ce`

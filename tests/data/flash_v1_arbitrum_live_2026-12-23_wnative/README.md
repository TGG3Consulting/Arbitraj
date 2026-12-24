# Заёмщик FlashCycle с исполнителем v5 · arbitrum · wnative

- chainId: 42161
- Блок 536122239 (номер L2), хеш `0x642142b0d07202ed5260104962842b288ae722859587eafc5415e6d8ef9e458d`
- Узел записи: https://arbitrum-one-rpc.publicnode.com; повтор: https://arb1.arbitrum.io/rpc — равны 5 из 5 проб (replay.json)
- База `0x82aF49447D8a07e3bd95BD0d56f35241523fBab1`, займ 1000000000000000000 (единицы токена); кошелёк симуляции условный
- Газ — исполнение L2 из eth_simulateV1; L1-часть (данные вызова) в него не входит. block.number в Arbitrum — номер L1: заёмщик и
  исполнитель его не читают, срок займа — block.timestamp
- Balancer V3: в хранилище 428931683466831655 единиц базы — меньше займа, sendTo откатывается Panic(0x11)
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 24.12.2026

| Кредитор | Итог | Комиссия | Газ L2 |
|---|---|---|---|
| aave_v3 0x794a61358D6845594F94dc1DB02A252b5b4814aD | прошёл | 500000000000000 | 230234 |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 0 | 182141 |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | execution reverted: arithmetic underflow or overflow `0x4e487b71` Panic(0x11) | 0 | 59066 |
| uniswap_v4 0x360e68faccca8ca495c1b759fd9eee466db9fb32 | прошёл | 0 | 170294 |
| morpho_blue 0x6c247b1F6182318877311737BaC0844bAa518F5e | прошёл | 0 | 188475 |

- sha256 summary.json: `4b6ab99f4b0b5d29698fca482460429fb55f41b1753911ebfa0318505d046e6d`
- sha256 lenders.json: `c0529a21c62b955c10124bd36e46f3a89c0af691a60306c1a76758051a27c9ea`
- sha256 raw_rpc.json.gz: `aeafb97a0f3579245732933682d943be3ed43178214cae1b1d12f4c65752d677`
- sha256 replay.json: `632bc7f8cf8d381b6542498a6d2776f1de3f13c9d8afc0393941ff8bbc018876`

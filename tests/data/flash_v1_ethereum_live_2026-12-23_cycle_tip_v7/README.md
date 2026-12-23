# Заёмщик FlashCycle с исполнителем v7 · ethereum · cycle_tip_v7

- chainId: 1
- Блок 26694964, хеш `0xa9d4899b50bce1fb4cebd2dff538ff365ff52f62f9e6382234a51fd8a595dbaf`
- Узел записи: https://ethereum-rpc.publicnode.com; повтор: https://eth.drpc.org — равны 15 из 15 проб (replay.json)
- База `0xdAC17F958D2ee523a2206206994597C13D831ec7`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852:0xdAC17F958D2ee523a2206206994597C13D831ec7:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0x11b815efb8f581194ae79006d24e0d814b7697f6:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:0xdAC17F958D2ee523a2206206994597C13D831ec7:10000:0x`
- Покрытие: 20000000 + комиссия, от `0x23878914efe38d27c4d67ab83ed1b93a74d4086a`; чистая прибыль — без покрытия и газа
- Чаевые внутри займа: 1000000000000000 wei на условный `0xa24eb8f26aaf42882d28bc244e7a40b9c8371607`; кошельку подставлен ровно этот баланс натива
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 | прошёл | -3618999 | ушли | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -3118999 | ушли | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | -3118999 | ушли | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x000000000004444c5dc75cB358380D2e3dE08A90 | прошёл | -3118999 | ушли | execution reverted: repay | execution reverted: profit |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | -3118999 | ушли | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `abecc2b2a37ee6d2352d34df478c9e6f3f515b70fb679ef7f565f6228e4652ca`
- sha256 lenders.json: `24a8acb0ae9473e90b2ffa5e198e7188722cfa1044f1ce2fc881f0992f8215f1`
- sha256 raw_rpc.json.gz: `f2fa521ae114f916393fc5970d1660a45eb90049eeee0721dc250b805420e900`
- sha256 replay.json: `a3bb15c4dcbdc3ae0b327eaf7ee70219f3adeca778f45de075b3d9394b826db1`

# Заёмщик FlashCycle с исполнителем v7 · bsc · cycle_tip_v7

- chainId: 56
- Блок 141075290, хеш `0x6b87ae2f695bb0e1bb66dcdb40a6fbaf26fc0f33cfb736e4de334466e2d858bb`
- Узел записи: https://bsc-rpc.publicnode.com; повтор: https://bsc-dataseed.bnbchain.org — равны 12 из 12 проб (replay.json)
- База `0x55d398326f99059fF775485246999027B3197955`, займ 1000000000000000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae:0x55d398326f99059fF775485246999027B3197955:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:10000:0x00000000000000000000000000000000000000000000000000000000000009c4`
  - `1:0x36696169c63e42cd08ce11f5deebbcebae652050:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:0x55d398326f99059fF775485246999027B3197955:10000:0x`
- Покрытие: 20000000000000000000 + комиссия, от `0xa9251ca9de909cb71783723713b21e4233fbf1b1`; чистая прибыль — без покрытия и газа
- Чаевые внутри займа: 1000000000000000 wei на условный `0xa24eb8f26aaf42882d28bc244e7a40b9c8371607`; кошельку подставлен ровно этот баланс натива
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | прошёл | -1556470012101009376 | ушли | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | прошёл | -1056470012101009376 | ушли | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | execution reverted: transfer reverted | — | — | execution reverted: transfer reverted | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | прошёл | -1056470012101009376 | ушли | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `d4bb15ef750a72f2f564ae896c257bd701a32d54ccdc924b7a5b957f7f6a0d02`
- sha256 lenders.json: `5280bd33588b3dcd4d657fd01356c50007f8d6c887b364b211304973c5533160`
- sha256 raw_rpc.json.gz: `d04fd2111c27e58b71c930a8fa16a29a4b29d0801adef287671cb116a8c29118`
- sha256 replay.json: `f230681ae0b542b960d872e9c0f53f04aabbba3916940c9eac8588226f9efd8c`

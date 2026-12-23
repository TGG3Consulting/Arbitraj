# Заёмщик FlashCycle с исполнителем v7 · bsc · cycle_v7

- chainId: 56
- Блок 141075248, хеш `0x3ffa7e9dde8cf797216413302f93aea2c1bf765ffd543f07e9d99cec36bb43bf`
- Узел записи: https://bsc-rpc.publicnode.com; повтор: https://bsc-dataseed.bnbchain.org — равны 12 из 12 проб (replay.json)
- База `0x55d398326f99059fF775485246999027B3197955`, займ 1000000000000000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae:0x55d398326f99059fF775485246999027B3197955:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:10000:0x00000000000000000000000000000000000000000000000000000000000009c4`
  - `1:0x36696169c63e42cd08ce11f5deebbcebae652050:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:0x55d398326f99059fF775485246999027B3197955:10000:0x`
- Покрытие: 20000000000000000000 + комиссия, от `0xa9251ca9de909cb71783723713b21e4233fbf1b1`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | прошёл | -1556391169539619666 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | прошёл | -1056391169539619666 | — | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | execution reverted: transfer reverted | — | — | execution reverted: transfer reverted | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | прошёл | -1056391169539619666 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `73653fb5613e6e5560d26af6043e1fd4dc119cdaf3bf31975d97552638bd55a1`
- sha256 lenders.json: `147874c06fc8164a48e8c7894a036dc7e6f37048a1eafe6aac9ddd3b3d35a814`
- sha256 raw_rpc.json.gz: `8169302ea338ce25841eb3fc418340eeb7fbe35185e91061b1b7bbb6aec27fc5`
- sha256 replay.json: `e1bdbe00d49da3fe1dde5dcef7e10c3c2785fa10a02cc165394e5725c24fed6a`

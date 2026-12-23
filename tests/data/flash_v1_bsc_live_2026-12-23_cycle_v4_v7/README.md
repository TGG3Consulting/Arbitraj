# Заёмщик FlashCycle с исполнителем v7 · bsc · cycle_v4_v7

- chainId: 56
- Блок 141075477, хеш `0x291e7e2d5ee33f7114b8873aba2bd20887517568ce6b7d5a05481ed6445fc426`
- Узел записи: https://bsc-rpc.publicnode.com; повтор: https://bsc-dataseed.bnbchain.org — равны 12 из 12 проб (replay.json)
- База `0x55d398326f99059fF775485246999027B3197955`, займ 100000000000000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae:0x55d398326f99059fF775485246999027B3197955:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:10000:0x00000000000000000000000000000000000000000000000000000000000009c4`
  - `19:0x28e2ea090877bf75740558f6bfb36a5ffee9e9df:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:0x55d398326f99059fF775485246999027B3197955:10000:0x000000000000000000000000000000000000000000000000000000000000000000000000000000000000000055d398326f99059ff775485246999027b319795500000000000000000000000000000000000000000000000000000000000001f4000000000000000000000000000000000000000000000000000000000000000a0000000000000000000000000000000000000000000000000000000000000000`
- Покрытие: 5000000000000000000 + комиссия, от `0xa9251ca9de909cb71783723713b21e4233fbf1b1`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | прошёл | -617163085794045224 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | execution reverted AlreadyUnlocked() | — | — | execution reverted | execution reverted |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | execution reverted: transfer reverted | — | — | execution reverted: transfer reverted | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | прошёл | -567163085794045224 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `b519ab81ab0c96100762cf7289768e0c0ba856c963fb41ca0b93dd75dc565d7b`
- sha256 lenders.json: `10f8251cbd3105663a3f3fb167c3bdc3f182b1eb10ebfe4253bf92c57a42b31e`
- sha256 raw_rpc.json.gz: `db92b50dbd305481f5e16f163d9a9e440b2b0739adbf3d58947fe126100d07dd`
- sha256 replay.json: `9ed5f99e193ca0017fdfadcb47f36e01ba7546b74334a64c308efdc4becd385e`

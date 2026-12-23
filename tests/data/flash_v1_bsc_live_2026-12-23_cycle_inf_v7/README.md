# Заёмщик FlashCycle с исполнителем v7 · bsc · cycle_inf_v7

- chainId: 56
- Блок 141075498, хеш `0x136e8e30a09b5cd4decc2a0a0cfc7a0baedbc83ae4345e44e58d71ada28d8526`
- Узел записи: https://bsc-rpc.publicnode.com; повтор: https://bsc-dataseed.bnbchain.org — равны 12 из 12 проб (replay.json)
- База `0x55d398326f99059fF775485246999027B3197955`, займ 100000000000000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae:0x55d398326f99059fF775485246999027B3197955:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:10000:0x00000000000000000000000000000000000000000000000000000000000009c4`
  - `20:0x238a358808379702088667322f80aC48bAd5e6c4:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:0x55d398326f99059fF775485246999027B3197955:10000:0x000000000000000000000000000000000000000000000000000000000000000000000000000000000000000055d398326f99059ff775485246999027b31979550000000000000000000000000000000000000000000000000000000000000000000000000000000000000000a0ffb9c1ce1fe56963b0321b32e7a0302114058b00000000000000000000000000000000000000000000000000000000000000430000000000000000000000000000000000000000000000000000000000010000`
- Покрытие: 5000000000000000000 + комиссия, от `0xa9251ca9de909cb71783723713b21e4233fbf1b1`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | прошёл | -1911277385984917447 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | прошёл | -1861277385984917447 | — | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | execution reverted: transfer reverted | — | — | execution reverted: transfer reverted | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | execution reverted LockerAlreadySet(address) | — | — | execution reverted | execution reverted |

- sha256 summary.json: `cd0db6c8cf66ddccafe15ff0605840bfdf0982b3c934c78827a15705669bfa54`
- sha256 lenders.json: `7b563fb1065dd3b539be0542597501b3b31c16e8b76bded33f307e9426751364`
- sha256 raw_rpc.json.gz: `c9185d9e377d09591cfaa92e3520f4bfcbe62f5d16b45a54ea0a9ff7f2e08395`
- sha256 replay.json: `ad5bfbd8edfb9126b1f1f1fa244145578df39e941fdf028c8b74044b3a125a96`

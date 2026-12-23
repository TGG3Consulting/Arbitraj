# Заёмщик FlashCycle с исполнителем v7 · ethereum · cycle_v7

- chainId: 1
- Блок 26694962, хеш `0x1ba1e2a00e008a49ca932f002c06944c936b6ad589a7a8fa425b735f9edf99d5`
- Узел записи: https://ethereum-rpc.publicnode.com; повтор: https://eth.drpc.org — равны 15 из 15 проб (replay.json)
- База `0xdAC17F958D2ee523a2206206994597C13D831ec7`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852:0xdAC17F958D2ee523a2206206994597C13D831ec7:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0x11b815efb8f581194ae79006d24e0d814b7697f6:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:0xdAC17F958D2ee523a2206206994597C13D831ec7:10000:0x`
- Покрытие: 20000000 + комиссия, от `0x23878914efe38d27c4d67ab83ed1b93a74d4086a`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 | прошёл | -3684164 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -3184164 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | -3184164 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x000000000004444c5dc75cB358380D2e3dE08A90 | прошёл | -3184164 | — | execution reverted: repay | execution reverted: profit |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | -3184164 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `32a5f0c35b2548594476b51518f4cda3ddf6c8738051935bf2762f9fc71cde3b`
- sha256 lenders.json: `908692d88b500f54b5d49e56f09cdbf2789b342c493ad2c64ee45e3ee3c5edee`
- sha256 raw_rpc.json.gz: `85de9544f0fca78d5a5e40f2e2564ca3752b07f93d09f7eba75d39a67d52ea42`
- sha256 replay.json: `938482ffd51341a1b613f89b56885ff7f9c764f0567e6355c6d98a58968d7b13`

# Заёмщик FlashCycle с исполнителем v7 · ethereum · cycle_v4_v7

- chainId: 1
- Блок 26694963, хеш `0x8aaedbc12443101dc9b8f028892588e80f30efc48583f00ad9ad7bf598568bfd`
- Узел записи: https://ethereum-rpc.publicnode.com; повтор: https://eth.drpc.org — равны 15 из 15 проб (replay.json)
- База `0xdAC17F958D2ee523a2206206994597C13D831ec7`, займ 1000000000 (единицы токена); кошелёк симуляции условный
- Шаги:
  - `0:0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852:0xdAC17F958D2ee523a2206206994597C13D831ec7:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `19:0x000000000004444c5dc75cB358380D2e3dE08A90:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:0xdAC17F958D2ee523a2206206994597C13D831ec7:10000:0x0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000dac17f958d2ee523a2206206994597c13d831ec70000000000000000000000000000000000000000000000000000000000000bb8000000000000000000000000000000000000000000000000000000000000003c0000000000000000000000000000000000000000000000000000000000000000`
- Покрытие: 20000000 + комиссия, от `0x23878914efe38d27c4d67ab83ed1b93a74d4086a`; чистая прибыль — без покрытия и газа
- Вшита в RECORDS (exec/flash/records.rs): критик и суд 23.12.2026

| Кредитор | Итог | Чистая | Чаевые | Без покрытия | minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|
| aave_v3 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 | прошёл | -7763214 | — | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | -7263214 | — | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | -7263214 | — | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x000000000004444c5dc75cB358380D2e3dE08A90 | execution reverted AlreadyUnlocked() | — | — | execution reverted | execution reverted |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | -7263214 | — | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `a19af08b01c629a433f9fb61c0e048c82f6961ee2ea1c919393836c48567e672`
- sha256 lenders.json: `6159671f65299ea97cfae7447a1dff9568b12f87cb9cd98cbfcc870e01af960b`
- sha256 raw_rpc.json.gz: `549a4ddd4429befeb87813aba9e37bfebc00853276425f7f8f86b70ce0ba1dbc`
- sha256 replay.json: `68cca95283be98641d0a1249cb2e7fbb14322006db3234b4c94dac93d92ca380`

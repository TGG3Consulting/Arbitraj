# Круг через два пула внутри займа FlashCycle · ethereum

- chainId: 1
- Блок 26693451, хеш `0xa73ecb1c1d83f63b4935c61b6c340e82f8f6110120ab51cd766c0e0720a67c07`
- RPC: https://ethereum-rpc.publicnode.com (публичный узел, только чтение)
- База: `0xdAC17F958D2ee523a2206206994597C13D831ec7`, займ 1000000000; исполнитель v5
- Шаги (kind 0 — пара V2, kind 1 — пул V3 500):
  - `0:0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852:0xdAC17F958D2ee523a2206206994597C13D831ec7:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:10000:0x0000000000000000000000000000000000000000000000000000000000000bb8`
  - `1:0x11b815efb8f581194ae79006d24e0d814b7697f6:0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2:0xdAC17F958D2ee523a2206206994597C13D831ec7:10000:0x`
- Покрытие: 10000000 + комиссия, от постороннего держателя `0x23878914efe38d27c4d67ab83ed1b93a74d4086a` (aToken базы Aave V3); подменены только коды заёмщика и исполнителя
- Кошелёк симуляции — условный, не кошелёк владельца

Чистая прибыль = прибыль CycleDone − покрытие, без газа. Все суммы — единицы базы.

| Кредитор | Круг | Покрытие | CycleDone | Чистая | Без покрытия, minProfit > 0 | С покрытием, minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|---|
| aave_v3 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 | прошёл | 10500000 | 5947098 | -4552902 | execution reverted: repay | execution reverted: profit |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | прошёл | 10000000 | 5947098 | -4052902 | execution reverted: repay | execution reverted: profit |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | прошёл | 10000000 | 5947098 | -4052902 | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x000000000004444c5dc75cB358380D2e3dE08A90 | прошёл | 10000000 | 5947098 | -4052902 | execution reverted: repay | execution reverted: profit |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | прошёл | 10000000 | 5947098 | -4052902 | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `c83f3b2863f31d7b48c05d80930bf9bec782acd8b5d2a35e8d68b8dd1e9eac95`
- sha256 lenders.json: `cc821e6e53392ecd7c152745124c8b8ab572bb43333190845ad710508770be46`
- sha256 raw_rpc.json: `2aaeefad1146f258061cd16f18c652abf9be54b3c07722ef14fae971ac4741b4`

# Круг через два пула внутри займа FlashCycle · bsc

- chainId: 56
- Блок 141034516, хеш `0x4c427fbb8d3a0a89d3a5ead1f15db06d18f9178fc44d70ac05ddf62848dcc289`
- RPC: https://bsc-rpc.publicnode.com (публичный узел, только чтение)
- База: `0x55d398326f99059fF775485246999027B3197955`, займ 1000000000000000000000; исполнитель v5
- Шаги (kind 0 — пара V2, kind 1 — пул V3 500):
  - `0:0x16b9a82891338f9ba80e2d6970fdda79d1eb0dae:0x55d398326f99059fF775485246999027B3197955:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:10000:0x00000000000000000000000000000000000000000000000000000000000009c4`
  - `1:0x36696169c63e42cd08ce11f5deebbcebae652050:0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c:0x55d398326f99059fF775485246999027B3197955:10000:0x`
- Покрытие: 10000000000000000000 + комиссия, от постороннего держателя `0xa9251ca9de909cb71783723713b21e4233fbf1b1` (aToken базы Aave V3); подменены только коды заёмщика и исполнителя
- Кошелёк симуляции — условный, не кошелёк владельца

Чистая прибыль = прибыль CycleDone − покрытие, без газа. Все суммы — единицы базы.

| Кредитор | Круг | Покрытие | CycleDone | Чистая | Без покрытия, minProfit > 0 | С покрытием, minProfit = покрытие + 1 целая |
|---|---|---|---|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | прошёл | 10500000000000000000 | 5965884313648447228 | -4534115686351552772 | execution reverted: repay | execution reverted: profit |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | прошёл | 10000000000000000000 | 5965884313648447228 | -4034115686351552772 | execution reverted: repay | execution reverted: profit |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | execution reverted: transfer reverted | — | — | — | execution reverted: transfer reverted | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | прошёл | 10000000000000000000 | 5965884313648447228 | -4034115686351552772 | execution reverted: repay | execution reverted: profit |

- sha256 summary.json: `afc86cabf14040294b80ed76c92500a4be3860201856ede5f5bee0289c60d773`
- sha256 lenders.json: `f477280e91c924b754ef6098b899afe3c0fd7b567a2d21d0eb2644fd9adb7cb4`
- sha256 raw_rpc.json: `c318e71ea0d6095c9c35db79c5aac4efb8b14538824f59cbd44b7e658925df4a`

# Живая симуляция заёмщика FlashCycle · base · wnative

- chainId: 8453
- Блок 74206044, хеш `0x34c9cf6035a90f95f75b28bb3d8e78527aa3e922d7d2e58e415c8f52c66ab0e5`
- RPC: https://base-rpc.publicnode.com (публичный узел, только чтение)
- База: `0x4200000000000000000000000000000000000006`, сумма 1000000000000000000 (единицы токена)
- Исполнитель внутри: v5
- Кошелёк симуляции: `0xbb3151859cbc85184979e09d963e8aaba2e0839c` — условный адрес (keccak256 строки «flash579 simulation wallet»), не кошелёк владельца
- Источник: `scripts/record_flash_sim.py` (tools/flash_record/flash_sim.py)

Проба — пустой круг: займ, колбэк, комиссия, возврат, CycleDone с прибылью 0; обмена через пулы в ней нет. Комиссию Aave
заёмщику переводит держатель базы первым вызовом той же симуляции.

| Кредитор | Принят | Причина |
|---|---|---|
| aave_v3 0xA238Dd80C259a72e81d7e4664a9801593F98d1c5 | да | — |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | да | — |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | да | — |
| uniswap_v4 0x498581ff718922c3f8e6a244956af099b2652b2b | да | — |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | да | — |

- sha256 summary.json: `9682cc0ec7b529311fa4eb648fa46b8d876bda45d5c87f6921304a2c0e23a9f5`
- sha256 lenders.json: `c7d7a291f362d1c1c74b382bedaa869cc8996c5e3ff0edbeaca9c18be9b18acd`
- sha256 raw_rpc.json: `1759e1585f158dd79262f8813ee9141f4199fb5df742ac7fd07b09e799e20e9e`

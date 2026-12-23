# Живая симуляция заёмщика FlashCycle · ethereum · wnative

- chainId: 1
- Блок 26693309, хеш `0x04c7ff8cf6665864bd1c2eb1414e4a9313b4a775e72b83388e74ed94d01a42a9`
- RPC: https://ethereum-rpc.publicnode.com (публичный узел, только чтение)
- База: `0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2`, сумма 1000000000000000000 (единицы токена)
- Исполнитель внутри: v5
- Кошелёк симуляции: `0xbb3151859cbc85184979e09d963e8aaba2e0839c` — условный адрес (keccak256 строки «flash579 simulation wallet»), не кошелёк владельца
- Источник: `scripts/record_flash_sim.py` (tools/flash_record/flash_sim.py)

Проба — пустой круг: займ, колбэк, комиссия, возврат, CycleDone с прибылью 0; обмена через пулы в ней нет. Комиссию Aave
заёмщику переводит держатель базы первым вызовом той же симуляции.

| Кредитор | Принят | Причина |
|---|---|---|
| aave_v3 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 | да | — |
| balancer_v2 0xBA12222222228d8Ba445958a75a0704d566BF2C8 | да | — |
| balancer_v3 0xbA1333333333a1BA1108E8412f11850A5C319bA9 | да | — |
| uniswap_v4 0x000000000004444c5dc75cB358380D2e3dE08A90 | да | — |
| morpho_blue 0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb | да | — |

- sha256 summary.json: `1dc8a5222e546477b42512d0adccb7b6205fe3ac3ec58d340e77836bbe8188bd`
- sha256 lenders.json: `831cdcaafd3adbfee5a4d3aa0357dd11fc7d9c7a8cf36327d58834ad32802bab`
- sha256 raw_rpc.json: `18cb68fc19ea112af3c8a0da89aee69bd00e0e7b11eeccba522010f9f2861ef7`

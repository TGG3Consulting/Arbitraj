# Живая симуляция заёмщика FlashCycle · ethereum · usd

- chainId: 1
- Блок 26693309, хеш `0x04c7ff8cf6665864bd1c2eb1414e4a9313b4a775e72b83388e74ed94d01a42a9`
- RPC: https://ethereum-rpc.publicnode.com (публичный узел, только чтение)
- База: `0xdAC17F958D2ee523a2206206994597C13D831ec7`, сумма 1000000000 (единицы токена)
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

- sha256 summary.json: `e4bf398b4617b399a7d080d17405d4f154d40272321f43c0a023dff784ed6a5c`
- sha256 lenders.json: `b4132575019cb36d0e585b340b22450773482d890a869f69da33ff55a4fe6bbc`
- sha256 raw_rpc.json: `e41eb39d63d521c96c3495c32ac2077b8f9ab57dc80dcab9cdb39fa905298618`

# Живая симуляция заёмщика FlashCycle · base · usd

- chainId: 8453
- Блок 74206016, хеш `0xc6ad7e28326809ac159492544138c6e5e1a33b18ac0d52dbd9bcbea62db2b849`
- RPC: https://base-rpc.publicnode.com (публичный узел, только чтение)
- База: `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`, сумма 1000000000 (единицы токена)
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

- sha256 summary.json: `af4fd3edde409427242a80dbe1caddbd8b733a9187b933ca8416eea471eb4e91`
- sha256 lenders.json: `4b7783287d42cda912e1aac44fe1e31edda2ef53e03745dc9072b650d71936b8`
- sha256 raw_rpc.json: `061666df91ab3301257d2b4c6e250e0509edb5590b75ff4e6811cc93612f476a`

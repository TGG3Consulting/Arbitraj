# Живая симуляция заёмщика FlashCycle · bsc · wnative

- chainId: 56
- Блок 141030689, хеш `0xf91364fe8b9fb7778ab549b22041e1626db99a0dd7bb13ddb56ba806130f737b`
- RPC: https://bsc-rpc.publicnode.com (публичный узел, только чтение)
- База: `0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c`, сумма 1000000000000000000 (единицы токена)
- Исполнитель внутри: v5
- Кошелёк симуляции: `0xbb3151859cbc85184979e09d963e8aaba2e0839c` — условный адрес (keccak256 строки «flash579 simulation wallet»), не кошелёк владельца
- Источник: `scripts/record_flash_sim.py` (tools/flash_record/flash_sim.py)

Проба — пустой круг: займ, колбэк, комиссия, возврат, CycleDone с прибылью 0; обмена через пулы в ней нет. Комиссию Aave
заёмщику переводит держатель базы первым вызовом той же симуляции.

| Кредитор | Принят | Причина |
|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | да | — |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | да | — |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | нет | {'code': 3, 'message': 'execution reverted: transfer reverted' |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | да | — |

- sha256 summary.json: `21fb0eb9100a68552e956cda799d343409c4fc132c460ee4ab067f32423eb3fb`
- sha256 lenders.json: `6abb31fd1deedf093d1385ac2464597a4c41d19f0f4faef3d8300d6a6656f3e4`
- sha256 raw_rpc.json: `80e79c37c2f262763ea44553dd2faae8cbdb2b9a3cbbf2d2ff27459f5bf0815f`

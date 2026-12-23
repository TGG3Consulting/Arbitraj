# Живая симуляция заёмщика FlashCycle · bsc · usd

- chainId: 56
- Блок 141030678, хеш `0xc1c4a44db86fe2ee6096731d57be5376796d4f3d92f5737f3189c63109856e73`
- RPC: https://bsc-rpc.publicnode.com (публичный узел, только чтение)
- База: `0x55d398326f99059fF775485246999027B3197955`, сумма 1000000000000000000000 (единицы токена)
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

- sha256 summary.json: `3f202a870c24dc321de9da1e8de6bde63f2ce1caa1c930ba38ff2c932f74fe3a`
- sha256 lenders.json: `96c68366342b9dc64997057a69f9b175fce15ac85d0ec60ceed79b4b33a96285`
- sha256 raw_rpc.json: `e4f12775d352f8884d3252d3eaf01ae899585a282013a2871dff3e18f863c1cd`

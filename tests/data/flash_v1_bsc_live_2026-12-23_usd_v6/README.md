# Живая симуляция заёмщика FlashCycle · bsc · исполнитель v6

- chainId: 56
- Блок 141038886, хеш `0xc81981bf33ffb4b23221725bfcf94e5397c72040b7aed8554d9b0ea63cf36e7b`
- RPC: https://bsc-rpc.publicnode.com (публичный узел, только чтение)
- База: `0x55d398326f99059fF775485246999027B3197955`, сумма 1000000000000000000000 (единицы токена); кошелёк симуляции условный
- Проба — пустой круг (без обмена через пулы). В RECORDS не вшита: ждёт проверки судьи и критика

| Кредитор | Принят | Причина |
|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | да | — |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | да | — |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | нет | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | да | — |

- sha256 summary.json: `5f3038bf6e9b090b58ee2b681b34673b20a631e76bf70132c2ba15b9bd7cab6a`
- sha256 lenders.json: `eaa7c18a79c6b70a61923605ba9e6496efe09d72016fb68c90972688e61be7a4`
- sha256 raw_rpc.json: `084f9390b84b9dadd6f8c6d2d9ce32f37652bebe252949c73d308a8e831d241e`

# Живая симуляция заёмщика FlashCycle · bsc · исполнитель v6

- chainId: 56
- Блок 141038896, хеш `0xe0425d80a1b844fcf1dab56a583ea6568d2359dcb069b30bedff331a706d2c2b`
- RPC: https://bsc-rpc.publicnode.com (публичный узел, только чтение)
- База: `0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c`, сумма 1000000000000000000 (единицы токена); кошелёк симуляции условный
- Проба — пустой круг (без обмена через пулы). В RECORDS не вшита: ждёт проверки судьи и критика

| Кредитор | Принят | Причина |
|---|---|---|
| aave_v3 0x6807dc923806fE8Fd134338EABCA509979a7e0cB | да | — |
| uniswap_v4 0x28e2ea090877bf75740558f6bfb36a5ffee9e9df | да | — |
| morpho_blue 0x01b0Bd309AA75547f7a37Ad7B1219A898E67a83a | нет | execution reverted: transfer reverted |
| pancake_infinity 0x238a358808379702088667322f80aC48bAd5e6c4 | да | — |

- sha256 summary.json: `13c722deedf90b34bad5aca06ee36ec2d9996678c65ce6d2e61f2588f7ff36e7`
- sha256 lenders.json: `6e0e58ec2329e3e0b5c8f250a83ef58c7ceab3c8b7ba1929cad56f7ba0f46647`
- sha256 raw_rpc.json: `4f9fed19b38f128f4f6cbbe49b91326b31c6deebfc8770ebf14c257c1478b26f`

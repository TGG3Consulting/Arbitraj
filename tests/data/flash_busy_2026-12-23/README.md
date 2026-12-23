# Кредитор займа = хранилище шага круга (решение 579, v7-1 критики)

Вопрос: можно ли занять у хранилища, которое внутри займа снова зовёт шаг круга. Записи живой симуляции (только чтение,
условный кошелёк, один закреплённый блок; tools/flash_record/flash_sim.py), круг — туда и обратно через ОДИН пул
семейства, повтор каждой пробы на втором узле (replay.json). В `RECORDS` не входят (приём кредиторов не меняют); их читает
тест `quote/flash_busy_rec.rs`, правило — `exec/executor/step_vault.rs relock`.

| Запись | Сеть, блок | Исполнитель | Кредитор = хранилище шага | Итог | Остальные кредиторы |
|---|---|---|---|---|---|
| `base_balancer_v3_v5` | base 63809354 | v5 | balancer_v3 | прошёл, чистая -1959279432184 | aave_v3 прошёл, balancer_v2 прошёл, uniswap_v4 прошёл, morpho_blue прошёл |
| `bsc_inf_bin_v7` | bsc 141084266 | v7 | pancake_infinity | `LockerAlreadySet(address)` | aave_v3 прошёл, uniswap_v4 прошёл, morpho_blue откат («transfer reverted») |
| `bsc_inf_cl_v7` | bsc 141084237 | v7 | pancake_infinity | `LockerAlreadySet(address)` | aave_v3 прошёл, uniswap_v4 прошёл, morpho_blue откат («transfer reverted») |
| `ethereum_balancer_v2_v5` | ethereum 26695302 | v5 | balancer_v2 | `BAL#400` | aave_v3 прошёл, balancer_v3 прошёл, uniswap_v4 прошёл, morpho_blue прошёл |

Base снята на прошлом блоке 63809354 (`--block`, тот же, что у приёмки исполнителя executor_v5_base_live_2026-11-29): 23.12.2026
хранилище Balancer V3 стоит на паузе (`isVaultPaused() = true`) в Ethereum, Base и Arbitrum, обмен в нём откатывается
`VaultPaused()` 0xda9f8b34 при любом кредиторе. Состояние пулов не подменялось.

SHA-256:

- `base_balancer_v3_v5/lenders.json` 33c2dcda7ad2a43dfdda209b28d5bbf27601e3f90834ab0e39ac1ce8383b2f81
- `base_balancer_v3_v5/raw_rpc.json.gz` a496ca8ece991c46dcdc85f39fd7f9add539f069e79998ad3961f67708ef2028
- `base_balancer_v3_v5/replay.json` 6b64066ff3e20c270b7d3304c9c85abb6c947752ec0e843c9452f07012bfa66c
- `base_balancer_v3_v5/summary.json` 5a985f876a8976871b86121a1d5661f8c2c4dd5a819c366611aaf6408c2c2af7
- `bsc_inf_bin_v7/lenders.json` 7089191b098339c6a15f483ab79c6d9a3e71abbdc5b2bc43c8a3d2cb34dcbc29
- `bsc_inf_bin_v7/raw_rpc.json.gz` 67781ba510436ae9a218dca93671848a26df88cc519838af03d0bdb0ef436828
- `bsc_inf_bin_v7/replay.json` 9b34ee4e06326dc038058b08c6bf380c6be53690800b005d013ca8bda324f47d
- `bsc_inf_bin_v7/summary.json` 45fab5f7df1de666d648dd62158512670b09814074764a1b9de6e6bef8510bbd
- `bsc_inf_cl_v7/lenders.json` 882864b702bec6ddf243f2904fdb30a4a54b5ef1cf844f6c6092b462e87ca230
- `bsc_inf_cl_v7/raw_rpc.json.gz` ec6aa1daccd76826d9ad37002d7b8548b97f100bcb9dc55af79500c8053e7545
- `bsc_inf_cl_v7/replay.json` 98e5e83520fcea2c5e4cd5e4d400cadaa0cac0695f6aa37b7df399bead51937c
- `bsc_inf_cl_v7/summary.json` 111d07049cff64077783280ebbf9590eefb2f4702116587eeafda3a214d29600
- `ethereum_balancer_v2_v5/lenders.json` 707590b45264b7b8ca7a070d98c20db6c125e3cc27787127c542af95f6ace43c
- `ethereum_balancer_v2_v5/raw_rpc.json.gz` 9a833865f28c11858ca6d280b991adce66c48ea7b8facdd435f7698539c9aa49
- `ethereum_balancer_v2_v5/replay.json` 4bc4c96d9a096c3ec23efd1464fdc8e1253c03091924cd4d2e5e8bb0f9352b1a
- `ethereum_balancer_v2_v5/summary.json` 1b7bfc31b62f3310d4a70a9a4574774d0a88ef2d02ed11d3e79f60e0cb385959

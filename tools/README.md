# tools — скрипты записи ответов своих узлов для тестов

- `arbitrum_record/` — узел Arbitrum One (решение 459 и др.).
- `bsc_record/` — узел BSC (ревью t235: THENA Fusion).
- `dexdex_record/` — записи DEX ↔ DEX без бирж (решение 573: поток циклов живого бота для теста прохода при одном кошельке).
- `flash_record/` — решение 566: живая симуляция заёмщика FlashCycle по кредиторам сети (flash_sim.py) — запись приёмки заёмщика.
- `native_record/` — решение 584: записи нативных пулов Uniswap V4 / PancakeSwap Infinity на одном закреплённом блоке: nnode.py (чтение, предел частоты, запись файлов), npools.py (ключи, квотеры, события), urenc.py (данные Universal Router), cells.py (клетки), mids.py (решение 750: путь через промежуточную с общим пулом и его налогом). Зовут scripts/record_native_ur_cells.py, scripts/record_v7_chain_live.py и scripts/record_mids_bsc.py.

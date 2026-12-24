# Решение 584 — клетки нативного шага Universal Router · bsc_uniswap · 2026-12-24

- chainId: 56
- universal_router: 0x1906c1d672b88cd1b9ac7593301ca990f94eae07
- universal_router_keccak: 0x4899c516cf2f0b82251ab88630a9b326d1a2668855c553f9f5a0ea2de993e63b
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- native_wrapped: 0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c
- Версия роутера 2.0, код 19499 байт
- Блок 141187067, хеш `0x5826cfeeed5bcadfe067a88981320be9139efa13224d60829b310838aa7401fe`, время 1798101980 (finalized при записи)
- Узел: https://bsc-rpc.publicnode.com (reth-bsc/v1.0.1-287abd0/linux) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк симуляции `0xf30c7c61cd66cabfec8d3da0f91a11e91651ec33` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 113, "eth_getCode": 3, "eth_simulateV1": 10}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.

# Решение 584 — клетки нативного шага Universal Router · ethereum · 2026-12-23

- chainId: 1
- universal_router: 0x23617e59a5925b2a4bf75d73ff6711cd0b29de85
- universal_router_keccak: 0x55e6b334152096d60367d7ab24241948b31e8d0e66adc8b81cba049a19f9d2ac
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- native_wrapped: 0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2
- Версия роутера 2.1.2, код 24380 байт
- Блок 26693301, хеш `0x3201f039d0c33e4a6e4ae3d5815fdd07f34e2715eb76a98539e8ca13984c016b`, время 1798031447 (finalized при записи)
- Узел: https://ethereum-rpc.publicnode.com (reth/v2.12.1-749867f/x86_64-unknown-linux-gnu) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк симуляции `0x696604d6cc65ecb13c46924646ea18739e02f11c` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 98, "eth_getCode": 3, "eth_simulateV1": 16}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.

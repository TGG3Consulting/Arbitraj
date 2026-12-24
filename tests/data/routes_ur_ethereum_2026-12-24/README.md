# Решение 617 — маршруты обычных пулов через Universal Router 2.1.2 · ethereum · 2026-12-24

- chainId: 1
- universal_router: 0x23617e59a5925b2a4bf75d73ff6711cd0b29de85
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- Блок 26699079, хеш `0xdbd7678a1923f5b10b431851c58a463a991a543ab4dc06dda60b5719cc8fce89` (finalized)
- Узел: https://ethereum-rpc.publicnode.com (reth/v2.12.1-749867f/x86_64-unknown-linux-gnu) — публичный; кошелёк симуляции `0xc100cd9e82af8d02314737f4b6078a8e1b9222d9` (адрес из хеша, ключа нет)
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 88, "eth_simulateV1": 12}
- Источник: `scripts/record_ur_routes.py`

routes.json — по строке на маршрут: шаги (пул, вход, выход, минимум = квотер), баланс-база проверки, срок, данные execute (input), итог одной eth_simulateV1; min_plus_one_status = 0 — тот же обмен с минимумом на единицу выше откатился. Сверка данных с ботом — tests/ur_routes_617.rs. Все запросы — raw_rpc.json.gz. Транзакций нет.

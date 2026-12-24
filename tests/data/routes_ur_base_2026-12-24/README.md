# Решение 617 — маршруты обычных пулов через Universal Router 2.1.2 · base · 2026-12-24

- chainId: 8453
- universal_router: 0xd6145b2d3f379919e8cdeda7b97e37c4b2ca9c40
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- Блок 74552828, хеш `0x05b8a975763f7738b064f7a08416c4c0ab332a766bf3b2029d3102a3fdb78248` (finalized)
- Узел: https://base-rpc.publicnode.com (reth/v2.8.1-2b20e42/x86_64-unknown-linux-gnu/base/v1.7.0) — публичный; кошелёк симуляции `0x5040dcee2893f8e847a35eada7474e2388ded54a` (адрес из хеша, ключа нет)
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 175, "eth_simulateV1": 12}
- Источник: `scripts/record_ur_routes.py`

routes.json — по строке на маршрут: шаги (пул, вход, выход, минимум = квотер), баланс-база проверки, срок, данные execute (input), итог одной eth_simulateV1; min_plus_one_status = 0 — тот же обмен с минимумом на единицу выше откатился. Сверка данных с ботом — tests/ur_routes_617.rs. Все запросы — raw_rpc.json.gz. Транзакций нет.

# Решение 584 — клетки нативного шага Universal Router · base · 2026-12-23

- chainId: 8453
- universal_router: 0xd6145b2d3f379919e8cdeda7b97e37c4b2ca9c40
- universal_router_keccak: 0x816c75fe7f6ccf8fe8b14825091e8dff301fe7ffd4b962f89b2981a747facc08
- permit2: 0x000000000022d473030f116ddee9f6b43ac78ba3
- native_wrapped: 0x4200000000000000000000000000000000000006
- Версия роутера 2.1.2, код 24380 байт
- Блок 74397209, хеш `0x638a913cbd46f224531fc2c69afc402a8577c1730fa71d57098c51fd4e32909a`, время 1798069817 (finalized при записи)
- Узел: https://base-rpc.publicnode.com (reth/v2.8.1-2b20e42/x86_64-unknown-linux-gnu/base/v1.7.0) — публичный; хеш блока сверяет сервер своим узлом (промпт, часть 2)
- Кошелёк симуляции `0x6db487fc8ce0936233d9632cd741ff148d93f246` (адрес из хеша, ключа нет), вход клетки 100000000000000000 wei обёртки
- Запросы: {"eth_chainId": 1, "web3_clientVersion": 1, "eth_getBlockByNumber": 2, "eth_call": 274, "eth_getCode": 3, "eth_simulateV1": 16}
- Источник: `scripts/record_native_ur_cells.py`

Каждая строка summary.json — одна eth_simulateV1 на этом блоке (validation false, подмена: балансы и разрешения кошелька — overrides.json): балансы до, квотеры, контроли above_step (минимум шага = квотер + 1) и above_check (BALANCE_CHECK_ERC20 на единицу выше), обмен с минимумом = квотер, балансы после. Клетки — tools/native_record/cells.py; данные обмена — calls.json (input), сверка с кодированием бота — tests/v4native_584_ur_record.rs. Пулы выбраны до симуляций, пропуски с причинами — pools.json. Правило приёмки — src/venues/bsc_dex/pools/v4_native_ur.rs judge. Все запросы и ответы — raw_rpc.json.gz, SHA-256 файлов — SHA256SUMS. Транзакций нет.

## Первая попытка — 14 из 16, набор переснят

Первая попытка (коммит 5c56265e1, блок 74391554) дала 14 клеток из 16: pay_next и recv_next пула POD / ETH
(0x7c84276e317f128b55bd270dbfba3ef94c84b984c124a1de7c4f72da90bfba45) — откат Error(string) 0x08c379a0 «SPL». Причина — сборщик, не роутер и не
нативный шаг: пул V3 POD / WETH 1 % почти пуст и исполняет вход частично, остаток входа попал в проверку баланса, поэтому контроль
above_check не откатился, прошёл и осушил пул V3; следующий вызов — сам обмен — встал на пределе цены. Тот же обмен без контроля above_check
проходит (проверено на base-rpc.publicnode.com, sentio, drpc, zan; критик повторил). pay_first, recv_first и path этого пула в первой попытке
прошли, в приёмке v7 (executor_v7_base_live_2026-12-23) он принят.

После неё отбор изменён (tools/native_record/cells.py v3_best): пул V3 клеток *_next берётся, только если по квотеру исполняет вход целиком
(sqrtPriceX96After не на пределе), — решение до симуляций; POD / ETH ушёл в пропуски (pools.json). Список кандидатов добран второй
сортировкой GeckoTerminal (native_candidates_base_2026-12-23.json), третьим стал TOSHI / ETH. Чего набор не показывает: на неполном V3 роутер
не откатывается, остаток входа не тратится — неполный обмен отсекает бот (math/swap_cl.rs walk, exec/precheck.rs hop).

Повтор: replay.json (sentio) — 287 из 289, два отличия — запросы подбора V3, на которых узел упёрся в свой предел газа; replay_2.json
(mainnet.base.org) — 289 из 289.

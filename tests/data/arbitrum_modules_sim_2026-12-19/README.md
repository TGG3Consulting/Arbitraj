# Симуляция модулей шага до развёртывания (решение 585 ч. 4, критика реализации п. 2)

tools/arbitrum_record/modules_sim.py, 19.12.2026, публичный узел https://arb1.arbitrum.io/rpc (только чтение;
eth_simulateV1 поверх головы, транзакций нет). Модули созданы в симуляции из contracts/out/newfam/*.json.
Итог: BrownFi (6 пар V2/V3) — quote = 0 (цена Pyth на цепи устарела, все пробы откатились), swap — откат «output»
модуля, вход кошелька цел; Nabla — swap откатился у Portal «RC:_executeSwap:ASSET_NOT_REGISTERED» (первые два актива
роутера), quoteSwapExactTokensForTokens — откат. Успешного обмена нет — тест успеха (tests/arbitrum_modules_sim.rs)
под «нет записи», запись своим узлом — часть 2 п. 25.

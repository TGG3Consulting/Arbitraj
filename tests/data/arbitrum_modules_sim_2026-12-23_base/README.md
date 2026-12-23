# Модуль Nabla до развёртывания — сеть Base, блок 74251465 (решение 585 ч. 4)

tools/arbitrum_record/modules_sim.py, 23.12.2026, только чтение (eth_simulateV1, транзакций в сеть нет). Модули созданы в
симуляции из contracts/out/newfam/*.json. Тест — tests/arbitrum_modules_sim.rs.

Узел — https://mainnet.base.org, команда — `--only nabla --net base --portal 0xd24d145f5E351de52934A7E1f8cF55b907E67fFF
--router 0x791Fee7b66ABeF59630943194aF17B029c6F487B --exps 1,2,3,4,5` (адреса — docs.nabla.fi, Base). Сеть другая потому,
что у Arbitrum торгуемой пары Nabla сейчас нет (папка без суффикса). Проверяется тот же байткод модуля и тот же ABI Portal.
- WETH → cbBTC (0,001; 0,0001; 0,00001 WETH) и cbBTC → WETH (0,00001 cbBTC) — успех: пришло ровно столько, сколько ответили
  `quote` модуля и квотер Portal; price update data пустое. Газ шага 415–428 тыс.
- Суммы больше — откат и обмена, и квотера (предел покрытия пула, переполнение).

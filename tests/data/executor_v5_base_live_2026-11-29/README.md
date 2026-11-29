# executor_v5_base_live_2026-11-29 — живая проверка ArbExecutor v5 на Base (eth_simulateV1, свой узел)

Только чтение: eth_call / eth_getLogs / eth_getCode / eth_getBalance / eth_simulateV1. Ничего не подписано и не отправлено, ключи не использовались. Скрипт — scripts/record_v5_chain_live.py (решения 400, 459).

## Параметры
- Код: contracts/out/ArbExecutor.bin-runtime (сборка v5, решение 488)
- chainId: 8453 (Base; запись судит кошельки только этой сети — TASKS T457-02)
- sha256 симулированного bin-runtime: 36643fab78603cb0ac92620dae73729bceb07b4bb44f04be74a16a5ef57150ab (совпал со строкой ArbExecutor.bin-runtime в ArbExecutor.sha256)
- H (блок симуляции и всех eth_call) = 63809354, время блока H = 1795952246, deadline = H.time + 600 = 1795952846; validation: false
- X (пустой адрес, на H: код 0x, баланс 0) = 0x9daedbf6284426947731167c6123dcd059ecbd1a
- W (кошелёк, --wallet или пустой адрес) = 0x101bc2540ad6c0023160354c27a48fd2a80889f0
- Подмена — X: code + слот 0 = W, слот 1 = wnative 0x4200000000000000000000000000000000000006; токены: баланс W = текущий + сумма входа, allowance(W, X) = 2^256−1 (слоты — slots.json)
- Выбор пулов — до симуляции, по квотеру на H (сумма — наибольшая из 10^(d+3)…10^(d−6) с выходом ≥ (1 − 3.0/100)·10·выход(сумма/10)); не больше 3 пулов на вид; пропуски — pools.json skipped
- x_left: ключ «usdt» — токен входа (а) (имя формата записи 17.11, live_row.rs), «coin» — второй токен
- Квотер (а) (quoter_out строки «a») — своя eth_simulateV1 [квотер] поверх H: тот же симулированный блок H + 1, что у покупки (sim_block_a = sim_block_quoter_a); квотер на H — quoter_out_h (не сравнивается; T477-01, решение 478). Квотер (б) — quoter_out_after_a (та же симуляция после (а); у Balancer V3 — своя [buy, квотер])

## Адреса
- Uniswap V4: PoolManager 0x498581ff718922c3f8e6a244956af099b2652b2b, V4Quoter 0xe1a6c5803e3c44368b171bd680c7d32dfc92ca47, StateView 0xa3c0c9b65bad0b08107aa264b0f3db444b867a71 (Initialize за 20000000 блоков до начала поиска; блок H взят после поиска — решение 460; без крючка, обе валюты ERC-20)
- Balancer V3: Vault 0xba1333333333a1ba1108e8412f11850a5c319ba9, Router 0x3f170631ed9821ca51a59d996ab095162438dc10 (пулы — запись balancer_v3.py + --bv3-pool + getPools() фабрик списков, не больше 40 пулов, которые бот берёт, — поле src в pools.json; hooks строки = 0 — у шага 23 класс только «без крючка», крючок пула — bv3_hook, вид — bv3_hook_kind: none / static / surge / mev, как pools/balancer_v3_hooks.rs; без крючка до 3, с крючком до 2 на вид; нет пула вида: static, mev)
- Fluid: резолвер не записывается (вид не судится правилом; scripts/record_v5_chain_live.py); LB v2.0: фабрика не записывается (вид не судится правилом; scripts/record_v5_chain_live.py), роутер не записывается (вид не судится правилом; scripts/record_v5_chain_live.py)
- Uniswap V3: фабрика не записывается (вид не судится правилом; scripts/record_v5_chain_live.py), QuoterV2 не записывается (вид не судится правилом; scripts/record_v5_chain_live.py), уровни —; Uniswap V2: фабрика не записывается (вид не судится правилом; scripts/record_v5_chain_live.py), комиссия — pips

## Счёт по видам (вердикт по классам — правило бота live_rule.rs; виды 0, 1, 22, 24 правило не судит)
- Вид 19, Uniswap V4: пулов 3; вызовов (а)/(б) 6, прошли 6, получено = квотер в том же состоянии 6, получено = кредит Swap 6, на исполнителе 0 — 6, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
- Вид 23, Balancer V3: пулов 4; вызовов (а)/(б) 8, прошли 8, получено = квотер в том же состоянии 8, получено = кредит Swap 8, на исполнителе 0 — 8, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
  - крючок none: пулов 3; вызовов (а)/(б) 6, прошли 6, получено = квотер в том же состоянии 6, получено = кредит Swap 6, на исполнителе 0 — 6, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
  - крючок static: нет пула
  - крючок surge: пулов 1; вызовов (а)/(б) 2, прошли 2, получено = квотер в том же состоянии 2, получено = кредит Swap 2, на исполнителе 0 — 2, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
  - крючок mev: нет пула
- Вид 22, Fluid DEX T1: НЕТ ПУЛОВ (НЕПРОВЕРЕН)
- Вид 24, LB v2.0: НЕТ ПУЛОВ (НЕПРОВЕРЕН)
- Вид 1, Uniswap V3: НЕТ ПУЛОВ (НЕПРОВЕРЕН)
- Вид 0, Uniswap V2: НЕТ ПУЛОВ (НЕПРОВЕРЕН)

## Файлы
- summary.json — по вызову: case, kind, pool_id, manager, pool_manager, hooks, token_in, token_out, amount_in, got, quoter_out ((а) — в той же симуляции), quoter_out_h ((а) — на H), sim_block_a, sim_block_quoter_a, quoter_out_after_a (у (б)), got_eq_swap_credit, x_left, status, revert, gas
- calls.json — по вызову: status, returnData, gasUsed, логи целиком, откат, x_left
- hooks_reject.json — откаты крючков V4 (пулы V4 с крючком не выбираются — пусто; откат пула Balancer V3 с крючком — необъяснённое: класс 23 у бота один)
- slots.json, pools.json (выбранные, пропущенные, ошибки симуляции), raw_rpc.json — все запросы

## SHA-256 файлов
dc16b9ee5158549881dbff3f1c9a0c27d904dd655260cbb230b6ed8ba9c78cc2  calls.json
4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945  hooks_reject.json
22c3f2cca9bd9dda485c5f8ef54c4eeeca0d4e5f4698c90e8d0cc39d856fb223  pools.json
169fb0184e0d79d048ddb38999e87fb559992820466a1520f4240ff2ada77ae5  raw_rpc.json
19e7ea05a944f12e8eae67821f7b26f640dbb844b3235da34e4a63cd0e46abc3  slots.json
52ab05fc3a14f323aee040b3c28a6e9bf5a68085140574a0a89e05a054e38a1f  summary.json

# executor_v6_live_2026-12-23 — живая проверка ArbExecutor v6 на Arbitrum One (eth_simulateV1, публичный узел https://arb1.arbitrum.io/rpc)

Только чтение: eth_call / eth_getLogs / eth_getCode / eth_getBalance / eth_simulateV1. Ничего не подписано и не отправлено, ключи не использовались. Скрипт — tools/arbitrum_record/exec_v67_live.py (решения 400, 459).

## Параметры
- Код: contracts/out/ArbExecutor.bin-runtime (сборка v6 (contracts/out/v6, модули: ArbExecutorV6Engine.bin-runtime))
- chainId: 42161 (Arbitrum One; запись судит кошельки только этой сети — TASKS T457-02)
- sha256 симулированного bin-runtime: f582c9cd8ba61f04d70daa01ea27c6110b84f990cb55e1f2dc4fe026f05f4d6b (совпал со строкой ArbExecutor.bin-runtime в ArbExecutor.sha256)
- Модуль ArbExecutorV6Engine.bin-runtime: 0x23c642e62465ba191a7ab647c39762b689814e24, SHA-256 runtime: 7f6a389fe56f0edbcc1c69e06f3828cbd47c64da6c5c2cd4f8d9c3e6d303e4d5. Слот 2 исполнителя = адрес модуля.
- H (блок симуляции и всех eth_call) = 536004137, время блока H = 1798037058, deadline = H.time + 600 = 1798037658; validation: false
- X (пустой адрес, на H: код 0x, баланс 0) = 0xc16f44b608bcab7f92d586a404ac10af79eaa2b6
- W (кошелёк, --wallet или пустой адрес) = 0xaafeeb06321902f2178bd525ecf3774be1e73d8c
- Подмена — X: code + слот 0 = W, слот 1 = wnative 0x82af49447d8a07e3bd95bd0d56f35241523fbab1; токены: баланс W = текущий + сумма входа, allowance(W, X) = 2^256−1 (слоты — slots.json)
- Выбор пулов — до симуляции, по квотеру на H (сумма — наибольшая из 10^(d+3)…10^(d−6) с выходом ≥ (1 − 3.0/100)·10·выход(сумма/10)); не больше 3 пулов на вид; пропуски — pools.json skipped
- x_left: ключ «usdt» — токен входа (а) (имя формата записи 17.11, live_row.rs), «coin» — второй токен
- Квотер (а) (quoter_out строки «a») — своя eth_simulateV1 [квотер] поверх H: тот же симулированный блок H + 1, что у покупки (sim_block_a = sim_block_quoter_a); квотер на H — quoter_out_h (не сравнивается; T477-01, решение 478). Квотер (б) — quoter_out_after_a (та же симуляция после (а); у Balancer V3 — своя [buy, квотер])

## Адреса
- Uniswap V4: PoolManager 0x360e68faccca8ca495c1b759fd9eee466db9fb32, V4Quoter 0x8928074ca1b241d8ec02815881c1af11e8bc5219, StateView 0x76fd297e2d437cd7f76d50f01afe6160f86e9990 (Initialize за 20000000 блоков до начала поиска; блок H взят после поиска — решение 460; без крючка, обе валюты ERC-20)
- Balancer V3: Vault 0xba1333333333a1ba1108e8412f11850a5c319ba9, Router 0xeaedc32a51c510d35ebc11088fd5ff2b47aacf2e (пулы — запись balancer_v3.py + --bv3-pool + getPools() фабрик списков, не больше 40 пулов, которые бот берёт, — поле src в pools.json; hooks строки = 0 — у шага 23 класс только «без крючка», крючок пула — bv3_hook, вид — bv3_hook_kind: none / static / surge / mev, как pools/balancer_v3_hooks.rs; без крючка до 3, с крючком до 2 на вид; нет пула вида: static, surge, mev)
- Fluid: резолвер 0x05bd8269a20c472b148246de20e6852091bf16ff; LB v2.0: фабрика 0x1886d09c9ade0c5db822d85d21678db67b6c2982, роутер 0x7bfd7192e76d950832c77bb412aae841049d8d9b
- Uniswap V3: фабрика 0x1f98431c8ad98523631ae4a59f267346ea31f984, QuoterV2 0x61ffe014ba17989e743c5f6cb21bf9697530b21e, уровни [500, 3000, 10000]; Uniswap V2: фабрика 0xf1d7cc64fb4452f05c498126312ebe29f30fbcf9, комиссия 3000 pips

## Счёт по видам (вердикт по классам — правило бота live_rule.rs; виды 0, 1, 22, 24 правило не судит)
- Вид 19, Uniswap V4: пулов 3; вызовов (а)/(б) 6, прошли 6, получено = квотер в том же состоянии 6, получено = кредит Swap 6, на исполнителе 0 — 6, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
- Вид 23, Balancer V3: НЕТ ПУЛОВ (НЕПРОВЕРЕН)
  - крючок none: нет пула
  - крючок static: нет пула
  - крючок surge: нет пула
  - крючок mev: нет пула
- Вид 22, Fluid DEX T1: пулов 3; вызовов (а)/(б) 6, прошли 6, получено = квотер в том же состоянии 6, получено = кредит Swap 0, на исполнителе 0 — 6, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
- Вид 24, LB v2.0: пулов 3; вызовов (а)/(б) 6, прошли 6, получено = квотер в том же состоянии 6, получено = кредит Swap 0, на исполнителе 0 — 6, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
- Вид 1, Uniswap V3: пулов 3; вызовов (а)/(б) 6, прошли 6, получено = квотер в том же состоянии 6, получено = кредит Swap 0, на исполнителе 0 — 6, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0
- Вид 0, Uniswap V2: пулов 1; вызовов (а)/(б) 2, прошли 2, получено = квотер в том же состоянии 2, получено = кредит Swap 0, на исполнителе 0 — 2, остаток не записан (balanceOf(X) не ответил, x_left_error) — 0

## Файлы
- summary.json — по вызову: case, kind, pool_id, manager, pool_manager, hooks, token_in, token_out, amount_in, got, quoter_out ((а) — в той же симуляции), quoter_out_h ((а) — на H), sim_block_a, sim_block_quoter_a, quoter_out_after_a (у (б)), got_eq_swap_credit, x_left, status, revert, gas
- calls.json — по вызову: status, returnData, gasUsed, логи целиком, откат, x_left
- hooks_reject.json — откаты крючков V4 (пулы V4 с крючком не выбираются — пусто; откат пула Balancer V3 с крючком — необъяснённое: класс 23 у бота один)
- slots.json, pools.json (выбранные, пропущенные, ошибки симуляции), raw_rpc.json.gz — все запросы (gzip)

## SHA-256 файлов
87787507a4d588f695e06d198e35b9e19bed41dad7068097d780d6f9fd8b9a18  calls.json
4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945  hooks_reject.json
7f01fe76f00aa2e38eb21d9f630c4dec0f25a7ba32d8cff5168dbd2583ff14d1  pools.json
124a291243e20d7503280b4946f38f752c1b334f32d402b63c268146d88ba9df  raw_rpc.json
88244e175b0829c1924f11deba39daaf1012dc0ab8fe4f1ef588a1d399999f03  slots.json
3aa2574f3b5377448d0fdbac3f8af9702890cb7e323d17f6415b024879e03dcc  summary.json

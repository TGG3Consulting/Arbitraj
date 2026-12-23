# venues/bsc_dex/exec/flash — контракт-заёмщик FlashCycle (решение 566)

Цикл DEX ↔ DEX на флеш-займе: заёмщик кошелька (contracts/FlashCycle.sol, артефакты contracts/out/flash/) берёт займ у
кредитора `dex_dex.lenders`, зовёт свой исполнитель ArbExecutor по шагам цикла, возвращает займ с комиссией и переводит
прибыль в базе кошельку; все токены шагов и натив выметаются кошельку. Развёртывание — только кнопкой человека.

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Допущенный заёмщик окружения (Ctx::borrower — запись кошелька, Б3), кредиторы настройки `dex_dex.lenders` (виды и номера Loan.kind — порядок констант FlashCycle.sol) |
| `abi.rs` | ABI заёмщика (flash, Loan, событие CycleDone) и чтения кредиторов для книги займа (доступно, комиссия — официальные интерфейсы протоколов) |
| `code.rs` | Артефакты заёмщика из репозитория (код создания, код в сети, раскладка) и сверка SHA-256 по FlashCycle.sha256 |
| `onchain.rs` | Сверка заёмщика в сети: код = артефакт, owner = кошелёк, исполнитель внутри = заёмщик.create(1) и его сверка; кэш-карта по кошельку (Н24), прогрев (Н5) |
| `deploy.rs` | Развёртывание заёмщика кошелька по подтверждению человека (оценка: газ, цена, стоимость, будущий адрес, SHA-256) |
| `deploy_gate.rs` | Запрет развёртывания в сети без записи живой симуляции flash_v1_<сеть>_live (tools/flash_record/flash_sim.py) |
| `exec_set.rs` | Решение 579, этап 4: коды исполнителя внутри заёмщика по версии — SHA-256 [фронт, доп. коды] (v5 — фронт; v6 — фронт и движок); запись принимается только при совпадении со своим полем executor_runtime_sha256. Единственная точка версий займа: v7 (решение 584) добавляет ветку [фронт, движок, модуль] |
| `records.rs` | Решение 579, этап 4: записи живой симуляции заёмщика по сетям, вшитые в сборку, — одна строка `rec!("flash_v1_<сеть>_live_<дата>_<метка>", "<SHA-256 summary.json>")` (вывод scripts/record_flash_sim.py); хеш сверяется при чтении, не совпал — запись не действует и названа в причине запрета |
| `records_tests.rs` | Т9 (проект 14.1 flash_sim_<сеть>): каждая вшитая запись выводится заново из своих сырых ответов узла raw_rpc.json (chainId, блок, проба eth_simulateV1 по кредитору: ok, CycleDone заёмщика, «чужой займ» Aave) и сверяется с кодом сборки |
| `records_cycle_tests.rs` | Записи `…_cycle`: займ → обмены через настоящие пулы → возврат; чистая прибыль со знаком, откаты без покрытия («repay») и при minProfit («profit») |
| `tip.rs` | Wrap::Flash — атомарные чаевые канала внутри займа (tipTo / tipWei, executeWithTip в колбэке) |

Кто вызывает: exec/{cycle_flash, cycle_flash_send, cycle_dry_flash, flash_fact, cycle_trade, variant_send, atomic_tip}.rs, quote/{flash_book, flash_pick, cycle_loan, cycle_bases, cycle_scan_uni}.rs, check/pass_cycle.rs, venue_flash.rs, resolve_cycle.rs.
Настройки: `dex_dex.lenders`, `dex.executor_deploy_version`; запись заёмщика — settings/accounts/edit_flash.rs.

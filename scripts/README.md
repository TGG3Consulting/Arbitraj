# scripts — служебные скрипты для сервера

| Файл | Что делает |
| --- | --- |
| `ledger_rollback.sh` | Решение 353: откат на версию до t158 — учёт ядра из ledger.sqlite обратно в arb.sqlite (бот остановлен; копии файлов до правки) |
| `ledger_reimport.sh` | Решение 353: повторный перенос после отката — убирает ledger.sqlite в сторону, следующий запуск переносит учёт из arb.sqlite заново |
| `record_base_dex_read_2026-11-28.py` | Аудит 28.11.2026: факты узла Base (секрет BASE_ARCHIVE_RPC, только чтение) — проверенные формы Nami, QuickSwap V4, Treble Spot по пулам; газ пачки слов TickLens PancakeSwap V3 0x72ab…2d38 и её деление пополам; хеши новых реализаций Nami → tests/data/base_dex_read_2026-11-28.json |
| `record_v5_chain_live.py` | T488-02: запись приёмки исполнителя v5 своим узлом Base (8453) или Ethereum (1) по правилу решения 400 — классы 19 Uniswap V4 и 23 Balancer V3 (пулы с крючками, которые бот берёт, — тоже), тем же кодом, что запись Arbitrum (tools/arbitrum_record/exec_v5_live.py, v4live_*.py); адреса — профили config/first_run_dex.json. Одна команда: `python3 scripts/record_v5_chain_live.py base --rpc http://127.0.0.1:8547`. Только чтение узла (eth_simulateV1), ничего не отправляет. Пишет tests/data/executor_v5_<сеть>_live_<дата>/ |

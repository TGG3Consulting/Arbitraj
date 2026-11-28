# scripts — служебные скрипты для сервера

| Файл | Что делает |
| --- | --- |
| `ledger_rollback.sh` | Решение 353: откат на версию до t158 — учёт ядра из ledger.sqlite обратно в arb.sqlite (бот остановлен; копии файлов до правки) |
| `ledger_reimport.sh` | Решение 353: повторный перенос после отката — убирает ledger.sqlite в сторону, следующий запуск переносит учёт из arb.sqlite заново |
| `record_base_dex_read_2026-11-28.py` | Аудит 28.11.2026: факты узла Base (секрет BASE_ARCHIVE_RPC, только чтение) — проверенные формы Nami, QuickSwap V4, Treble Spot по пулам; газ пачки слов TickLens PancakeSwap V3 0x72ab…2d38 и её деление пополам; хеши новых реализаций Nami → tests/data/base_dex_read_2026-11-28.json |

# scripts — служебные скрипты для сервера

| Файл | Что делает |
| --- | --- |
| `ledger_rollback.sh` | Решение 353: откат на версию до t158 — учёт ядра из ledger.sqlite обратно в arb.sqlite (бот остановлен; копии файлов до правки) |
| `ledger_reimport.sh` | Решение 353: повторный перенос после отката — убирает ledger.sqlite в сторону, следующий запуск переносит учёт из arb.sqlite заново |
| `record_base_dex_read_2026-11-28.py` | Аудит 28.11.2026: факты узла Base (секрет BASE_ARCHIVE_RPC, только чтение) — проверенные формы Nami, QuickSwap V4, Treble Spot по пулам; газ пачки слов TickLens PancakeSwap V3 0x72ab…2d38 и её деление пополам; хеши новых реализаций Nami → tests/data/base_dex_read_2026-11-28.json |
| `record_base_treble_shapes_2026-11-29.py` | 29.11.2026: полный реестр пулов Treble Spot и Treble V4 на Base (как record_treble_spot_registry.py) и по каждому пулу — шаги проверки формы pools/treble_spot.rs и pools/base_plugin_v1.rs, происхождение плагина, Sourcify (секрет BASE_ARCHIVE_RPC, только чтение) |
| `record_base_treble_legacy_plugins_2026-11-29.py` | 29.11.2026: пулы Treble Spot с AlgebraBasePluginV1 — привязка к defaultPluginFactory() (pluginByPool, код, комиссия, ферма) на свежем блоке |
| `record_base_alien_carbon_2026-11-29.py` | 29.11.2026: Alien Base Carbon — шаги pools/carbon.rs market() по всем парам VIRTUAL и DEGEN (реализация, version, слоты Pairs, pair(), стратегии) |
| `memebox_deployment_manifest.py` | Карточка CREATE MemeboxAdapter на Base (`ui/src/assets/memebox-base.json`) из сборки solc, сверка runtime с записью модуля и профилем memebox-base; работа CI memebox-card сравнивает её с файлом |
| `record_memebox_base_live_2026-11-29.py` | 29.11.2026: свежие свопы MemeboxAdapter (прямой вызов и шаг 29 V5) на пулах бота memebox-base@base, eth_simulateV1 — tests/data/memebox_base_live_2026-11-29.json |
| `record_v4_native_ur.py` | T-POOLS-V4-NATIVE-EXEC, этап 1: запись своим узлом пула Uniswap V4 с нативной монетой (Base / Ethereum) — ключ у PositionManager и путь Universal Router в обе стороны (SETTLE / TAKE с валютой 0x0), квотер, балансы, отрицательный контроль минимума; tests/data/v4_native_ur_<сеть>_<блок>/ |

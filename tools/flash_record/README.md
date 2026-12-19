# tools/flash_record — записи заёмщика FlashCycle (решение 566)

| Файл | Что делает |
|---|---|
| `flash_sim.py` | Живая симуляция заёмщика FlashCycle на свежем блоке своего узла по каждому кредитору `dex_dex.lenders` (eth_simulateV1 с подменой кода заёмщика и исполнителя, только чтение, без ключей) + чтения книги займа. Пишет `tests/data/flash_v1_<сеть>_live_<дата>/` (`summary.json`, `lenders.json`, `raw_rpc.json`). `summary.json` вшивается в `exec/flash/deploy_gate.rs` (RECORDS): без принятого кредитора развёртывание заёмщика в сети закрыто, у живого цикла берутся только принятые кредиторы (review-1: Aave и Morpho — обязательно до первой отправки). |
| `lender_probe.py` | Суд С-7-2: для «Проверить подключение» кредиторов (venues/bsc_dex/venue_lenders.rs) — вызовы-признаки видов uniswap_v4 `protocolFeeController()`, morpho_blue `feeRecipient()`, pancake_infinity `getUnsettledDeltasCount()` и один отрицательный ответ на сеть (признак aave_v3 по адресу PoolManager V4); зовёт flash_sim.py, пишется в `lenders.json` (`books[]`, `negative`) |

Запуск на сервере — через `scripts/record_flash_sim.py` (решение 579, этап 4): белый список методов чтения, предел запросов в секунду, sha256 файлов и готовая строка RECORDS `rec!("<каталог>", "<sha256 summary.json>")` для `venues/bsc_dex/exec/flash/records.rs`. Каталог записи кладётся в tests/data целиком (summary.json, lenders.json, raw_rpc.json) — по нему идут тесты Т9 (records_tests.rs, quote/flash_book_rec.rs).

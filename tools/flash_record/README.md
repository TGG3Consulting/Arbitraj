# tools/flash_record — записи заёмщика FlashCycle (решение 566)

| Файл | Что делает |
|---|---|
| `flash_sim.py` | Живая симуляция заёмщика FlashCycle на свежем блоке своего узла по каждому кредитору `dex_dex.lenders` (eth_simulateV1 с подменой кода заёмщика и исполнителя, только чтение, без ключей) + чтения книги займа. Пишет `tests/data/flash_v1_<сеть>_live_<дата>/` (`summary.json`, `lenders.json`, `raw_rpc.json`). `summary.json` вшивается в `exec/flash/deploy_gate.rs` (RECORDS): без принятого кредитора развёртывание заёмщика в сети закрыто, у живого цикла берутся только принятые кредиторы (review-1: Aave и Morpho — обязательно до первой отправки). |

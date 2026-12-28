# workflows — CI

`ci.yml` — на каждый PR и пуш в `main`: `cargo fmt --check`, `cargo clippy -D warnings`, сборка, тесты.

`linux.yml` — сборка для Linux (сервер), запуск вручную.

`windows.yml` — сборка для Windows одним архивом «arb-windows».

`tests.yml` — полный прогон тестов параллельными частями (8 частей + clippy) на машинах GitHub: на пуш в ветки
`test/**` и вручную. Ветки `test/**` служат только для прогона, никуда не сливаются.

`record-mids-bsc.yml` — решение 750: запись трёх пулов случая SPCXB и сделок в eth_simulateV1 на публичном узле BSC, только чтение.

`mids-bench.yml` — решение 750: скорость расчёта маршрута и сборки доли до и после, пуш в `test/mids-750-bench` или вручную.

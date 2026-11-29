# Исполнитель ArbExecutor v5 на EVM — записи EVM-теста сборки v5 (T488-03), 28.11.2026

Пишет `contracts/evmtest/run.mjs` (EVM ethereumjs, хардфорк Cancun). Это не запись сети: пулы созданы в тесте из
официального кода протоколов (vendor-копии, хеши — `contracts/evmtest/vendor/SHA256SUMS`).

- `v5_steps.json` — шаги v5 на коде `contracts/out/ArbExecutor.bin-runtime` байт в байт (сборка v5, решение 488:
  via-IR, runs 1, revertStrings strip; SHA-256 bin-runtime 36643fab…17cd): `aero_basic` (26, без пошлины MEV и с ней —
  поле gas_price / base_fee), `balancer_v3_buf` (27), `curve_eth` (28), `basin` (29), `wombat` (30), `shell` (31). У
  каждого случая: пул, токены, data шага, amount_in, got (= котировке пула и событию пула — проверки сценария), gas.
- `singleton_steps.json`, `v4_steps.json` — те же сценарии и формат, что `tests/data/executor_v4_evm_2026-11-20/`, но на
  сборке v5 с текстами откатов (`world.mjs` v2: тот же `ArbExecutor.sol` и настройки build.mjs, только revertStrings
  по умолчанию). Ключи, data, amount_in и got совпадают с записью v4; отличается gas.

Записи v3 (`executor_v3_evm_2026-11-17`) и v4 (`executor_v4_evm_2026-11-20`) с T488-03 не перезаписываются. Тестами бота
пока не читаются; CI (`.github/workflows/tests.yml`, задача executor-evm) проверяет, что прогон `run.mjs` их не меняет.

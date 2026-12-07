# Исполнитель v5 в сетях Base и Ethereum — факты кода (T488-02, T488-03), 28.11.2026

Основа — f9c83908 (claude/settle-all). Только факты кода и записей репозитория; живые настройки бота и узлы не читались.

## 1. Какие пути исполнения какие маршруты берут (код одинаков для bsc_dex / base_dex / eth_dex)

Выбор — `exec/trade.rs` run / by_whom:

| Маршрут | Путь | Исполнитель |
| --- | --- | --- |
| CEX↔DEX, RouteMode::Direct (одна доля) | `trade_direct` — Universal Router своей DEX или свой «прямой модуль» семейства (solidly_direct, vista, frax, white, ekubo_v2 …) | нет |
| CEX↔DEX, RouteMode::Smart | `trade_smart` — один execute Universal Router PancakeSwap | нет |
| Граф (RouteMode::Graph), форма Direct (`quote/graph_exec.rs graph_form`: один хоп, семейство tradable со своим UR / прямым модулем) | `trade_direct` | нет |
| Граф, форма OneUr (все хопы — один UR) | `trade_smart` | нет |
| Граф, форма Bundle (хоп семейства без своего пути: tradable = false, или разные роутеры) | `executor::takes` → `exec/executor/trade.rs` одной транзакцией; иначе бандл свопов (`bundle_trade`) | да, если у кошелька задан исполнитель, каждый хоп — вид шага исполнителя (`exec_kind::via_executor`, `entry::route_fits`) и правило `bundle_first` не выбрало бандл |
| Цикл DEX↔DEX | `exec/cycle_gate.rs`: исполнитель (все шаги — его виды) → иначе бандл через Universal Router | да, предпочтительно |

Хоп семейства с tradable = false (у него нет своего роутера в боте) в графе и цикле исполняется только исполнителем; без
исполнителя такой маршрут — сигнал без сделки.

## 2. Семейства, которым нужен исполнитель v5 (`pools/exec_callback.rs since`)

Шаги только с v5: AERO_BASIC (26), ELASTIC (Kyber Elastic V5, HorizonDEX), BALANCER_V3_BUF (27), CURVE_ETH (28), BASIN (29 —
шаг вызова модуля, его же используют ammalgam_dlex, empire_module, integral_size_v5, degenswap_module, safeswap_trade_module,
surge_v5, dagrow_v5, defiplaza_*, temple_v5, candyswap_module, bunnyswap_module, memebox_v5, basin_well, fraxswap_twamm_v5,
oasisswap_v2_v5, ethervista_v5 — `pools/exec_kind.rs`), WOMBAT (30), SHELL (31). У кошелька с исполнителем ниже v5 такие
шаги не строятся: `step_absent` — причина «нужен исполнитель v5».

Base (профили `config/first_run_dex.json`, `docs/BASE_ETHEREUM_SETTINGS.md`):
- **Aerodrome basic** (`aero-stable-base`, `aero-volatile-base`, вид aero_basic, tradable = false): у исполнителя v1–v4 —
  шаг SOLIDLY, пулы с пошлиной MEV > 0 отсекаются (`pools/aero_mev.rs`, `exec/solidly_gate.rs`); у v5 — шаг AERO_BASIC,
  пошлина исполняется. Без исполнителя — не исполняется (кроме своих прямых модулей — их у aero_basic нет).
- **Aerodrome Slipstream** (`aerodrome-slipstream*`, `aero-slipstream-base`): вид шага V3 (есть с v1); у
  `aerodrome-slipstream-early` ещё свой Universal Router (dex.universal_router). v5 не нужен.
- **Aerodrome classic** (`aerodrome-base`, solidly_v2): шаг SOLIDLY (с v1). v5 не нужен.
- **Balancer V3** (`balancer-v3-base`): шаг BALANCER_V3 (23, с v4); сторона пары через буфер ERC4626 — BALANCER_V3_BUF (27,
  только v5). Оба — класс 23 правила решения 400; в записи Base вида 23 нет (см. п. 3). Проба пула через исполнитель
  (`pool_pass`, решение 401) Balancer V3 не проверяет (`check/pass_cycle.rs` — только шаги менеджеров singleton), своего
  роутера у balancer_v3 нет (tradable = false) — **Balancer V3 в Base и Ethereum сейчас не исполняется совсем**.
- **Curve** (`curve-base`, curve_stableswap_ng): шаг CURVE (с v1); пул с нативным ETH — CURVE_ETH (только v5).
- **Wombat** (`wombat-exchange`), **HorizonDEX** (`horizondex-base`, kyber_elastic_v5), модули BunnySwap / CandySwap
  (шаг BASIN): tradable = false и шаг только v5 — без исполнителя v5 не исполняются совсем.

## 3. Запись приёмки (решения 400, 461) и разрешение развёртывания

- Записи — `exec/executor/live_record.rs SOURCES`, ключ (версия, chainId). Для v5 есть: 42161 (свой узел, 21.11), 56 (23.11),
  **8453 и 1 — `tests/data/executor_v5_base_2026-11-26`, `executor_v5_ethereum_2026-11-26`** (публичные RPC
  base-rpc.publicnode.com / eth.drpc.org, `scripts/record_v4_chain_executor.py`, только Uniswap V4 без крючка, 2 пула).
- Правило (`live_rule.rs`) судит только классы шагов менеджеров: 19 / 20 / 21 / 23 (`live_class.rs CLASSES`). Шаги 26–31
  классами не являются (`live_proof.rs number` → None): записи для них не требуется, допуск — по версии исполнителя.
- В summary.json записей 8453 и 1 — только вид 19 (по 4 строки), строки «нет пулов» вида 23 нет. Шапка live_record.rs
  записи Base / Ethereum не называла — дописана.
- Итог записей 8453 и 1 (тест `tests/bsc_dex_executor_v5_live.rs base_and_ethereum_only_accept_measured_v4_class`): принят
  ровно класс 19 без крючка (2 из 2 пулов). `deploy_gate::refusal_for` открывает развёртывание, если принят хотя бы один
  класс, — **кнопка «Развернуть исполнитель» для v5 в сетях Base и Ethereum открыта** (текущая сборка — v5,
  `code::current_version`). Не приняты: 19 с крючком (правило не принимает никогда), 23 Balancer V3 (пулов в записи нет).
- **Обновление 29.11.2026 (решение 494):** строка SOURCES (v5, 8453) — `tests/data/executor_v5_base_live_2026-11-29` (свой узел, `scripts/record_v5_chain_live.py`); приняты 19 без крючка (3 из 3) и 23 Balancer V3 (4 из 4) — Balancer V3 в Base исполняется исполнителем v5. Ethereum — по-прежнему запись 26.11 (только 19).
- Формат записи (как v4 Arbitrum): README со строками «- chainId: N» и «sha256 симулированного bin-runtime: <sha>» (sha =
  `contracts/out/ArbExecutor.sha256`), summary.json (строки case a / b: status, got, quoter_out / quoter_out_after_a,
  got_eq_swap_credit, x_left, chain_id), hooks_reject.json. Инструмент Arbitrum — `tools/arbitrum_record/exec_v5_live.py`
  (eth_simulateV1 своего узла, код исполнителя подменой состояния на пустой адрес).

## 4. Версия у кошелька base_dex

Шаги 26–31 и ELASTIC строятся только у кошелька, чей исполнитель сверен как v5 (`exec_callback::step_missing`,
`onchain.rs` — версия по коду в сети). Какой исполнитель стоит у base_dex сейчас — живая настройка бота, в репозитории её
нет. Развернуть можно текущую сборку v5 (п. 3).

## 5. Что сделано в T488-03 / T488-02

- EVM-сценарии шагов 26–31 с официальным кодом протоколов — `contracts/evmtest/{aero_basic, balancerv3_buf, curve_eth, basin,
  wombat, shell}.mjs`, подключены к `run.mjs` (586 проверок); `run.mjs` до этого падал на п. 1 (сборка v5 — runs 1 и strip,
  world.mjs собирал с runs 200).
- `scripts/record_v5_chain_live.py base|ethereum --rpc …` — запись классов 19 и 23 своим узлом той же логикой, что
  Arbitrum. Чтобы бот судил по ней, папку ставят в SOURCES вместо записи 2026-11-26 этой сети.

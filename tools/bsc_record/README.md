# tools/bsc_record — запись ответов своего узла BSC для тестов

### Приёмка ArbExecutor V5 для chainId 56

Из корня репозитория запустить на машине с доступом к узлу BSC:

```sh
python3 -B tools/bsc_record/exec_v5_bsc.py --rpc http://127.0.0.1:8545
```

Скрипт записывает ответы RPC в новую папку `tests/data/executor_v5_bsc_live_<дата блока UTC>`. Путь можно задать
через `--out`. Он выполняет `eth_simulateV1` поверх одного блока с кодом V5, без подписей и транзакций.
Кандидаты фиксированы заранее — по три известных пула Uniswap V4 и PancakeSwap Infinity CL без крючка из
приёмки BSC от 17.11. Для отдельного семейства передать `--kind 19` или `--kind 20`. Открытие классов определяет
обычное правило `live_rule::judge` по двум сторонам обмена на каждом доказанном пуле. Для фактического допуска
папка и регистрация пары V5/56 включаются в одну сборку.

### Запись THENA Fusion

Только чтение узла (eth_call, eth_getCode, web3_sha3), транзакций, ключей и подписей нет. Нужен Python 3.8+
(стандартная библиотека; HTTP — `tools/arbitrum_record/stdhttp.py`, `pip` не нужен). Вопросов в процессе нет; последняя
строка — «Архив для отправки: …zip» — этот zip прислать.

| Скрипт | Решение | Что пишет | Тест |
| --- | --- | --- | --- |
| `thena_fusion.py` | 461, ревью t235 (T461-06) | THENA Fusion (вид thena_fusion): каждый пул на своём свежем блоке — состояние, код и keccak, слова битмапа в двух толкованиях (сырое tick >> 8 — как бот; сжатое на tickSpacing — как AlgebraV1), ticks(), котировки виртуального квотера бота и Quoter THENA на суммах в обе стороны; poolDeployer фабрики, CREATE2, ответы Sourcify — `tests/data/bsc_thena_fusion_<дата>/` | `tests/bsc_thena_fusion_row_live.rs` |
| `rec_rpc.py` | ревью t235 | JSON-RPC узла: вызов, пачка (batch), keccak256 / селекторы через web3_sha3 — модуль `thena_fusion.py`, запускать не нужно | — |
| `dexdex_universe.py` | 563 (этапы 2–2г DEX ↔ DEX) | Вселенная пулов сети на одном блоке своего узла: allPairsLength и allPairs фабрики V2, getReserves, token0/token1, getPair хабов (волна 0); --created — логи событий создания видов; --registry / --state — перечисление по состоянию и состояние синглтонов (команды — в журналах этапов и памятке релиза docs/notes/release-dexdex-2026-12-18.md) | tests/dexdex_universe*.rs |

## thena_fusion.py

Из корня репозитория:

- Linux: `python3 tools/bsc_record/thena_fusion.py --rpc http://127.0.0.1:8545`
- Windows: `py tools\bsc_record\thena_fusion.py --rpc http://127.0.0.1:8545`

Адреса — официальная таблица контрактов THENA (docs.thena.fi/thena/official-links, «List of smart contracts»):
AlgebraFactory `0x306F06C147f064A010530292A1EB6737c3e378e4`, Quoter `0xeA68020D6A9532EeC42D4dB0f92B83580c39b2cA`.
Пулы — страницы GeckoTerminal `thena-fusion` (`--gecko-pages`, по умолчанию 3; `--gecko-pools`, по умолчанию 60;
id `thena-fusion-bsc` GeckoTerminal не знает — запись 20.11) и/или `--pool 0x…`. Сжатых слов битмапа — `--words`
(8), сырых — `--raw-words` (1). Ещё пишутся данные оракула динамической комиссии (оператор, feeConfig, точки оракула,
getFee / getAverages / getTimepoints от имени пула на время блока + 0 / 1 / 3 с) и котировки на время блока + 1 и + 3 с
(t237, решение 463 ветки BSC, задача T463-02); повтор T237-02 — ещё слово хранилища пула slot 3 (liquidity |
volumePerLiquidityInBlock), точки оракула index + 2 и 0, начало окна на время блока + 0 / + 1 (oracle.starts).
Нужен доступ в интернет к api.geckoterminal.com (до записи блоков) и sourcify.dev (после; сбой Sourcify запись не
останавливает). Узел с короткой историей состояния: каждый пул читается тремя пачками на голове, взятой перед пулом.

Решение 487: сеть — параметрами `--chain-id` (56), `--name` (папка записи), `--gecko-network` (bsc), `--pair-token`
(поиск пулов poolByPair фабрики), `--heads` (времена последних блоков — heads.json), `--quoter ""` (без официального
квотера); общий ход записи — `thena_fusion_run.py`. Ход и формат записи BSC прежние (версия скрипта t237 с oracle /
slot 3 — та, что сделала tests/data/bsc_thena_fusion_2026-11-20_slot3). Zyberswap V3 (Arbitrum) —
`tools/arbitrum_record/zyberswap_v3.py`.

### Балансы кошелька: пропуск сбойного токена (решение 568)

`balances_skip.py` — только чтение (eth_chainId, eth_getBlockByNumber, eth_getCode, eth_call, web3_sha3), кошелёк бота
не нужен (владелец — `--owner`, по умолчанию 0x…dEaD). На одном блоке: код токенов, aggregate3 Multicall3 точно как бот
(getEthBalance первым, balanceOf токенов), тот же aggregate3 с откатом газа, отдельные balanceOf и decimals() каждого
токена. Токены по умолчанию — живой случай Ethereum (TRBOLD, SENSO, ASTRADAOOLD) + контроль USDT + проба отката —
сам Multicall3. Из корня репозитория на машине с узлом Ethereum:

```sh
python3 tools/bsc_record/balances_skip.py --rpc http://127.0.0.1:8545
```

Пишет `tests/data/balances_skip/record.json` (тест `tests/balances_skip.rs`, live_record — снять `#[ignore]`).

## Граница цены покупки (решение 591)

`buy_bound_591.py` — только чтение, без ключей, условный кошелёк, один закреплённый блок: откат ПОКУПКИ по минимуму выхода
(Universal Router, исполнители v5 и v6, роутеры V2 и V3; eth_simulateV1 и eth_estimateGas) и данные для собранного плана BNB
(вход обмена, газ, открытый стакан BingX). Подходит публичный узел с eth_simulateV1.

```sh
python3 tools/bsc_record/buy_bound_591.py --rpc https://bsc-rpc.publicnode.com --out tests/data/buy_bound_591
```

## Откат продажи по минимуму (решение 607)

`sell_min_607.py` — так же только чтение: откат ПРОДАЖИ по минимуму выхода у Universal Router (минимум шага, проверка баланса;
для сравнения — вышедший срок) и исполнителей v5, v6, v7. `--v7` — папка записи v7, если её нет в tests/data ветки.

```sh
python3 tools/bsc_record/sell_min_607.py --rpc https://bsc-rpc.publicnode.com --out tests/data/exit_min_607
```

## Откат в error.data и налог продажи (решения 607–609, 614)

`revert_data_608.py` — продажа выхода через Universal Router: минимум, замер с остатками до и после, вышедший срок, Permit2 (BSC — BELDEX,
Ethereum — Ether, smars — монета с налогом, partial — V3 берёт не весь вход). `exit_sale_614.py` — продажи через исполнитель по пулу на вид шага, с
остатками монеты вокруг. Обе — только чтение, без ключей, условный кошелёк, один закреплённый блок.

```sh
for n in bsc smars partial; do python3 tools/bsc_record/revert_data_608.py --net $n --rpc https://bsc-rpc.publicnode.com --out tests/data/revert_data_608; done
python3 tools/bsc_record/revert_data_608.py --net ethereum --rpc https://ethereum-rpc.publicnode.com --out tests/data/revert_data_608
python3 tools/bsc_record/exit_sale_614.py --net bsc --rpc https://bsc-rpc.publicnode.com --out tests/data/exit_sale_614
python3 tools/bsc_record/exit_sale_614.py --net arbitrum --rpc URL --out tests/data/exit_sale_614
python3 tools/bsc_record/exit_sale_614.py --net base --rpc URL --out tests/data/exit_sale_614
```

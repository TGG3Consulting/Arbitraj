# Прогон «до/после» по сырому журналу бирж: фильтр монет и сигнал биржа ↔ биржа

Решение владельца 04.12.2026. Программа `raw_replay` (src/bin/raw_replay.rs, код — src/replay/raw_*.rs). Код бота не
менялся: все нужные функции адаптеров уже `pub` (правок видимости нет); добавлен только модуль `replay` в src/lib.rs.

## Запуск на сервере (только КОПИИ, только чтение)

```sh
mkdir -p /tmp/rr && cp -r <data>/raw/bingx <data>/raw/mexc /tmp/rr/        # копия журнала (открытые файлы — тоже можно: читаются до обрыва)
cp <data>/arb.sqlite /tmp/rr/settings.sqlite                                 # копия базы настроек (settings + settings_history)
./raw_replay run --raw /tmp/rr --settings /tmp/rr/settings.sqlite --out /tmp/rr/before.jsonl \
    --venues bingx,mexc [--from <unix мс>] [--to <unix мс>]
# другая сборка — тот же вход:
./raw_replay run ... --out /tmp/rr/after.jsonl
./raw_replay compare /tmp/rr/before.jsonl /tmp/rr/after.jsonl [--show 50]   # «совпало N / не совпало M», код 1 при расхождении
```

Если база в режиме WAL — копировать вместе с `arb.sqlite-wal` (или `sqlite3 arb.sqlite ".backup /tmp/rr/settings.sqlite"`).
Файл результата внутри git-репозитория программа не пишет. Временные базы настроек — в системной temp, удаляются в конце.

## Что в результате (JSON lines, детерминированно — два прогона одного входа байт в байт)

- `{"k":"no_input",…}` — постоянный список входов, которых в журнале бирж нет (ниже), и биржи без разборщика.
- `{"k":"filter","t",coin,ticker,pass,dirs,why}` — монета сменила вердикт фильтра (первый вердикт — тоже): `pass` —
  есть направления биржа → биржа, `why` — причины (Exclusion по биржам, решения 118/214/249, ручная отметка).
- `{"k":"signal","t",id,ticker,buy,sell,state,why,spread_pct,fees_pct,sigma_buy,sigma_sell}` — направление сменило
  состояние фильтра шума (Below / Holding / Candidate / Anomaly / NoPrice / NotConfigured…); σ — у Candidate.
- `{"k":"no_input_seen",what,count}` — пометки по ходу (стакан до справочника пар, кадр изменений MEXC и т. п.).
- `{"k":"summary",lines,broken_files,fees}`.

compare сопоставляет строки по ключу (filter: t+монета, signal: t+направление) и печатает только ключи — без сумм и цен.

## Что воспроизводится и как

| Что | Чем | Точность |
| --- | --- | --- |
| Справочник пар BingX | bingx/symbols.rs parse_list, Symbols::load, pairs.rs Snapshot::build/event | точно; кроме venue.ignore_deprecated_qty (symbols_qty не подключён — minQty как ответил BingX; на фильтр не влияет) |
| Справочник пар MEXC | mexc/symbols_parse.rs self_symbols + parse_list, pairs.rs build(venue.order_type) | точно; loaded_at — t последнего из двух ответов |
| Сети, адреса, ввод/вывод | bingx/wallet.rs, mexc/networks_parse.rs parse_networks (своя сеть — venue.bsc_network) | точно для BSC; ответ одной монеты сливается по тикеру (приблизительно) |
| Стаканы | bingx/depth.rs parse; mexc/depth.rs parse_text/parse_binary (hex при raw.book_frames) | точно для BingX и частичного стакана MEXC; received_at = t строки |
| Фильтр монет | core/registry_build.rs build, presence.rs, pairs_fresh.rs, cex_link.rs on/deny_pairs, blacklist.rs manual | точно при условиях «нет входа» ниже |
| Котировка стороны | gateway/frozen.rs FrozenBook::price | та же формула; план комиссии — копия book.rs адаптеров |
| Объём сравнения и % комиссий | money.max_per_trade_usd (venue_dir::rule), формула prices.rs fee_usdt/quoted_prices | повтор приватной формулы; signal.probe_usd задан — «не воспроизводится» |
| Фильтр шума | core/signal.rs Signals::update, Params::read | приблизительно: пересчёт на каждом кадре стакана, у бота — по очереди тиков (число обновлений и моменты отличаются) |
| σ | core/vol.rs Volatility sample/sigma | **σ приблизительно**: замеры на других моментах (см. выше) |
| Свежесть стакана | feed.stale_after_ms, venue.book_stale_ms по t строк | приблизительно: нет подтверждения тихой пары и обрывов |

## Нет входа (в журнале бирж не записано — не подменяется)

| Чего нет | Где в коде бота | Как в прогоне |
| --- | --- | --- |
| Замер налога перевода (проверка налогов DEX) | core/rebuild_blacklist.rs:42-47, core/transfer_tax.rs:50 | замера нет: без cex_cex.untaxed_ok = да направлений нет (как у бота без замера) |
| Блок чёрного списка по налогам DEX | core/rebuild_blacklist.rs:57-65, core/blacklist.rs:86 | монета без блока по налогам (строка no_input) |
| Пара ответа ставки комиссии (путь без параметров) | venues/bingx/fees.rs:169-176, venues/mexc/fees.rs:118-124 | ставка известна, только если все ответы биржи одинаковы; иначе — «нет входа» вместо цены |
| Подтверждение тихой пары, стакан REST сторожа (t79) | venues/bingx/book.rs:121-160, book_rest.rs, core/feed_rest_book.rs | не учитывается |
| Снимок /api/v3/depth для стакана изменений MEXC (решение 420) | venues/mexc/fast_book.rs, fast_snap.rs:74-107 | кадр изменений — пометка «нет входа», стакан не строится |
| Обрыв соединения (Invalidated) | venues/bingx/ws.rs, core/market_state.rs | не учитывается (свежесть — по тишине соединения) |
| Нативная монета/обёртка (решение 62), сети кроме BSC | core/net_chain.rs:66-103, core/registry_native.rs | не учитывается |
| Биржи, кроме BingX и MEXC | — | строка no_input «разбор этой биржи в прогоне не сделан» |

## Чем проверено

| Проверяется прогоном на живых данных | ПРОВЕРЕНО ТОЛЬКО ТЕСТАМИ, ТЕОРЕТИЧЕСКИ | не проверено ничем |
| --- | --- | --- |
| пока ничего — прогон на копии raw сервера не делался | чтение zstd и слияние, настройки на момент (история), фильтр BingX+MEXC на записанных ответах 2026-11-21 (NoSpotBook, PairNotTrading), детерминированность, compare — tests/raw_replay.rs | появление сигнала (Candidate) на реальной ленте двух бирж — записанных кадров двух бирж по одной монете в репозитории нет; частичный стакан MEXC из hex; совпадение σ с боем; объём raw сервера (память — один файл на биржу) |

Следующий шаг: прогнать на копии raw сервера текущей сборкой дважды (детерминированность на живых данных) и сверить
вердикты фильтра с экраном «Монеты» на тот же момент.

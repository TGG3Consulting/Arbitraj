# venues/mexc — адаптер MEXC (спот, API v3)

Реализует контракт `gateway/contract.rs` (решение 107). Всё — только по официальной документации MEXC; разбор
документации и сверка с багами BingX — `docs/notes/mexc-analysis.md`.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://www.mexc.com/api-docs/spot-v3/introduction | Основная документация: подпись, лимиты, эндпоинты, коды ошибок |
| https://github.com/mexcdevelop/websocket-proto | Схемы protobuf WebSocket (`PushDataV3ApiWrapper`, `PublicLimitDepthsV3Api`, `PrivateAccountV3Api`) |
| https://github.com/mexcdevelop/apidocs | Исходник документации v3 (сверка расхождений) |

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки площадки, секреты, HTTP, журнал, сырые сообщения; символ пары `CAKEUSDT` |
| `delist.rs` | Решение 226: делистинги — пары с venue.quote_asset и признаком риска в GET /api/v3/exchangeInfo: `status` 2 / 3, `tradeSideType` 3 / 4 — запись без времени, монета на MEXC не торгуется; `st` = true (метка ST; живой случай ASS 08.11) — запись с признаком st, блок только при delist.st_block = да (уточнение 08.11). /api/v3/symbol/offline (только снятые) и /api/v3/announcements (спотовых делистингов за 19 суток нет, «ST Warning» = метка st) не используются |
| `rest.rs` | REST: подпись HMAC SHA256 по строке запроса, ключ в `X-MEXC-APIKEY`, все параметры в строке запроса; recvWindow < 60000 |
| `settle_order.rs` | Расчётный круг USDC Base: символ заявки = символ пары `asset/quote` из exchangeInfo (`matches`); окончательный ордер только GET `/api/v3/order` по `orderId` / `origClientOrderId` (`inspect`). Флаги круга в `mod.rs`: ордер, вывод и зачисление на торговый счёт — да. Зачисление — по решению Тиграна 28.11.2026: в аккаунте выбран Spot (счёт депозита Spot/Futures выбирается в аккаунте, через API не читается — справка https://www.mexc.com/support/articles/17827791509026); выбор Futures ломает круг — флаг тогда вернуть в false |
| `resolve.rs` | Решение 231: исход операции «неизвестен» по «чем найти» из ошибки — ордер по своему ID / ID ордера (те же запрос, отмена и доведение, что у постановки); вывод — по своему ID в истории выводов, без него — по номеру перевода (решение 624) |
| `history.rs` | История выводов: последние 7 дней или окнами по 7 дней (не глубже 90); поиск по `withdrawOrderId` и по номеру перевода (решения 118, 624) |
| `ip_weight.rs` | Тигран 09.11 (согласовано): свой ограничитель веса публичных REST-запросов — скользящее окно 10 с документации, ОТДЕЛЬНОЕ НА КАЖДЫЙ ПУТЬ (29.11.2026: «Each endpoint with IP limits has an independent 300 every 10 second limit.», general-info): сумма веса запросов к пути (depth 3, exchangeInfo 25, ticker/price 10) не больше `venue.public_ip_weight_10s`; путь сделки (Trade, котировка для исполнения, терпение ручной работы) не ждёт, но учитывается; фон ждёт места в окне своего пути; коридор цены (slot_optional) не ждёт и сверх бюджета не идёт. Не задана — ограничителя нет |
| `reply.rs` | Разбор ответа: 418/429 → `RateLimited` по статусу, 403 → WAF, `code` ≠ 0/200 — ошибка (и без `msg`); пауза по `Retry-After` (решение 118) |
| `errors.rs` | Коды ошибок MEXC → единые коды шлюза (429 → лимит; 700003/10073 → «часы»; 30035/60005 → права; 11444 у ордера/вывода → отказ). Отказы вывода (решение 253, дополнение t82): 10212 → InvalidAddress; 157005/10265/10098/730100 → AccountRestricted; дополнение t85: у вывода 60005 → AccountRestricted; решение 263: HTTP 5XX с кодом не из списка (`from_code_http`) — у ордера, вывода, перевода «итог неизвестен», а не отказ |
| `errors_fail.rs` | Сбои HTTP-обмена (`from_fail`, `fail_for`) — вынесены из `errors.rs` без изменения логики (решение 263); снаружи — `errors::from_fail` / `errors::fail_for` |
| `num.rs` | Числа из ответов без потери точности |
| `symbols.rs` | Справочник правил пар в памяти (ключ — монета и валюта пары, решение 770): шаги по решению 107, минимумы, статус, покупка/продажа через API, точность вывода |
| `symbols_parse.rs` | Разбор exchangeInfo и selfSymbols (в том числе `orderTypes` пары); maxQuoteAmountMarket — только для рыночной продажи (решение 662) |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs` | Снимок пар, фоновое обновление справочника, подписка (как у BingX); пара, где тип venue.order_type недопустим по orderTypes (решение 133), — признак `order_block` с причиной, ядро её не считает (решение 254) |
| `fees.rs` | Ставки комиссии по паре (`GET /api/v3/tradeFee`, вес 20) |
| `wallet.rs` | Монеты и сети (`config/getall`) с кэшем `venue.networks_fresh_ms`, комиссия вывода |
| `networks_parse.rs` | Разбор `config/getall`: код `netWork` ↔ имя `network`, адрес контракта, пределы, шаг вывода `withdrawIntegerMultiple` (только дробный) |
| `deposit_addr.rs` | Адрес депозита: кэш по (монета, сеть) на время процесса, адрес с `memo` — ошибка «не поддерживается»; решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `transfers.rs` | Вывод (`POST /api/v3/capital/withdraw`, `withdrawOrderId` с меткой попытки), его статус, поиск по `withdrawOrderId` при неизвестном итоге; хеш — `transHash`, иначе `txId` без «:N» (решение 624); в шаге расчётного круга `withdrawOrderId` сохраняется ядром до POST |
| `deposits.rs` | Статус депозита по хешу (`gateway::tx_hash::same`) |
| `deposit_hold.rs` | Удержания вывода (решение 150): предварительно зачисленные депозиты — `GET /api/v3/capital/deposit/hisrec` (вес 10), записи `status` = 9 PRE_SUCCESS за окно API по умолчанию (7 дней); торговать ими можно, выводить нельзя. Решение 166: отказ вывода 16021 → WithdrawLocked (errors.rs, по живому ответу 04.11) |
| `account.rs` | Балансы, «Проверить подключение» (`apiKeyInfo`: права, включая SPOT_DEAL_READ, IP, срок ключа) |
| `all_balances.rs` | Панель «Балансы» (решение 144): счета «Спот» (`GET /api/v3/account`) и «Фьючерсы» (`GET /api/v1/private/account/assets`) параллельно, ошибка счёта — в его `error`; других счетов (маржа, Earn, фонд) в API MEXC нет |
| `futures_rest.rs` | Подписанный GET фьючерсного API (свой домен `venue.futures_rest_url`, заголовки `ApiKey`/`Request-Time`/`Signature`, подпись `accessKey+timestamp+параметры`), коды ошибок фьючерсов, своя пауза по Retry-After |
| `trade.rs` | Ордер с худшей ценой; правила — `order_rules.rs` (`ready`); пробного ордера перед настоящим нет (решение 412) |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт; решение 662 — сумма не больше maxQuoteAmountMarket |
| `order_rules.rs` | Правила ордера — одни у настоящего ордера и у проверки без исполнения (`check_order`, решение 134): API-сторона, тип `venue.order_type` (orderTypes; IOC/FOK при LIMIT), шаги, минимумы и максимум суммы, сроки итога и myTrades; пробный ордер `POST /api/v3/order/test` (`venue.order_test_first`) — только в проверке без исполнения (`check` → `probe`), перед настоящей покупкой и продажей его нет (решение 412); `order_block` — признак пары «не примет наш ордер» для справочника ядра (решение 254) |
| `order_state.rs` | Ожидание итога (сбой запроса — повтор), отмена по сроку, чтение итога после отмены; поиск и отмена по своему ID (`origClientOrderId`); точный `cumulativeQuoteQty` — ядру расчётного круга (`note_gross`) |
| `fills.rs` | Комиссия по всем сделкам ордера: `myTrades` с `limit` (`venue.my_trades_limit`), сверка суммы `qty` с `executedQty`; разные `commissionAsset` — сумма по монете (решение 219) |
| `proto.rs` | Нужные сообщения protobuf (prost) |
| `depth.rs`, `market.rs`, `ws.rs`, `ws_conn.rs`, `book.rs` | WebSocket стаканов: частичный стакан `spot@public.limit.depth.v3.api.pb@SYM@N`, PING, стаканы в памяти, котировка; свежесть — по соединению и по кадру пары (`venue.book_stale_ms`); решение 202 — учёт свежести для сторожа ядра (gateway/feed_reg.rs), переподписка одной пары (`UNSUBSCRIPTION` + `SUBSCRIPTION`) и переподключение одного соединения по команде сторожа |
| `fast_book.rs` | Решение 420: локальный стакан пары из канала изменений `spot@public.aggre.depth.v3.api.pb` строго по процедуре «How to Properly Maintain a Local Copy of the Order Book» (шаги 2–7: кадры копятся с ухода запроса снимка; снимок старше первого кадра — заново; toVersion ≤ lastUpdateId — отброс; дальше fromVersion = прежний toVersion + 1, иначе разрыв) |
| `fast_snap.rs` | Решение 420: очередь снимков REST GET /api/v3/depth (venue.fast_book_snapshot_limit) на все соединения с темпом venue.fast_book_snapshot_per_sec (≤ 10/с: 300 веса / 10 с, вес 3); «запрос ушёл» и итог — в канал соединения |
| `fast_pair.rs`, `fast_resync.rs` | Решение 420: какой стакан ядру — быстрый, пока синхронизирован; разрыв, неразобранный кадр, отказ подписки, переподписка, «быстрый молчит дольше venue.book_stale_ms, а снимки показывают другую книгу» — сразу последний кадр потока снимков (свежий, не старее отданного) и снимок REST заново; сверка с потоком снимков — только по содержимому (равны — быстрый подтверждён) |
| `fast_stats.rs` | Решение 420: счётчики переключений и пересинхронизаций — одна повторяющаяся строка журнала `venue.fast_book` (решение 155) |
| `ws_sess.rs`, `ws_sess_ack.rs`, `ws_out.rs` | Сессия соединения рынка (вынесено из ws_conn.rs, решение 420): каналы пар, разбор кадров, отказ подписки, включение быстрого стакана на сессию; отдача ядру (решения 109, 324; при быстром стакане — не старее отданного по sendTime) |
| `book_print.rs` | Решение 213 по содержимому (Тигран 08.11): `GET /api/v3/depth` (limit = `venue.depth_levels`) — первые N уровней ответа и стакана в памяти для подтверждения тихой пары ядром (core/feed_print.rs); Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа. Решение 751: самый полный стакан для продажи (`quote_deep`) — `snapshot_rows` — limit 5000 (на деле до 2000 строк на сторону) |
| `book_rest.rs` | t79 (дополнение 10.11 к 202/213, Тигран 10.11: согласовано): ответ REST сторожа (GET /api/v3/depth, первые `venue.depth_levels` уровней) стаканом тихой пары «книга не менялась с переподписки» (контракт `book_from_rest`): время кадра пары — получение ответа, подтверждения нет (свежий `venue.book_stale_ms`), кадр пары после отправки запроса — не ставится, стакана нет — только у пары, подписанной в живой сессии (`bind` из ws_conn.rs); следующий кадр заменяет |
| `user_key.rs`, `user_stream.rs`, `user_stream_conn.rs`, `account_update.rs` | Поток баланса по listenKey (`spot@private.account.v3.api.pb`); после обрыва — тот же ключ, пока продление проходит |
| `tap.rs`, `feed.rs`, `tap_snap.rs` | Запись окна (решение 125): двоичные кадры стакана монеты из ws_conn.rs как есть; свои соединения на монету — лента `spot@public.aggre.deals.v3.api.pb@(10ms\|100ms)@<SYMBOL>` (venue.trades_interval) и изменения всей глубины `spot@public.aggre.depth.v3.api.pb@(10ms\|100ms)@<SYMBOL>` (venue.window_depth_interval) со снимком REST /api/v3/depth (venue.window_depth_limit) после первого кадра и при разрыве версий; отписка UNSUBSCRIPTION; разбор кадров (тела 303, 313, 314, снимок) |
| `price_band.rs` | Решение 392 (t180): коридор лимитного ордера (контракт price_band) — PERCENT_PRICE_BY_SIDE exchangeInfo (symbols_parse.rs price_band: покупка ≤ lastPrice × (1 + bidMultiplierUp), продажа ≥ lastPrice × (1 − askMultiplierDown)) × последняя цена GET /api/v3/ticker/price («Weight(IP): 10», ip_weight.rs); дополнение 29.11.2026: при `venue.price_band_max_age_ms` последняя цена — одним запросом всех пар (GET /api/v3/ticker/price без symbol) через кэш gateway/ref_prices.rs, ответ служит всем предпроверкам в пределах срока |

## Что важно знать

- Решение 420 (быстрый стакан, `venue.fast_book_interval`): на пару 2 подписки (снимки + изменения) — монет на соединение не
  больше 15 (market.rs урезает сам). Поток снимков — страховка, ядро и шлюз не менялись. Счётчики — журнал `venue.fast_book`.
- WebSocket: не больше 30 подписок на соединение (`venue.ws_symbols_per_conn` ≤ 30); кадры данных — двоичные protobuf,
  ответы — JSON; свой `{"method":"PING"}` раз в `venue.ws_ping_ms`.
- Лимиты — на КАЖДЫЙ эндпоинт отдельно (General Info → Limits, https://www.mexc.com/api-docs/spot-v3/general-info, перечитано
  29.11.2026): «Each endpoint with IP limits has an independent 300 every 10 second limit.», «Each endpoint with UID limits has
  an independent 500 every 10 second limit.»; исходник mexcdevelop.github.io — та же схема с 500 и меньшими весами (берутся
  строгие числа mexc.com). Ордера и отмены 12/с. `tradeFee` весит 20 (IP; решение 118, А-🟠1): 1 запрос/с — уже 200 из 300
  лимита этого эндпоинта. `venue.fee_requests_per_sec` держать низким, `venue.fee_cache_s` — большим.
- Подписанные запросы (лимит UID 500 на эндпоинт, у части — ещё вес IP своего эндпоинта) ограничителем `ip_weight.rs` не
  считаются — факт кода; с публичными путями они лимит не делят (другие эндпоинты).
- HTTP 418/429 — всегда `RateLimited`; с заголовком `Retry-After` адаптер сам не шлёт запросов до его истечения (`reply.rs`).
- Свой ограничитель публичных запросов (Тигран 09.11): `venue.public_ip_weight_10s` — доля лимита 300 / 10 с КАЖДОГО
  публичного пути (depth, exchangeInfo, ticker/price): окно веса отдельное на путь (`ip_weight.rs`, 29.11.2026).
- Фондового счёта нет: депозит на споте, `deposit_to_trading` ничего не делает.
- Минимального депозита в API нет — `venue.deposit_min_absent_ok` (решение 107).
- В живом `orderTypes` нет `IMMEDIATE_OR_CANCEL` (запись 2026-11-02) — проверяется пробным ордером, иначе `LIMIT`.
- Функции контракта только для DEX отвечают `NotApplicable`.
- Решение 118 (обязательные у MEXC): `venue.my_trades_limit` (1..1000, советуется 1000) — без неё ордер не ставится;
  `venue.book_stale_ms` — без неё котировок нет. Необязательная `venue.networks_fresh_ms` — кэш `config/getall`.
- `withdrawIntegerMultiple`: в таблице документации — «Withdraw amount increment», в примере — `"18"`. Шагом вывода
  считается только дробное значение (0 < v < 1); целое — в журнал, не применяется (сверить на живом ответе).
- Сторож пар (решения 202/213, 08.11): `feed_health` — scheduled = false, per_pair = true, **confirm = true — по
  содержимому** (Тигран 08.11, `book_print.rs`): номер не сравнивается — у `version` кадра частичного стакана в
  документации только «Version number», связи с `lastUpdateId` ответа `GET /api/v3/depth` нет (она описана только для
  `fromVersion`/`toVersion` канала изменений `spot@public.aggre.depth`); сравниваются первые `venue.depth_levels`
  уровней ответа `GET /api/v3/depth` (limit = `venue.depth_levels`, вес 3) и стакана в памяти: равны — тихая пара
  подтверждена (`book_confirmed`, book.rs), нет — переподписка пары. Темп — `venue.quiet_confirm_*` (совет — FIRST_RUN).
| `history_norm.rs` | Записи истории вывода и депозита — к виду заявки: сеть кодом netWork (отображаемое имя → код, только однозначно), сеть заявки — записи вывода по ID заявки без network, сетевое имя монеты → тикер заявки по справочнику сети (history_coin.rs); все сети |

## Решение 688: продажа отклонена по нижнему пределу цены

- `mod.rs` `trade`, `../band_sell.rs`: отказ 30087 (числа нет, есть запись) — новый IOC по последней цене × (1 − askMultiplierDown) (`price_band.rs`), иначе по стакану. Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка, рыночная продажа и
  FOK не меняются.

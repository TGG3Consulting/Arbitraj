# venues/binance — адаптер Binance (спот API + Wallet SAPI, решение 160)

Реализует контракт `gateway/contract.rs` целиком. Всё — только по официальной документации Binance; разбор перед
подключением — `docs/notes/binance-analysis-2026-11-05.md`. Живых ответов на момент написания нет (из среды разработки
`api.binance.com` закрыт прокси): всё, что помечено «проверить на живом», сверяется по записям (tests/README.md, «Binance»).

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://developers.binance.com/legacy-docs/binance-spot-api-docs/rest-api | REST: адреса, LIMITS (429/418, Retry-After), exchangeInfo, depth, order, order/test, account, commission, myTrades |
| …/rest-api/request-security | Подпись HMAC (пример с секретом `NhqPtmd…` → `c8db5682…`) |
| …/web-socket-streams | Комбинированный поток, Partial Book Depth, Diff Depth, Trade, WebSocket Limits, ping/pong, SUBSCRIBE и коды ошибок |
| …/websocket-api/request-security, …/websocket-api/user-data-stream-requests | Подпись WebSocket API (параметры по алфавиту), userDataStream.subscribe.signature |
| …/user-data-stream | События аккаунта: balanceUpdate, outboundAccountPosition, executionReport, eventStreamTerminated |
| …/filters, …/enums, …/errors, …/faqs/commission_faq | Фильтры пар, статусы, коды ошибок, расчёт комиссии и скидки BNB |
| github.com/binance/binance-spot-api-docs: sbe-market-data-streams.md, sbe/schemas/stream_1_0.xml, faqs/sbe_faq.md | Решение 425: потоки SBE (stream-sbe.binance.com, ключ Ed25519), схема, разбор SBE |
| https://developers.binance.com/docs/wallet/ (capital, account, asset), официальный SDK binance-connector-rust | getall, withdraw/apply, withdraw/history, deposit/address, deposit/hisrec, apiRestrictions, get-funding-asset, asset/transfer, wallet/balance |

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки, секреты `binance.api_key` / `binance.api_secret` / `binance.sbe_api_key` (решение 425), HTTP, журнал; символ `CAKEUSDT` |
| `sign.rs` | Подпись HMAC SHA256 hex: строка REST (порядок отправки), строка WebSocket API (по алфавиту) |
| `rest.rs`, `reply.rs`, `errors.rs` | REST: X-MBX-APIKEY, recvWindow ≤ 60000, резервный адрес только при сбое сети; 418/429/−1003 — пауза по Retry-After или `venue.rate_limit_pause_ms` отдельно для /api и /sapi; коды → единые. Отказы вывода (решение 253, дополнение t82): адрес −4007/−4008/−4012/−4033…−4036 → InvalidAddress; аккаунт −4004/−4006/−4013…−4017/−4039/−4046 → AccountRestricted; дополнение t85: −4023 (суточный лимит) → WithdrawLimit |
| `num.rs` | Числа без потери точности |
| `symbols.rs`, `symbols_parse.rs` | Ключ — монета и валюта пары (решение 770). exchangeInfo (вне рабочих потоков): tickSize, stepSize, PRICE_FILTER, LOT_SIZE, NOTIONAL/MIN_NOTIONAL, статус, isSpotTradingAllowed, permissionSets ∩ права аккаунта; MARKET_LOT_SIZE и флаги applyMinToMarket / applyMaxToMarket / applyToMarket — только для рыночной продажи (решение 662) |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs` | Снимок пар (SpotPairs), фоновое обновление, подписка (как MEXC); с первой подпиской — поток аккаунта и круг остатка BNB; пара без LIMIT в orderTypes — признак `order_block` с причиной, ядро её не считает (решение 254) |
| `order_rules.rs` | ОДНА функция правил ордера (решение 134): у ордера и у `check_order`; LIMIT + IOC/FOK, округление, пределы; пробный `POST /api/v3/order/test` — только в проверке без исполнения (`check` → `probe`), перед настоящей покупкой и продажей нет (решение 412); `order_block` — признак пары «не примет наш ордер» для справочника ядра (решение 254; timeInForce в exchangeInfo нет — его проверяет пробный ордер) |
| `resolve.rs` | Решение 619: исход ордера с потерянным ответом — GET ордера по своему ID, сверка «это наш ордер», доведение и итог |
| `trade.rs`, `order_state.rs`, `fills.rs` | Ордер с ответом FULL (итог сразу), иначе опрос/отмена; поиск по `origClientOrderId` при неизвестном итоге; комиссия — fills ответа или myTrades со сверкой с executedQty; разные commissionAsset — сумма по монете (решение 219); решение 263 — `expiryReason` в журнал `venue.order` (`trade::expiry_note`); решение 662 — продажа, истёкшая по правилу PRICE_RANGE без исполнения, — «не исполнился» с причиной (`trade::range_cut`), рыночного ордера вдогонку нет; решение 683 — такая ошибка помечена `out_of_range` |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт; решение 662 — не больше MARKET_LOT_SIZE maxQty и кратно его stepSize |
| `fee_rates.rs`, `fees.rs`, `discount_balance.rs` | Ставки `account/commission` (стандартная + налог + специальная; taker + buyer/seller) фоном; скидка BNB по `venue.fee_deduction` и остатку BNB (решение 158) |
| `book.rs`, `depth.rs`, `market.rs`, `ws.rs`, `ws_conn.rs` | Стаканы `<symbol>@depth<N>[@100ms]` комбинированным потоком; одинаковый lastUpdateId — без разбора и без отдачи ядру (решение 109); котировка. Сторож пар (решение 202): учёт свежести на каждом кадре, переподписка пары `UNSUBSCRIBE` + `SUBSCRIBE` в очереди отправки с темпом `venue.ws_subs_per_sec`, переподключение соединения; подтверждённая тихая пара свежа до срока (`book.rs`) |
| `book_print.rs` | Решение 213 по содержимому: `GET /api/v3/depth` (limit = `venue.depth_levels`, вес 5) — первые N уровней ответа и стакана в памяти для сторожа ядра; номер lastUpdateId не сравнивается (у частичного стакана связи с REST в документации нет); Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа. Решение 751: самый полный стакан для продажи (`quote_deep`) — `snapshot_rows` — ступени 1000 и 5000 (вес 50 и 250) |
| `wallet.rs`, `networks_parse.rs` | config/getall (вне рабочих потоков, кэш): сеть BSC, contractAddress, флаги, комиссия, пределы, шаг вывода withdrawIntegerMultiple, минимум депозита — решение человека |
| `delist.rs` | Решение 175: делистинги — GET /sapi/v1/spot/delist-schedule (MARKET_DATA, вес 100, подпись — по спецификации binance-api-swagger): `delistTime` (мс) и список символов; символ → монета по справочнику пар (symbols.rs). Разбор строго по спецификации (`delistTime`, `symbol`); живой ответ — записать и сверить |
| `deposit_addr.rs` | Адрес депозита, кэш (монета, сеть); адрес с tag — отказ; решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `transfers.rs` | Вывод withdraw/apply (свой withdrawOrderId, walletType), статус по idList, поиск по withdrawOrderId; не чаще `venue.withdraw_history_min_ms` |
| `deposits.rs` | Депозит по хешу (txId), удержание вывода — статус 6 (решение 150); отказ вывода −4060 CAPITAL_WITHDRAW_USER_ASSET_LOCK_DEPOSIT → WithdrawLocked (решение 166, errors.rs) |
| `fund_move.rs` | Funding → Spot после зачисления (`venue.deposit_to_spot`) |
| `fund_lookup.rs` | Решение 577: поиск перевода Funding → Spot в Query User Universal Transfer History (вес IP 1) |
| `settle.rs` | Расчётный круг Base USDC ↔ USDT (контракт `supports_settlement_*`): ордер — свой `newClientOrderId` сохраняется до отправки (trade.rs → `settlement_intent::before_send`), сверка только чтением `GET /api/v3/order` по `origClientOrderId` (символ, сторона, origQty), оборот `cummulativeQuoteQty` → `note_gross` (order_state.rs; `< 0` — «данные недоступны» по доке → итог не подтверждён); вывод — свой `withdrawOrderId` до отправки (transfers.rs), сверка по нему в истории выводов (последние 7 дней, запись с тем же `withdrawOrderId`, монета и сеть). Прямое зачисление на спот (`supports_settlement_credit`) — true по решению Тиграна 28.11.2026: «selected wallet» депозита в аккаунте бота — Spot (дока Withdraw, walletType: «Default walletType is the current "selected wallet" under wallet->Fiat and Spot/Funding->Deposit»; по API не читается); выбрать Funding — флаг вернуть в false. Факт бота: `venue.withdraw_wallet` [binance] = `spot` |
| `account.rs`, `all_balances.rs`, `key_check.rs` | Баланс спота; панель «Балансы» (Спот, Фонд, Все кошельки); «Проверить подключение» (apiRestrictions, canTrade/…, travel rule) |
| `user_stream.rs`, `user_stream_conn.rs`, `account_update.rs` | Поток аккаунта WebSocket API (`userDataStream.subscribe.signature`), balanceUpdate → MarketEvent::Balance |
| `withdraw_ready.rs` | Решение 253: остатки монет из outboundAccountPosition, ожидание доступности вывода (контракт withdraw_ready: событие, по сроку — GET /api/v3/account), своя покупка монеты — окно «ещё не доступна для вывода» (−4026/−4024 → WithdrawLocked в transfers.rs по venue.withdraw_unready_window_ms). Дополнение t89: отметка — у любой своей сделки (покупки и продажи) по монете и котируемой монете (USDT выручки), событие остатков — только после своего ордера, контракт since_own_trade (пауза ядра) |
| `tap.rs`, `tap_decode.rs`, `feed.rs` | Окна (решение 125): кадры стакана, `<symbol>@trade`, `<symbol>@depth` + снимок `/api/v3/depth` при разрыве U/u |
| `sbe.rs` | Решение 425: разбор двоичного кадра SBE по схеме stream_1_0.xml (schemaId 1, версия 0, semanticVersion 5.2) — только DepthDiffStreamEvent (templateId 10003), с проверками длины; смещения сверены с кодом официального генератора SbeTool 1.35.6 |
| `sbe_book.rs` | Решение 425: локальный стакан пары по «How to manage a local order book correctly» (копить с начала запроса снимка, lastUpdateId < U — снимок заново, u ≤ lastUpdateId — отбросить, U > номер + 1 — пропуск) |
| `sbe_snap.rs` | Решение 425: очередь снимков GET /api/v3/depth на адаптер (venue.sbe_snapshot_per_sec, limit venue.sbe_snapshot_limit; Start перед запросом) |
| `sbe_run.rs`, `sbe_conn.rs`, `sbe_pair.rs` | Решение 425: соединение SBE на пачку монет рядом с JSON (адрес venue.sbe_ws_url, ключ Ed25519 binance.sbe_api_key в заголовке X-MBX-APIKEY), подписка `<symbol>@depth` (20 мс), пары → локальные стаканы → ядру; обрыв, serverShutdown, неразборчивый кадр — переподключение, пары на страховку |
| `fast.rs`, `fast_check.rs`, `fast_sbe.rs` | Решение 425: арбитр стакана пары — быстрый SBE, пока синхронизирован; JSON depth<N>@100ms — страховка (кадр запоминается и сверяется по содержимому; совпал — время кадра пары и живость по JSON); пропуск/обрыв — сразу последний кадр JSON (если получен позже последнего быстрого) или «недостоверно» до следующего; счётчики — строка журнала venue.book_fast. Ревью 425 (fast_check.rs): два кадра JSON подряд новее быстрого не совпали, быстрый между ними не менялся — пара на страховку этим кадром, быстрый пересобирается со снимка после паузы venue.ws_reconnect_pause_ms |
| `sbe_check.rs` | Решение 425: часть «Проверить подключение» — подключение к stream-sbe с ключом Ed25519: «Подключено» или код и тело отказа; ключ не введён — стакан JSON, как раньше |
| `price_band.rs` | Решение 392 (t180): PERCENT_PRICE_BY_SIDE и PERCENT_PRICE (filters, свой avgPriceMins) × опорная цена фильтра: GET /api/v3/referencePrice, её нет — GET /api/v3/avgPrice (только если mins = avgPriceMins), avgPriceMins = 0 — GET /api/v3/ticker/price; итог — строже из границ (контракт price_band); решение 662 — в предпроверке ещё и множители PRICE_RANGE: покупка — × та же референсная цена, продажа — только нижняя граница, от меньшей из референсной цены и лучшего покупателя в памяти (`with_range`) |
| `exec_rules.rs` | Решение 662: правила исполнения PRICE_RANGE — GET /api/v3/executionRules (все пары, вес 40) в памяти, отдельно от справочника пар; обновляет фон `pairs_watch.rs`, старше venue.symbols_stale_s не действуют |
| `sell_band.rs` | Решение 662: граница продажи для ручных кнопок — PERCENT_PRICE* как раньше; PRICE_RANGE останавливает кнопку, только если вне диапазона уже лучший покупатель, рыночная граница — нижняя граница диапазона |

## Что важно знать

- Лимиты `/api/*` — по IP (REQUEST_WEIGHT из rateLimits живого exchangeInfo); после 429 продолжать нельзя — бан 418.
  `/sapi/*` — свой предел на эндпоинт; `withdraw/history` весит 18000 (UID) — ~10 запросов в минуту на аккаунт.
- WebSocket: 5 входящих сообщений/с на соединение (включая pong) — `venue.ws_subs_per_sec` < 5; до 1024 потоков; 300
  подключений за 5 минут с IP. Свой ping не нужен: сервер шлёт ping раз в 20 с, бот отвечает pong.
- Депозит идёт на Спот или Фонд — по выбору в кабинете; бот торгует на споте (Funding → Spot — `venue.deposit_to_spot`).
- Удержание вывода: депозит статуса 6 — торговать можно, выводить нельзя (ошибка вывода −4060).
- Белый список адресов вывода (−4035) и задержка нового адреса (−4036): адрес кошелька DEX добавить заранее.

## Проверить на живых ответах (вопросы — в отчёте решения 160)

1. `venue.bsc_network` = `BSC`, `contractAddress` у CAKE/USDT, что приходит у BNB (адреса нет — решение 62).
2. `depositDust` — минимум депозита: да, официальный Changelog Binance Wallet 2021-09-03: «depositDust means minimum creditable amount» (https://developers.binance.com/docs/wallet/change-log) — `venue.deposit_dust_as_min` = да (08.11.2026); `denomination` у «1M»-монет.
3. Статусы вывода 1 и 5 не описаны — сейчас BadResponse с записью (не угадываем).
4. Алфавит и длина `newClientOrderId` (ответ −1100 на пробном ордере с «#»); сейчас буквы, цифры, «_» до 32.
5. `permissionSets` ∩ `permissions` аккаунта — пара CAKEUSDT торгуется через API.
6. Множитель `discount` (0.75 или 0.25 в примерах документации); монета комиссии в fills при скидке BNB.
7. Ответ `questionnaire-requirements` (значение "NIL"), get-funding-asset — видна ли крипта на Фонде.
8. Формат событий потока аккаунта WebSocket API (обёртка `subscriptionId` + `event`).

## Круг Base: аудит адаптеров (29.11.2026, ветка claude/settle-circle-venues)

- `withdraw_address.rs` — белый список адресов вывода до покупки (GET /sapi/v1/capital/withdraw/address/list), только при `venue.withdraw_address_book` = да. Статус вывода вне перечня Withdraw History (0, 2, 3, 4, 6) — явная ошибка «неописанный статус N в Withdraw History» и строка журнала venue.transfer (не отказ, не тихое ожидание). Владелец 29.11: белый список на Binance выключен — настройку не ставит. `withdrawal_status_for` — сеть и тикер заявки (../record_view.rs), затем привязка контракта по факту суммы.

## Решение 688: продажа отклонена по нижнему пределу цены

- `mod.rs` `trade`, `../band_sell.rs`: отказ −1013 PERCENT_PRICE* — новый IOC по опорной цене × askMultiplierDown (`price_band.rs`, 2–3 GET разом), иначе по стакану. Снятие по PRICE_RANGE — прежний путь (662, 683). Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка, рыночная продажа и
  FOK не меняются.

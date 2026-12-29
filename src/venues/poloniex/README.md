# venues/poloniex — адаптер Poloniex (спот, Spot API)

Реализует контракт `gateway/contract.rs` (решение 169). Всё — только по официальной документации Poloniex; анализ до
кода — `docs/notes/poloniex-analysis-2026-11-05.md`; чек-лист уроков (30 пунктов) и как каждый закрыт —
`docs/notes/poloniex-integration-2026-11-05.md`.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://api-docs.poloniex.com/spot/api/ | Адрес REST, подпись (key, signTimestamp, signature), лимиты запросов по VIP |
| https://api-docs.poloniex.com/spot/api/public/reference-data | Symbol Information (/markets), Currency Information V2 (/v2/currencies), /timestamp |
| https://api-docs.poloniex.com/spot/api/private/account | /accounts, /accounts/balances, /feeinfo |
| https://api-docs.poloniex.com/spot/api/private/wallet | /wallets/addresses, /wallets/activity, /v2/wallets/withdraw |
| https://api-docs.poloniex.com/spot/api/private/order | Create Order, Order Details, Cancel Order (id и cid:) |
| https://api-docs.poloniex.com/spot/api/private/trade | Trades by Order Id (feeAmount, feeCurrency) |
| https://api-docs.poloniex.com/spot/api/private/margin | Account Margin, Borrow Status (панель «Балансы») |
| https://api-docs.poloniex.com/spot/websocket/ | Адреса WS, подписка, ping каждые 30 с, лимиты |
| https://api-docs.poloniex.com/spot/websocket/market-data | Канал book (снимки 5/10/20), book_lv2 (снимок 20 уровней + изменения, lastId; решение 424) |
| https://api-docs.poloniex.com/spot/websocket/authentication | Вход auth в приватный WS |
| https://api-docs.poloniex.com/spot/websocket/balance | Канал balances |
| https://api-docs.poloniex.com/spot/error-code | Коды ошибок (кодов ключа, подписи, прав и лимита нет) |
| https://github.com/poloniex/polo-sdk-python | Официальный SDK: `polosdk/spot/rest/request.py` (подпись, формат ошибки code/message), `ws/client_authenticated.py` |

## Счета Poloniex

- **SPOT** — единственный счёт Spot API («SPOT is the default and only supported one»): торговля, депозит и вывод —
  с него, переводов между счетами нет (`deposit_to_trading` ничего не делает).
- Маржа идёт на том же спот-счёте (займы) — в панели «Балансы» только оценка и займы.
- Фьючерсы — отдельный API v3 с отдельными ключами: боту не нужны, в панели — «не читается».

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки, секреты (ключ, секрет), HTTP, журнал, сырые сообщения |
| `sign.rs` | Подпись: «METHOD\nпуть\nпараметры» (GET — по имени с signTimestamp, тело — requestBody=…&signTimestamp=…), HmacSHA256 → Base64; вход в WS «GET\n/ws\nsignTimestamp=…» |
| `body.rs` | Тело JSON POST/DELETE: не-ASCII → «\uXXXX», как json.dumps SDK; та же строка в тело и подпись (решение 519) |
| `rest.rs` | REST: строка запроса та же, что в подписи (кодирование SDK); резерв только при сбое сети |
| `reply.rs` | 2xx — тело как есть; иначе code и message (как SDK); 429 — пауза на Retry-After или venue.rate_limit_pause_ms |
| `errors.rs` | Коды Poloniex и HTTP-статусы → единые коды. Отказы вывода (решение 253, дополнение t82): 21601 → AccountRestricted; кодов адреса в таблице нет |
| `num.rs` | Числа (строки или числа JSON) и флаги без потери точности |
| `symbols.rs`, `symbols_parse.rs` | Ключ — монета и валюта пары (решение 770). Справочник пар /markets: state, шаги из priceScale / quantityScale, мин./макс. количества и суммы, highestBid / lowestAsk (решение 392: они же — ценовой коридор для ядра, SymbolRules::price_band и контракт price_band без запроса к бирже) |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs`, `market.rs` | Снимок пар и SpotPairs, фоновое обновление справочника, подписка (решение 131), поток аккаунта |
| `fees.rs` | Ставки /feeinfo одним запросом (special по паре, иначе общая); скидка TRX — расчёт по обычной ставке |
| `wallet.rs`, `networks_parse.rs` | Монеты и сети /v2/currencies (весь — вне рабочих потоков, за Arc; одна — /v2/currencies/{c}), адрес контракта, комиссия и минимум вывода |
| `deposit_addr.rs` | Адрес депозита: имя монеты в сети из /v2/currencies → /wallets/addresses?currency= (кэш; memo — не поддерживается); адреса нет — создаёт (решение 379); решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `deposit_addr_new.rs` | Решение 379: создание адреса депозита New Currency Address POST /wallets/address, общая проверка адреса ответа (`pick`); прогрев без venue.deposit_warm_create — не создаёт |
| `activity.rs`, `deposits.rs`, `transfers.rs` | Окно /wallets/activity (venue.history_window_s); статус депозита по txid; вывод v2 со своим withdrawOrderId, статус и поиск |
| `withdraw_recover.rs` | Сверка вывода после потери ответа (расчётный круг и решение 231): запись истории по withdrawOrderId; монета — тикер или подтверждённое справочником имя в сети; сумма — после отбрасывания знаков, как в истории; поля network в записи нет |
| `account.rs` | Балансы спота, «Проверить подключение» (подпись, accountState, ставки и скидка TRX; права — не проверяемы) |
| `all_balances.rs` | Панель «Балансы»: Спот, Маржа (оценка и займы), Фьючерсы (не читается — отдельные ключи) |
| `order_rules.rs` | Правила ордера — одни у ордера и у `check_order` (решение 134); свой id 17 цифр; пробного ордера нет; решение 662 — мешают только границы цены — PriceOutOfRange |
| `resolve.rs` | Решение 619: исход ордера с потерянным ответом — Order Details по cid:, сверка «это наш ордер», доведение и итог |
| `trade.rs`, `order_state.rs`, `fills.rs` | Ордер LIMIT + IOC/FOK, итог по Order Details, отмена остатка, поиск по cid:, комиссия из сделок ордера; решение 263 — cancelReason в журнал `venue.order` (`trade::cancel_note`, 1004 self-trade — Warn) |
| `errors.rs` `cut_size`, `../cut_sell.rs` | Решение 686: лимитная продажа отклонена «уменьшите объём» (21356) — ордер на половину, не больше stuck.unsent_retries_max раз и не меньше минимума пары; первая принятая часть — факт, остаток ведёт ядро. Живых ответов нет |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт |
| `depth.rs`, `ws.rs`, `ws_conn.rs`, `book.rs` | Решение 424: каждая пара подписана на book и book_lv2 (ниже). Канал book снимками (5/10/20), отсев по id (решение 109; решение 263 — снимок с тем же или меньшим id свежесть пары не продлевает, `depth::newer`), ping, котировка; решение 202 — учёт свежести для сторожа ядра (gateway/feed_reg.rs), переподписка одной пары (unsubscribe + subscribe каналов book и book_lv2) и переподключение одного соединения по команде сторожа; решение 213 — срок подтверждения тихой пары (`book_confirmed`) |
| `lv2.rs`, `local_book.rs`, `fast_book.rs`, `ws_book.rs`, `ws_book_sync.rs` | Решение 424: быстрый стакан — канал book_lv2 (снимок 20 уровней + изменения, цепочка lastId = id прежней записи) → локальный стакан пары; канал book (снимки) слушается параллельно как страховка. Ядру — быстрый, пока синхронизирован; разрыв (lastId, пересечённый стакан, неразборчивый кадр) — сразу последний снимок book (не старше venue.book_stale_ms и не старше уже отданного по createTime), иначе пара недостоверна; переподписка book_lv2 пары (не чаще venue.ws_reconnect_pause_ms) и после нового снимка — снова быстрый. Снимок book при быстром стакане: верх совпал — подтверждение (время кадра пары продлевается), не совпал — ничего; ревью 424: два снимка подряд не совпали, оба созданы не раньше последнего изменения быстрого (createTime), а быстрый между ними не менялся (тот же id) — разрыв (страховка этим снимком, переподписка). Сводка переключений — журнал venue.book_fast (не чаще log.pool_events_lost_interval_s) |
| `book_print.rs` | Решение 213 по содержимому: `GET /markets/{symbol}/orderBook` (limit = `venue.depth_levels`) — первые N уровней ответа и стакана в памяти для подтверждения тихой пары ядром; Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа. Решение 751: самый полный стакан для продажи (`quote_deep`) — `snapshot_rows` — limit 150 |
| `user_stream.rs`, `account_update.rs` | Поток аккаунта: вход auth, канал balances, изменение = разница остатков (опора — REST при входе) |

## Чего нет в документации (не угадано — проверить на живых ответах, вопросы Тиграну)

- **Имя сети BSC** (`blockchain` в /v2/currencies) — только из живого ответа → `venue.bsc_network`.
- **Адрес депозита BSC**: у /wallets/addresses нет параметра сети; берётся имя монеты в сети (`coin` сети в
  /v2/currencies) — проверить, что адрес возвращается под этим именем.
- **Минимум депозита** — нет в API → `venue.deposit_min_absent_ok` (урок 21).
- **Точность суммы вывода** — `decimals` назван «Decimals of the currency»: смысл не ясен → не используется.
- **Входит ли комиссия в amount вывода** — не описано (в истории amount «including the fee»).
- Решение 232: котировка (`book.rs`) — комиссия покупки в монете, продажи в USDT (примеры Spot → Trades: BUY — feeCurrency LINK,
  SELL — USDT); скидка TRX — без неё. Факт из сделок ордера в нескольких монетах — список частей (`fills.rs`).
- **Статусы**: депозит COMPLETED (док.) / COMPLETE (SDK); вывод PROCESSING (док.) / PENDING (SDK) — принимаются оба.
  SDK пишет, что в status вывода «optionally the transaction ID» — формат не описан: неизвестное значение — ошибка с сырым
  ответом.
- **clientOrderId** — 64 знака (Create Order) против «17 digits» (код 21315): свой id — 17 цифр, проходит оба.
- **IOC** в справочнике пары не перечисляется (урок 30) — подтвердить первым живым ордером.
- **Формат ошибки, ответ при превышении лимита, коды ключа/подписи/прав/IP** — не описаны: 429 → пауза
  `venue.rate_limit_pause_ms`, остальное — по HTTP-статусу, текст — message ответа.
- **Права ключа** — эндпоинта нет: «Проверить подключение» проверяет подпись и чтение, права торговли и вывода — нет
  (урок 29). Белый список IP и адресов вывода — только кабинет.
- **Предел символов в подписке и на соединение** — нет: подписка по одному символу, `venue.ws_symbols_per_conn` — Тигран.
- **Уведомление balances** без поля изменения — изменение = разница остатков (available + hold); хеша нет →
  `transfer.credit_by_event` у Poloniex до живой записи не включать.
- **Удержание вывода (решение 150)** — статуса «предварительно зачислено» нет → `withdraw_hold` пусто.
- **Скидка TRX** — размер не описан: расчёт по обычной ставке, факт — из сделок (feeCurrency).

- **book_lv2 (решение 424):** частота не указана («real-time»); общая ли у book и book_lv2 последовательность id —
  не сказано (сверка снимка book с быстрым стаканом — только по содержимому верха); шлёт ли сервер изменение для
  уровня, вошедшего в первые 20 после удаления верхнего, — по смыслу «updates when the first 20 levels change», но
  проверить на живой записи; ответ на повторную подписку без отписки не описан — переподписка = отписка + подписка.
  Живых кадров book_lv2 нет — тесты на примерах офдоки (tests/poloniex_lv2_424.rs), запись — docs/TASKS.md.

## Что важно знать

- WebSocket: публичный `venue.ws_url`, приватный `venue.ws_private_url`; `{"event":"ping"}` раз в `venue.ws_ping_ms`
  (< 30 000), тишина `venue.ws_silence_ms`; ≤ 500 сообщений в секунду на соединение.
- Лимиты REST — по UID (приватные) и IP (публичные), значения по VIP; `/wallets/activity` и вывод — 10 (единица времени
  в таблице приватных не подписана) — не опрашивать часто.
- Сторож пар (решения 202/213, 08.11): `feed_health` — scheduled = false, per_pair = true, **confirm = true — по
  содержимому**: у кадра book есть id («id of the record (SeqId)»), а в ответе REST стакана номера нет; сравниваются
  первые `venue.depth_levels` уровней ответа и стакана в памяти (`book_print.rs`). Лимит Order Book в таблице «Rate
  Limits» пустой (рыночные — по IP; /markets/{symbol} — 200/с).
- Функции контракта только для DEX отвечают `NotApplicable`.

`withdraw_alias.rs` сверяет сетевое имя в конечной записи /wallets/activity со спотовой монетой и сетью принятого вывода. Пример — BSC у BNB. Сверяется уже загруженный справочник; при холодном кэше проверяется одна запрошенная монета. Недоступный справочник сохраняет исходную метку комиссии и статус.

## Круг Base: аудит адаптеров (29.11.2026, ветка claude/settle-circle-venues)

- `deposit_net.rs` — сеть депозита: currency записи → единственная сеть монеты с этим networkList.coin → blockchain. `withdrawal_status_for` — пустая сеть записи — сетью заявки (../record_view.rs). Сбой поиска вывода — сбой.

## Решение 688: продажа отклонена по нижнему пределу цены

- `errors.rs` `low`, `mod.rs` `trade`, `../band_sell.rs`: отказ 21311 или местный (ниже lowestAsk) — новый IOC по lowestAsk справочника (без запроса), иначе по стакану. 21310 — прежний путь. Обёртка — внутри деления 686, счёт ордеров общий. Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка, рыночная продажа и
  FOK не меняются.

# venues/gate — адаптер Gate (Gate.io, спот, API v4)

Реализует контракт `gateway/contract.rs` (решение 135). Всё — только по официальной документации Gate; разбор и
чек-лист уроков BingX/MEXC — `docs/notes/gate-integration-2026-11-04.md`.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://www.gate.com/docs/developers/apiv4/en/ | Основная документация API v4: Access URL, Authentication (подпись), Frequency limit rule, Error label list, API key permissions, эндпоинты |
| https://www.gate.com/docs/developers/apiv4/ws/en/ | Spot WebSocket v4: формат запросов, spot.ping/pong, spot.order_book, spot.obu (Order Book V2, решение 421), spot.order_book_update, spot.trades, spot.balances, подпись приватных каналов |
| https://github.com/gate/gateapi-python (v4.106.179) | Официальный SDK, сгенерирован из спецификации: docs/*.md — поля моделей и параметры методов (CurrencyPair, Currency, CurrencyChain, Order, WithdrawalRecord, DepositRecord, LedgerRecord, WithdrawStatus, DepositAddress, AccountDetail, AccountKeyInfo); gate_api/api_client.py — gen_sign |
| https://github.com/gate/gatews | Официальный SDK WebSocket: имена каналов (go/constant.go), подпись (python/gate_ws/client.py), модели уведомлений (go/response_spot.go) |
| tests/data/cex_samples_2026_11_04/gate_* | Живая запись публичных ответов 04.11.2026 (REST и WebSocket) |

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки площадки, секреты, HTTP, журнал, сырые сообщения; символ пары `CAKE_USDT` |
| `rest.rs` | REST: подпись HMAC-SHA512 (KEY, Timestamp, SIGN; путь с /api/v4, строка запроса без кодирования, SHA512 тела), JSON-тело; резерв — только при сбое сети |
| `resolve.rs` | Решение 231: исход операции «неизвестен» по «чем найти» из ошибки — ордер по своему ID / ID ордера (те же запрос, отмена и доведение, что у постановки); вывод — по своему ID в истории выводов |
| `reply.rs` | Разбор ответа: 2xx — JSON; иначе {label, message}; 429 / TOO_MANY_REQUESTS — пауза (Retry-After или venue.rate_limit_pause_ms) |
| `errors.rs` | Метки Gate → единые коды (INVALID_KEY/SIGNATURE → ключ; REQUEST_EXPIRED → «часы»; IP_FORBIDDEN; READ_ONLY/FORBIDDEN → права; BALANCE_NOT_ENOUGH; ADDRESS_NOT_USED → адрес; 5xx и TOO_BUSY у ордера/вывода → итог неизвестен). Отказы вывода (решение 253, дополнение t82): ACCOUNT_EXCEPTION → AccountRestricted; WITHDRAWAL_OVER_LIMIT — как раньше (Тигран 11.11: оставить); дополнение t85: у вывода ACCOUNT_LOCKED → AccountRestricted |
| `num.rs` | Числа из ответов без потери точности |
| `symbols.rs`, `symbols_parse.rs` | Ключ — монета и валюта пары (решение 770). Справочник пар (/spot/currency_pairs + белый список пар ключа /account/detail): trade_status, шаги 10^−precision, минимумы и максимумы, buy_start/sell_start; market_order_max_stock — только для рыночной продажи (решение 662) |
| `sell_band.rs` | Решение 521: коридор продажи по нажатию человека — лимит ≥ средняя цена сделок за 2 мин (/spot/trades; строже из простой и по объёму) × (1 − down_rate); SpotPairState.price_band = None |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs` | Снимок пар (SpotPairs), фоновое обновление справочника, подписка (как MEXC; комиссии не перезапускаются при том же списке — решение 131) |
| `fees.rs` | Ставки комиссии по паре (`GET /wallet/fee?currency_pair=`) фоном; вариант списания venue.fee_deduction (coin / gt) и его сверка со скидкой GT счёта |
| `wallet.rs`, `wallet_cost.rs`, `networks_parse.rs` | Монеты и сети (/spot/currencies + /wallet/withdraw_status) за `Arc` с кэшем venue.networks_fresh_ms; одна монета — /spot/currencies/{c}, withdraw_status?currency=, /wallet/currency_chains (точность вывода decimal); комиссия вывода — withdraw_fix_on_chains |
| `delist.rs` | Решение 175: делистинги — `delisting_time` пар GET /spot/currency_pairs («Expected delisting time as a Unix timestamp in seconds»), только пары с venue.quote_asset; времени закрытия вывода в модели нет |
| `deposit_addr.rs` | Адрес депозита (/wallet/deposit_address, multichain_addresses по chain): memo — отказ, obtain_failed — отказ; минимум депозита и подтверждения — в справочник; запрос сам создаёт адрес по документации («Generate currency deposit address», решение 379); решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `deposit_info.rs` | Решение 143: фоновый круг адресов депозита по монетам подписки — минимум депозита (min_deposit_amount) и подтверждения в справочник сетей; venue.deposit_info_requests_per_sec, venue.deposit_info_refresh_s; решение 535 — каждая монета в своей сети (имена своих сетей, gateway/own_nets.rs) |
| `deposit_round.rs` | Решение 535: один круг — запросы адреса депозита по плану, монета в своей сети (net_of: старая база без сети — venue.bsc_network, иначе venue.<сеть>_network); текст итога круга |
| `deposit_plan.rs` | Решение 387: чистая логика круга — монеты с закрытым по справочнику вводом в своей сети (без своей сети, без имени сети) не спрашиваются, сначала неизвестный минимум; какие сбои повторять сразу (секреты, связь, лимит). Решение 535: plan_by — сеть у каждой монеты своя; pick_net — сеть запроса ядра (своя сеть, BSC первой). Минимум Gate — на валюту (один на все сети) |
| `deposit_min.rs` | Решение 387: минимум депозита по требованию ядра (deposit_networks_of → адрес депозита одновременно с сетями монеты, только когда нужен — в первой своей сети с незакрытым вводом, решение 535; сбой адреса сети не роняет; «deposit disabled» — до нового справочника; темп venue.deposit_info_requests_per_sec); перенос сведений монеты в собранный справочник; последний справочник и толчок удачного получения для круга |
| `all_balances.rs`, `all_balances_parse.rs` | Решение 144: панель «Балансы» — все счета Gate (спот, маржа, фьючерсы по venue.futures_settles, поставочные по venue.delivery_settles, опционы, Earn, итог /wallet/total_balance), только чтение |
| `transfers.rs`, `deposits.rs` | Вывод POST /withdrawals (withdraw_order_id на попытку), статус и поиск по withdraw_order_id; статус депозита по хешу (/wallet/deposits) |
| `deposit_hold.rs` | Решение 166: удержания вывода — депозиты DEP_CREDITED («withdrawal is not unlocked», GET /wallet/deposits). Метки «заблокировано для вывода» в списке меток Gate нет — WithdrawLocked не выдаётся |
| `account.rs` | Балансы /spot/accounts (все и одной монеты); «Проверить подключение»: key.mode, state, perms (права записи фьючерсов/маржи — предупреждение, решение 243), IP |
| `order_rules.rs` | Правила ордера — одни у ордера и у check_order (решение 134): сторона через API, ioc/fok, шаги, пределы; свой text «t-…» |
| `trade.rs`, `order_state.rs` | Ордер limit + ioc или fok (venue.order_time_in_force); итог из полей ордера; опрос, отмена по сроку, поиск по text (ожидающие → отмена → законченные) |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт; решение 662 — не больше market_order_max_stock |
| `withdraw_notice.rs` | Вывод в статусе FAIL — журнал и событие exec.withdraw_fail_pending, один раз на вывод (вывод не проваливается — ждём) |
| `depth.rs`, `market.rs`, `ws.rs`, `ws_conn.rs`, `book.rs` | WebSocket стаканов spot.order_book (снимки N уровней, отсев по lastUpdateId — решение 109), spot.ping, котировка, свежесть по соединению и кадру пары (решение 213: или подтверждение тихой пары до срока) |
| `obu.rs`, `fast_book.rs`, `fast_pick.rs`, `fast_rule.rs`, `fast_io.rs` | Решение 421: быстрый стакан — канал spot.obu (Order Book V2, «ob.<пара>.<50|400>»: полный снимок, затем изменения U/u), локальный стакан (U = номер + 1, иначе разрыв; пересечённый стакан — разрыв), выбор стакана для ядра (быстрый, пока синхронизирован; разрыв — сразу снимок spot.order_book, если новее отданного по t, и пересинхронизация; fast_rule.rs — два снимка подряд новее быстрого и не равны его верху, а он между ними не менялся, — тоже разрыв), счёт разрывов (журнал venue.fast_book) |
| `ws_plan.rs`, `ws_snap.rs` | Очередь подписок соединения (снимки, затем spot.obu; пересинхронизация — отписка + подписка; темп venue.ws_subs_per_sec) и кадры снимков spot.order_book (решения 109, 125, 202, 213; при быстром стакане — придерживаются как страховка) |
| `book_version.rs` | Решение 213: версия стакана пары по REST для сторожа ядра — GET /spot/order_book?with_id=true (id, update, current); id и lastUpdateId кадра — одна шкала; Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа. Решение 751: самый полный стакан для продажи (`quote_deep`) — `snapshot_rows` — limit 100 |
| `user_stream.rs`, `account_update.rs` | Поток балансов spot.balances с подписью (решение 76) |
| `tap.rs`, `feed.rs`, `tap_snap.rs` | Окна (решение 125): кадры стакана, spot.trades, spot.order_book_update + снимок REST по U/u |

## Что важно знать

- Депозит зачисляется на спот («DONE: Funds Credited to Spot Account») — `deposit_to_trading` ничего не делает.
  Зачислено = DONE или DEP_CREDITED (продаём сразу, решение Тиграна 04.11).
- Вывод FAIL («On-Chain Failure Pending Confirmation») — не провал: ждём следующего статуса, сразу журнал и событие
  exec.withdraw_fail_pending.
- Комиссия (решение Тиграна 04.11): venue.fee_deduction = coin — в монете сделки (taker_fee; покупка уменьшает
  количество), gt — в GT (gt_taker_fee; монета не уменьшается). Не совпадает со скидкой GT счёта — котировки нет.
  Что Gate делает при нехватке GT — в документации API нет (вопрос в docs/TASKS.md). Факт — из ордера.
- Пробного ордера в спот API v4 нет: `venue.order_test_first` = да для Gate — ошибка настройки.
- Ключ — только классический режим (key.mode = 1). Единый счёт не поддержан.
- Лимиты: постановка ордера — 10/с на UID и рынок, отмена — 200/с, прочие приватные — 200 за 10 с, публичные — 200 за
  10 с на IP. Retry-After в документации нет — пауза venue.rate_limit_pause_ms.
- Сеть BSC у Gate — «BSC» (живая запись 04.11).
- Функции контракта только для DEX отвечают `NotApplicable`.
- Решение 421: при venue.obu_level у пары две подписки (spot.order_book — страховка, spot.obu — быстрый стакан). Номера
  spot.obu со шкалой lastUpdateId / id REST в документации не связаны — сторож пар (решение 213) работает по снимкам,
  смена потока у ядра — только на стакан с t биржи строго больше отданного.

## Круг Base: аудит адаптеров (29.11.2026, ветка claude/settle-circle-venues)

- `withdrawal_status_for` — сеть и тикер заявки (../record_view.rs). Проверка адреса до первой траты по /wallet/saved_address не сделана: ADDRESS_NOT_USED разрешает «used OR verified» — вопрос в docs/TASKS.md.

## Решение 688: продажа отклонена по нижнему пределу цены

- `mod.rs` `trade`, `../band_sell.rs`: ордер снят защитой цены (price_protect_cancelled) — новый IOC по средней за 2 минуты × (1 − down_rate) (`sell_band.rs`), иначе по стакану. Работает только при sell.market_on_price_range = да: без неё отказ по цене не узнаётся (`order_state.rs`). Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка, рыночная продажа и
  FOK не меняются.

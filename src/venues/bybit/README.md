# venues/bybit — адаптер Bybit (API V5, только спот)

Реализует контракт `gateway/contract.rs` (решение 136). Только `category=spot`: фьючерсов, маржи и опционов нет
(ордер — `isLeverage=0`; права деривативов у ключа — только предупреждение в «Проверить подключение», решение 243). Чек-лист уроков BingX/MEXC и
как каждый закрыт — `docs/notes/bybit-integration-2026-11-04.md`.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://bybit-exchange.github.io/docs/v5/intro | Документация V5 (исходник — github.com/bybit-exchange/docs, коммит 76aa20a от 2026-11-03) |
| https://bybit-exchange.github.io/docs/v5/guide | Подпись (X-BAPI-*), ответ {retCode, retMsg, result}, адреса REST |
| https://bybit-exchange.github.io/docs/v5/rate-limit | 403 «access too frequent» (10 минут), 10006, заголовки X-Bapi-Limit*, лимиты эндпоинтов |
| https://bybit-exchange.github.io/docs/v5/error | Коды ошибок (UTA, Spot Trade, Asset) |
| https://bybit-exchange.github.io/docs/v5/ws/connect | WebSocket: адреса, auth, ping, пределы args (10 на запрос, 100 на соединение, 21000 символов) |
| https://bybit-exchange.github.io/docs/v5/acct-mode | Режимы аккаунта: classic недоступен, UTA 1.0 / 2.0 |
| github.com/bybit-exchange/pybit | Официальный SDK — сверка обработки snapshot/delta (непрерывность `u` SDK не проверяет) |

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки, секреты, HTTP, журнал, сырые сообщения, окна, состояние приватного потока; символ `CAKEUSDT` |
| `delist.rs` | Решение 226: делистинги — `stTag` = "1" («special treatment label») спот-пар GET /v5/market/instruments-info с venue.quote_asset — запись с признаком st (блок только при delist.st_block = да) + анонсы (delist_ann.rs) |
| `delist_ann.rs` | Решение 226 (уточнение 08.11): анонсы GET /v5/announcements/index?locale=en-US&type=delistings БЕЗ tag (спот с сентября 2026 — без тега Spot): в заголовке «delist», без тегов Derivatives / WEB3 и заголовков про фьючерсы / залог; монеты — из «Delisting of A, B», иначе со страницы url («Delisted trading pairs: HFTUSDT»); время — из title/description, иначе со страницы («… will end after Oct 28, 2026, 8:00AM UTC») |
| `http.rs` | HTTP-обмен со сроками gateway/http.rs и заголовками X-Bapi-Limit* |
| `rest.rs` | Подпись HMAC SHA256 (`timestamp+key+recv_window+query|body`), GET/POST, резервный адрес только при сбое сети |
| `resolve.rs` | Решение 231: исход операции «неизвестен» по «чем найти» из ошибки — ордер по своему ID / ID ордера (те же запрос, отмена и доведение, что у постановки); вывод (дополнение 08.11) — тем же совпадением «монета + сеть + адрес + сумма с момента отправки», что `transfers.rs` сразу после сбоя: ровно одна запись — создан, ноль — ядро спросит ещё, больше одной — человек |
| `reply.rs` | Разбор ответа; пауза 10 мин после HTTP 403; пауза эндпоинта до X-Bapi-Limit-Reset-Timestamp (Status=0, 10006) |
| `errors.rs` | retCode / HTTP → единые коды; «итог неизвестен» у ордера, вывода, перевода. Отказы вывода (решение 253, дополнение t82): 131083/131093/131066/131098 → InvalidAddress; 131065/131084/131086…131089/131094 → AccountRestricted; дополнение t85: 131095 (24 ч) → WithdrawLimit, у вывода 131004/131090…131092 → AccountRestricted; решение 263: 170035 «Submitted to the system for processing!» у ордера → «итог неизвестен» (поиск по orderLinkId) |
| `errors_fail.rs` | Сбои HTTP-обмена (`from_fail`, `fail_for`) — вынесены из `errors.rs` без изменения логики (решение 263); снаружи — `errors::from_fail` / `errors::fail_for` |
| `num.rs` | Числа из строк и чисел JSON без потери точности |
| `symbols.rs`, `symbols_parse.rs` | Ключ — монета и валюта пары (решение 770). Спот-пары instruments-info: basePrecision, tickSize, minOrderAmt, maxLimitOrderQty, status; maxMarketOrderQty — только для рыночной продажи (решение 662) |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs` | Снимок пар (SpotPairs), фоновое обновление, подписка (как MEXC) |
| `fees.rs` | Ставки taker/maker по паре (`/v5/account/fee-rate`, 5/s) фоном |
| `market.rs`, `ws.rs`, `ws_conn.rs` | WebSocket стаканов `orderbook.{N}.{SYM}`: пачки ≤10 args, ≤100 на соединение, ping, переподключение; решение 202 — учёт свежести для сторожа ядра (gateway/feed_reg.rs), переподписка одной пары (`unsubscribe` + `subscribe`) и переподключение одного соединения по команде сторожа |
| `depth.rs`, `local_book.rs` | Разбор кадров (serde со ссылками), локальный стакан snapshot+delta с проверкой `u`, пересинхронизация; решение 428 — `seq` кадра |
| `ws_book.rs`, `ws_lane.rs` | Решение 428: состояние сессии и разбор кадра (вынесены из `ws_conn.rs`): локальный стакан пары, отдача ядру через выбор источника, разрыв `u` — пересподписка (повтор раньше venue.ws_reconnect_pause_ms — переподключение), отказ подписки |
| `backup.rs`, `backup_side.rs`, `backup_kind.rs` | Решение 428: страховка стакана — по паре «основной / страховка»: основной синхронизирован — ядру он; разрыв, обрыв, отказ подписки — сразу стакан страховки (моложе venue.book_stale_ms, seq новее отданного); при смене источника ядру не seq ≤ отданного (внутри одного потока порядок держит `u`, ревью 428); сверка первых min(глубин) уровней при равном `seq` |
| `ws_give.rs`, `backup_log.rs` | Решение 428: отдача ядру под замком пары, потеря основного / страховки, настройка venue.book_backup_levels; счётчики и журнал `venue.book_backup` (1-е, 2-е, 4-е… событие вида) |
| `book.rs` | Стаканы в памяти, котировка на объём, свежесть соединения и пары; решение 213 — срок подтверждения тихой пары (`book_confirmed`) |
| `book_print.rs` | Решение 213: `GET /v5/market/orderbook` (limit = `venue.depth_levels`) — первые N уровней ответа и стакана в памяти (по содержимому) и `u` ответа (по номеру, только при глубине 1000) для подтверждения тихой пары ядром; Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа |
| `wallet.rs`, `networks_parse.rs` | Монеты и сети (`/v5/asset/coin/query-info`), запрос одной монеты, стоимость вывода |
| `deposit_addr.rs` | Адрес депозита (master), tag — «не поддерживается»; решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `deposits.rs` | Статус депозита по txID |
| `transfers.rs` | Вывод (forceChain=1, feeType=1, requestId, accountType = venue.withdraw_account), статус, поиск при неизвестном итоге ; расчётный шаг — requestId и время отправки сохраняются до POST (`settlement_intent::before_send`) |
| `settlement.rs` | Расчётный круг Base (USDC ↔ USDT): сверка символа заявки (baseCoin + quoteCoin — факт записанного instruments-info) и окончательный ордер только чтением по своему orderLinkId (realtime → history). Флаги (решение арбитра 28.11): ордер — да; вывод — да (requestId идемпотентен по документации и сохраняется до POST; поиска по requestId в истории нет — сверка совпадением монета/сеть/адрес/сумма, `resolve.rs`, ровно одна запись); зачисление на торговый счёт — да по решению Тиграна 28.11 (депозит аккаунта настроен на UNIFIED; переключат на FUND — флаг вернуть в false) |
| `fund_move.rs` | FUND → UNIFIED после зачисления (venue.deposit_to_spot) |
| `fund_lookup.rs` | Решение 577: поиск своего перевода при неизвестном исходе — query-inter-transfer-list по transferId |
| `withdraw_ready.rs` | Решение 528: контракт withdraw_ready — Σ withdrawableAmount счетов venue.withdraw_account ≥ суммы; только чтение; при venue.withdraw_ready_wait_ms [bybit] |
| `withdrawable.rs` | Решение 166: удержание вывода — `GET /v5/asset/withdraw/withdrawable-amount` (availableBalance − withdrawableAmount по счетам venue.withdraw_account); 131085 у вывода («delayed withdrawal») → WithdrawLocked (errors.rs) |
| `withdraw_address.rs` | До покупки: адресная книга `GET /v5/asset/withdraw/query-address` (chain, cursor) — есть запись адреса для этой сети (монета или baseCoin, без тега, status 0, addressType 0/2), иначе WithdrawRejected с сетями адреса в книге; живой KOR 29.11.2026 — 131002 «Withdraw address chain or destination tag are not equal» |
| `account.rs` | Балансы UNIFIED, баланс одной монеты, «Проверить подключение» (права, master, UTA, IP) |
| `all_balances.rs`, `all_balances_parse.rs` | Решение 144: панель «Балансы» — UNIFIED (wallet-balance), FUND (query-account-coins-balance), прочие счета (asset-overview: Earn, боты, копитрейдинг, займы…), параллельно, только чтение |
| `order_rules.rs` | Правила ордера — одни у ордера и check_order; предел цены price-limit (venue.price_limit_check); решение 662 — продажа ниже sellLmt — PriceOutOfRange |
| `trade.rs`, `order_state.rs`, `fills.rs` | Limit + IOC/FOK, ожидание итога (поток или REST), отмена по сроку, комиссия и её монета |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт; решение 662 — не больше maxMarketOrderQty |
| `user_stream.rs`, `user_stream_conn.rs`, `private_cache.rs` | Приватный поток order.spot, execution.spot, wallet (venue.private_stream) |
| `tap.rs`, `feed.rs` | Окна (решение 125): кадры стакана, publicTrade, стакан окна `orderbook.{venue.window_depth_limit}` |
| `price_band.rs` | Решение 392 (t180): границы цены лимитного ордера спота считает Bybit — GET /v5/market/price-limit?category=spot (buyLmt, sellLmt; контракт price_band); признак коридора — у каждой пары (symbols.rs) |

## Что важно знать

- Счёт: торговля и балансы — UNIFIED. Депозит по умолчанию приходит на FUND; решение Тиграна (04.11): в кабинете Bybit
  назначить зачисление депозита на UNIFIED (Set Deposit Account), `venue.deposit_to_spot` не задавать — бот перевод
  FUND → UNIFIED не делает. Запасной вариант остаётся: `venue.deposit_to_spot = да` → `deposit_to_trading` переводит
  FUND → UNIFIED (тогда нужно право Wallet: AccountTransfer). Прочитать счёт зачисления API не даёт (есть только запись),
  «Проверить подключение» его не проверяет.
- «Проверить подключение» пишет тип счёта явно: UTA 1.0 / UTA 1.0 pro / UTA 2.0 / UTA 2.0 pro (unifiedMarginStatus 3–6);
  classic (1) и прочее — отказ.
- Пробного ордера у спота нет (`/v5/order/pre-check` — только inverse/linear/option): `check_order` — только правила.
- Признака «торгуется через API» у пары нет: покупка/продажа через API = статус `Trading`.
- Процентная комиссия вывода (`withdrawPercentageFee` ≠ 0) ядром не учитывается — комиссия вывода такой сети «неизвестна».
- Изменения баланса ядру (решение 76) не шлются: wallet описывает только UNIFIED и без причины; депозит — опросом статуса.
- Непрерывность `u` у спота в документации не обещана; на живой записи 04.11 `u` шёл строго +1. Строгая проверка —
  `venue.book_seq_strict` (да — пропуск номера = разрыв → пересинхронизация; не задана — только рост `u`).
- Сторож пар (решения 202/213, 08.11): `feed_health` — scheduled = false, per_pair = true, **confirm = true**: по номеру
  `u` — только при `venue.depth_levels` = 1000 (Get Orderbook: «For spot, corresponds to u in the 1000-level WebSocket
  orderbook stream»; ветка main исходника документации пишет «200-level» — расхождение в docs/TASKS.md); иначе — по
  содержимому (первые N уровней `GET /v5/market/orderbook` против стакана в памяти). `seq` не используется. Лимит
  REST — 600 запросов за 5 с на IP на все запросы.
- Страховка стакана (решение 428): venue.book_backup_levels (1/50/200/1000, ≠ venue.depth_levels) — к каждому market-N
  соединение backup-N с теми же парами и другой глубиной («Supports different depths»; seq — «compare different levels
  orderbook data»). Сторожу ядра не показывается; окна пишут кадры основного. Та же глубина дважды в документации не
  описана — запрещена. Равный seq двух глубин = одно состояние книги — не подтверждено живой записью (docs/TASKS.md).

Факт бота (28.11.2026): `venue.withdraw_account` [bybit] = `UTA` — вывод с единого торгового счёта (Bybit сам переводит на Funding, документация Withdraw, accountType); `venue.deposit_to_spot` [bybit] не задан — депозит зачисляется на UNIFIED настройкой аккаунта.

## Решение 688: продажа отклонена по нижнему пределу цены

- `errors.rs` `low`, `mod.rs` `trade`, `../band_sell.rs`: отказ 170194, 170371, местный (ниже sellLmt) или ордер, отклонённый (Rejected) либо снятый (Cancelled) с нулём и причиной EC_ReachRiskPriceLimit (`trade.rs` `risk_cut`), — новый IOC по числу из текста, иначе по sellLmt (`price_band.rs`),
  иначе по стакану. 170192, 170193, 170372 (верхний предел) и снятый по другой причине ордер — прежний путь. Живых ответов нет. Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка,
  рыночная продажа и FOK не меняются.

# venues/kucoin — адаптер KuCoin (спот, Classic API)

Реализует контракт `gateway/contract.rs` (решение 137). Всё — только по официальной документации KuCoin; чек-лист
уроков BingX/MEXC и как каждый закрыт — `docs/notes/kucoin-integration-2026-11-04.md`.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://www.kucoin.com/docs-new/ (раздел Classic) | Документация: подпись, лимиты, эндпоинты, коды ошибок, WebSocket |
| https://www.kucoin.com/docs-new/authentication | Заголовки KC-API-*, строка подписи, шифрование passphrase |
| https://www.kucoin.com/docs-new/rate-limit-rule-classic | Ресурсные пулы, квоты за 30 с, 429000, пределы WebSocket |
| https://www.kucoin.com/docs-new/error-code/spot, …/error-code/http | Коды ошибок |
| https://www.kucoin.com/docs-new/websocket-api/base-info/introduction | welcome, ping/pong, subscribe/ack, токен 24 ч |
| https://github.com/Kucoin/kucoin-universal-sdk (v1.3.2, коммит c2f39bd от 2026-09-15) | Официальные OpenAPI-спецификации `spec/rest/api/*.json`, `spec/ws/*.json` (поля, пулы `x-api-rate-limit-pool`, веса, права `x-api-permission`, темы `x-topic`); подпись SDK и её тестовый вектор |
| https://www.kucoin.com/announcement/en-announcement-of-kucoin-api-upgrade-2026-06-03 | UTA и Classic: «Continue using the Classic API for Classic Account trading» |

Версия API: **Classic** (классический счёт). UTA API — отдельный слой для счёта в режиме Unified Trading Account
(переход по выбору: «Main accounts and sub-accounts can each be switched … independently»); адаптер его не использует —
счёт бота должен оставаться классическим (вопрос Тиграну — docs/TASKS.md).

## Счета KuCoin

- **main** (funding) — сюда приходит депозит (по умолчанию: «Deposit account type … the default is MAIN»), отсюда идёт
  вывод (код 115007 «withdrawals only come from the funds account»).
- **trade** — торговый счёт: на нём ордера и баланс бота (`GET /api/v1/accounts?type=trade`).
- Перевод main ↔ trade — Flex Transfer `POST /api/v3/accounts/universal-transfer` (type INTERNAL, право FlexTransfers);
  прежний `POST /api/v2/accounts/inner-transfer` в спецификации помечен «abandon». После зачисления — main → trade
  (`venue.deposit_to_spot`; не нужно, если адрес депозита сам зачисляет на TRADE), перед выводом — trade → main
  (`venue.withdraw_from_trade`).
- Решение Тиграна (04.11): адрес депозита BSC создаётся в кабинете с зачислением на TRADE; бот берёт именно его
  (`to = TRADE`), main → trade после депозита не нужен (`venue.deposit_to_spot` не задаётся). Адрес только MAIN при
  выключенном переводе — отказ «адрес зачисляет на MAIN» (монету не продать). Перед выводом trade → main —
  `venue.withdraw_from_trade = да`.
- «Проверить подключение» пишет тип счёта явно: Classic или UTA (`GET /api/ua/v2/account/mode`, selfAccountMode) и HF
  ли спот (`/api/v1/hf/accounts/opened`); UTA и не HF — отказ.

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки площадки, секреты (ключ, секрет, passphrase), HTTP, журнал, сырые сообщения |
| `delist.rs` | Решение 226: делистинги — метка `st` («Whether it is a Special Treatment symbol») пар GET /api/v2/symbols с venue.quote_asset — запись с признаком st (блок только при delist.st_block = да, уточнение 08.11) + анонсы (delist_ann.rs); справочник «тикер → символ» для сверки анонсов |
| `delist_ann.rs` | Решение 226 (уточнение 08.11): анонсы GET /api/v3/announcements?annType=delistings&lang=en_US&startTime (вес 20, 15 на странице): спотовые делистинги (в заголовке «delist», без futures-announcements и Earn); монеты — из «KuCoin Will Delist A and B on …» или со страницы annUrl («Название (ТИКЕР)», «Multiple Tokens»); время — из annDesc «at 8:00 on November 5, 2026 (UTC)», иначе со страницы |
| `sign.rs` | Подпись: Base64(HMAC-SHA256(timestamp+METHOD+путь?запрос+тело)), passphrase — HMAC-SHA256 секретом, KC-API-KEY-VERSION |
| `rest.rs` | REST: публичные и подписанные запросы, GET/DELETE — строка запроса (подпись до кодирования), POST — тело JSON; резерв только при сбое сети |
| `resolve.rs` | Решение 231: исход операции «неизвестен» по «чем найти» из ошибки — ордер по своему ID / ID ордера (те же запрос, отмена и доведение, что у постановки); вывод вне расчётного круга не ищется (исход выясняет человек), в круге Base — `settle_withdraw.rs` |
| `reply.rs` | Разбор ответа {code, data, msg}; 429000/HTTP 429 — пауза ресурсного пула (Public, Spot, Management) на окно 30 с |
| `errors.rs` | Коды KuCoin → единые коды (400001–400006, 400007, 411100, 429000, 200004, 115007, 260210, 500000, 230005 …). Отказы вывода (решение 253, дополнение t82): 110003 (суточный лимит) → WithdrawLimit (дополнение t85); 260210 (монета или аккаунт) — как раньше; дополнение t85: у вывода 411100/400700/200009 → AccountRestricted |
| `num.rs` | Числа и поля без потери точности |
| `symbols.rs`, `symbols_parse.rs` | Справочник пар `GET /api/v2/symbols` (ключ — монета и валюта пары, решение 770): enableTrading, аукцион, шаги baseIncrement/priceIncrement, baseMinSize/baseMaxSize, minFunds, коэффициенты комиссии |
| `sell_band.rs` | Решение 521: коридор продажи по нажатию человека — исполнение ≥ лучший bid × (1 − priceLimitRate); SpotPairState.price_band = None |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs`, `market.rs` | Снимок пар и SpotPairs, фоновое обновление справочника, подписка (как у MEXC, решение 131) |
| `fees.rs` | Ставки комиссии `GET /api/v1/trade-fees` пачками по 10 пар × коэффициент пары; котировка (решение 232) — комиссия в котируемой монете обеих сторон (Help: «full fee in the quote currency», факт 08.11 — USDT 42/42), KCS не читается |
| `wallet.rs`, `networks_parse.rs` | Монеты и сети `GET /api/v3/currencies` (разбор вне рабочих потоков, кэш за Arc), одна монета `GET /api/v3/currencies/{currency}` (решение 113), комиссия вывода |
| `deposit_addr.rs` | Адрес депозита `GET /api/v3/deposit-addresses` (кэш; memo — не поддерживается; счёт зачисления MAIN/TRADE); решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `deposits.rs` | Статус депозита `GET /api/v1/deposits` по хешу |
| `transfers.rs` | Вывод `POST /api/v3/withdrawals` (feeDeductType INTERNAL, метка попытки в remark), статус `GET /api/v1/withdrawals/{id}`, поиск по remark |
| `settle_withdraw.rs` | Расчётный круг Base (USDC): метка попытки вывода (remark) сохраняется до POST через `gateway/settlement_intent.rs`; после потери ответа — поиск в `GET /api/v1/withdrawals?currency=&pageSize=500` по remark + currency + chain (`Venue::resolve_withdraw`). Клиентского ID у Withdraw (V3) нет. Вне круга — без изменений |
| `fund_move.rs` | Перевод main ↔ trade (Flex Transfer) через книгу денег сделки (решение 577) |
| `fund_lookup.rs` | Решение 577: поиск своего перевода при неизвестном исходе — Account Ledgers, TRANSFER |
| `main_balance.rs` | Решение 577: свободно на main — защита чужих денег перед выводом |
| `withdraw_ready.rs` | Решения 528, 574: контракт withdraw_ready — свободно = main + trade (`GET /api/v1/accounts`; trade — при venue.withdraw_from_trade), lockedAmount квоты `GET /api/v1/withdrawals/quotas` > 0 — не готово; только чтение (без fund_move); действует при venue.withdraw_ready_wait_ms [kucoin] |
| `withdraw_quota.rs` | Решение 166: удержание вывода — `GET /api/v1/withdrawals/quotas` по котируемой монете, lockedAmount; 115008 у вывода → WithdrawLocked (errors.rs). Перед выводом на main переводится только недостающее (повтор вывода, fund_move.rs) |
| `account.rs` | Балансы trade (все и одной монеты), «Проверить подключение» (версия ключа, права; Margin/Futures/Unified — предупреждение, решение 243; IP, HF-счёт) |
| `all_balances.rs`, `all_balances_parse.rs` | Панель «Балансы» (решение 144, только чтение): Спот, Фонд (main), Фьючерсы (`/api/v1/account-overview-all` на `venue.futures_rest_url`, монеты `venue.futures_balance_currencies`), Маржа кросс и изолированная (`queryType=ALL`), Опционы, Earn — параллельно, сбой счёта — в его error |
| `order_rules.rs` | Правила ордера — одни у ордера и у `check_order` (решение 134); пробный `POST /api/v1/hf/orders/test` (`venue.order_test_first`) — только в проверке без исполнения (`check` → `probe`), перед настоящей покупкой и продажей нет (решение 412); решение 662 — цена лимитной продажи не глубже порога защиты: лучший покупатель из памяти × (1 − priceLimitRate) (`protected`) |
| `trade.rs`, `order_state.rs` | Ордер `POST /api/v1/hf/orders/sync` limit + IOC/FOK, итог по orderId (dealSize, dealFunds, fee, feeCurrency), отмена остатка, поиск по clientOid |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт |
| `bullet.rs` | Токен WebSocket (bullet-public / bullet-private): адрес, pingInterval, pingTimeout из ответа |
| `depth.rs` | Разбор кадров WS: welcome, pong, ack, error, снимок level2Depth5/50 |
| `ws.rs`, `ws_conn.rs`, `book.rs` | Соединения стаканов (темы по 100 символов, ≤ 400 тем), ping, стаканы в памяти и котировка; решение 202 — учёт свежести для сторожа ядра (gateway/feed_reg.rs), переподписка темы пары (`unsubscribe` + `subscribe`) и переподключение одного соединения по команде сторожа; решение 213 — срок подтверждения тихой пары (`book_confirmed`) |
| `ws_sess.rs`, `ws_fast.rs`, `ws_full.rs`, `fast_state.rs`, `local_book.rs`, `incr.rs`, `full_book.rs`, `fast_check.rs`, `fast_log.rs` | Решение 423: быстрый стакан со страховкой. Сессия (ws_sess.rs) разбирает кадры: снимки level2Depth5/50 — ядру, пока пара не на быстром стакане, иначе запас и сверка; изменения `/market/level2` (incr.rs) → локальный стакан (local_book.rs, калибровка https://www.kucoin.com/docs-new/3470068w0) со снимком Get Full OrderBook `GET /api/v3/market/orderbook/level2` (full_book.rs: подписанный, пул Spot, вес 3, одна очередь с темпом venue.full_book_per_sec; ws_full.rs — просьба и итог); разрыв, пересечённый стакан, расхождение (fast_check.rs — по времени биржи: timestamp снимка = time изменений, факт записи 04.11; ревью — два снимка подряд новее застывшего быстрого и не равны ему), переподписка → сразу снимок и пересинхронизация (ws_fast.rs); счётчики — одна строка журнала venue.book_fast (fast_log.rs). Не задана venue.full_book_per_sec — только снимки |
| `book_print.rs` | Решение 213 по содержимому: Get Part OrderBook `level2_20` / `level2_100` (наименьший не меньше `venue.depth_levels`) — первые N уровней ответа и стакана в памяти для подтверждения тихой пары ядром; Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа. Решение 751: самый полный стакан для продажи (`quote_deep`) — `snapshot_size` — level2_100 |
| `book_rest.rs` | t79 (дополнение 10.11 к 202/213, Тигран 10.11: согласовано): ответ REST сторожа (Get Part OrderBook, первые `venue.depth_levels` уровней) стаканом тихой пары «книга не менялась с переподписки» (контракт `book_from_rest`): время кадра пары — получение ответа, подтверждения нет (свежий `venue.book_stale_ms`), кадр пары после отправки запроса — не ставится, стакана нет — только у пары, подписанной в живой сессии (`bind` из ws_conn.rs); следующий кадр заменяет |
| `user_stream.rs`, `user_stream_conn.rs`, `account_update.rs` | Поток аккаунта: /account/balance → MarketEvent::Balance, /spotMarket/tradeOrdersV2 → сырой журнал |
| `tap.rs`, `feed.rs`, `tap_decode.rs` | Запись окна (решение 125): снимки стакана, /market/match, /market/level2 + снимок REST level2_20/100 |

## Что важно знать

- WebSocket: адрес — из bullet («the URL may change»), не настройка; токен на каждое подключение; клиент шлёт ping раз
  в pingInterval; тишина дольше pingInterval + pingTimeout — обрыв. Не больше 100 символов в теме, 400 тем на соединение,
  100 сообщений клиента за 10 с (`venue.ws_subs_per_sec` ≤ 10), до 800 соединений.
- Снимок N уровней приходит только при изменении рынка («If there is no change in the market, data will not be pushed»),
  поэтому `venue.book_stale_ms` у KuCoin необязательна.
- Лимиты REST: пулы Public (по IP), Spot и Management (по UID), квота за 30 с (VIP0: 2000 / 4000 / 2000). Заголовок
  `gw-ratelimit-reset` шлюзу не виден — пул ставится на паузу на всё окно 30 с.
- Функции контракта только для DEX отвечают `NotApplicable`.
- Сторож пар (решения 202/213, 08.11): `feed_health` — scheduled = false, per_pair = true, **confirm = true — по
  содержимому** (у кадра Level5/Level50 номера нет): первые `venue.depth_levels` уровней Get Part OrderBook против
  стакана в памяти (`book_print.rs`; `venue.depth_levels` > 100 — подтверждения нет, NotConfigured). Переподписка пары —
  unsubscribe + subscribe ВСЕЙ темы, в которой она подписана (до 100 пар): отписка одной пары из темы с несколькими
  символами в прочитанной документации не описана — вопрос в docs/TASKS.md. Запрос — вес 2 пула Public (по IP).

## Расчётный круг Base (USDT ↔ USDC)

Решение 539 (шаг 4, часть 3 удаления денежного круга): шаг круга (settlement_intent::scope) у бирж никто не ставит — запись своего ID ордера / вывода в журнал шага до POST удалена; флаги ниже остались как признаки брони денег cash_order (решение 517 п. 8), сверка по своему ID — для ошибок со «чем найти» и старых записей.

- `supports_settlement_withdrawal` — Withdraw (V3) без клиентского ID; своя метка попытки — `remark`, сохраняется до POST,
  ищется в истории выводов (`settle_withdraw.rs`). Перед выводом USDC с trade на main — `venue.withdraw_from_trade`.
- `supports_settlement_credit` — true безусловно (решение Тиграна 28.11.2026). Адрес депозита выбирается как в BSC
  (`deposit_addr.rs`: TRADE; MAIN — только при `venue.deposit_to_spot = да`); после зачисления ядро зовёт
  `deposit_to_trading`, и при адресе MAIN KuCoin переводит main → trade (решение 102, `fund_move::to_trade`).
- Сеть Base — `venue.base_network` (у KuCoin chainId `base`).

## Круг Base: аудит адаптеров (29.11.2026, ветка claude/settle-circle-venues)

- Сеть депозита (поле chain) — chainId справочника без учёта регистра; `withdrawal_status_for` — сеть и тикер заявки (../record_view.rs).

## Решение 688: продажа отклонена по нижнему пределу цены

- `errors.rs` `low`, `mod.rs` `trade`, `../band_sell.rs`: отказ 102429 «User price is below the protection price» — новый IOC выше реально отправленной цены: свежий порог защиты (`band.rs`, стакан из памяти), иначе цена
  по стакану. Не продано — прежний OrderRejected: человек, рыночного нет. Ответ с HTTP 5XX — прежний путь. Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка,
  рыночная продажа и FOK не меняются.

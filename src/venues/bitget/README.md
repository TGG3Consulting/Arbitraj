# venues/bitget — адаптер Bitget (спот, Classic API v2)

Реализует контракт `gateway/contract.rs` (решение 162). Всё — только по официальной документации Bitget; чек-лист
уроков (30 пунктов) и как каждый закрыт — `docs/notes/bitget-integration-2026-11-05.md`; анализ до кода —
`docs/notes/bitget-analysis-2026-11-05.md`.

## Официальные источники

Индивидуальный срок прежнего подтверждения при пропуске метки V3 хранит `classic_catalog.rs`. После его истечения публикуется причина запрета на ордер по известной паре V2. Пары Classic определяются при обновлении справочника. Статус `online` из v2 встречается и у Reality. Адаптер сверяет биржевой `symbol` с публичным `isReality` в каталоге SPOT v3 до подписки на стаканы Classic. Связь тикера с контрактом сети проверяется отдельно по справочнику монет.

| Источник | Что там |
| --- | --- |
| https://www.bitget.com/docs/classic/catalog | Каталог Classic v2 (старые адреса `/api-doc/...` молча ведут на обзор UTA) |
| https://www.bitget.com/docs/classic/rest-api | Подпись, заголовки ACCESS-*, HTTP-коды, лимиты (429, «6000/IP/Min»), права ключа |
| https://www.bitget.com/docs/catalog/classic-spot-market/classic-spot-market | Get Coin Info, Get Symbol Info, OrderBook |
| https://www.bitget.com/docs/catalog/classic-spot-trade/classic-spot-trade | Place Order, Cancel Order, Get Order Info (feeDetail), Fills |
| https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account | Assets, Info (authorities), Upgrade Status, BGB Deduct, Transfer, Deposit Address/Records, Withdraw, Withdrawal Records, Modify Deposit Account |
| https://www.bitget.com/docs/catalog/classic-common-public/classic-common | Trade Rate, All Trade Rate, Server Time |
| https://www.bitget.com/docs/catalog/classic-common-account/classic-common-account | Funding Assets, All Account Balance, Bot Assets |
| https://www.bitget.com/docs/classic/websocket/intro | Адреса WS, вход, ping/pong, лимиты подписок |
| https://www.bitget.com/docs/classic/websocket/spot/public/Depth-Channel | books1 / books5 / books15 / books, seq |
| https://www.bitget.com/legacy-docs/classic/best-practices | Правило clientOid, жизненный цикл IOC |
| https://www.bitget.com/docs/api/error-code | Коды ошибок — «Demo error codes», только 7 кодов |
| https://github.com/BitgetLimited/v3-bitget-api-sdk | Официальный SDK: `bitget-python-sdk-api/bitget/utils.py` (подпись — вектор теста), `ws/bitget_ws_client.py` |

Версия API: **Classic v2** (классический счёт). UTA (`/api/v3`) — без справочника монет с сетями; счёт в режиме UTA
«Проверить подключение» отвергает (upgrade-status = success).

## Счета Bitget

- **spot** — торговля и баланс бота (`/api/v2/spot/account/assets`).
- **p2p** («P2P/funding account») — фонд. На какой счёт зачисляется депозит и с какого идёт вывод, в документации Classic
  **не сказано**. Варианты: в кабинете (или `POST /api/v2/spot/wallet/modify-deposit-account`) назначить зачисление
  монеты на spot; либо `venue.deposit_to_spot` = да (после зачисления p2p → spot) и, если вывод только с фонда,
  `venue.withdraw_from_trade` = да (перед выводом spot → p2p). Перевод — `POST /api/v2/spot/wallet/transfer`, право wtow.
- Вывод — только на адреса из адресной книги кабинета (код 11000) и только с IP из белого списка ключа.

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки, секреты (ключ, секрет, passphrase), HTTP, журнал, сырые сообщения |
| `delist.rs` | Решение 226: делистинги — `offTime` («Symbol off time») пар GET /api/v2/spot/public/symbols с venue.quote_asset; живая сверка 08.11: ALPINE, QUBIC 13.11 10:00 UTC = анонс «Notice of Delisting 2 Spot Trading Pairs on November 13, 2026»; + анонсы (delist_ann.rs), справочник «тикер → символ» для их сверки |
| `delist_ann.rs` | Решение 226 (уточнение 08.11): анонсы GET /api/v2/public/annoucements?annType=symbol_delisting&language=en_US&startTime (10 на странице, курсор annId, только за месяц, 20 / с): «Notice of Delisting N Spot Trading Pairs on …» — тикеров в заголовке нет, annDesc «Deprecated»: пары и время со страницы annUrl («… (spot trading) on November 13, 2026, 10:00 AM (UTC): ALPINE/USDT; QUBIC/USDT») |
| `sign.rs` | Подпись: Base64(HMAC-SHA256(timestamp+METHOD+путь?запрос+тело)), заголовки ACCESS-* |
| `rest.rs` | REST: параметры по имени без кодирования (как SDK), POST — тело JSON, locale; резерв только при сбое сети; решение 201 — ручная работа ждёт конец паузы 429 эндпоинта |
| `resolve.rs` | Решение 231: исход операции «неизвестен» по «чем найти» из ошибки — ордер по своему ID / ID ордера (те же запрос, отмена и доведение, что у постановки); вывод — по своему ID в истории выводов |
| `rest_book.rs` | Решение 201: снимок стакана REST GET /api/v2/spot/market/orderbook для котировки исполнения при тихом стакане потока; Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа. Решение 751: самый полный стакан для продажи (`quote_deep`) — `snapshot_rows` — limit 150, без put_rest: сигналам и покупке не виден |
| `book_print.rs` | Решение 213 по содержимому (Тигран 08.11): тот же запрос (type step0, limit = `venue.depth_levels`) — первые N уровней ответа и стакана в памяти для подтверждения тихой пары ядром (core/feed_print.rs); в память снимок не кладётся |
| `reply.rs` | Разбор {code "00000", msg, data}; 429 — пауза всех запросов на Retry-After или venue.rate_limit_pause_ms |
| `errors.rs` | Коды Bitget и HTTP-статусы → единые коды (429, 401, 403, 5XX, 11000, остальное — отказ по операции). Отказы вывода (решение 253, дополнение t82): 11000/40938 → InvalidAddress (было WithdrawRejected) |
| `num.rs` | Числа и флаги-строки ("true"/"false") без потери точности |
| `symbols_usdc_tests.rs` | Тест минимума пар к USDC и USDT на записях 03.12.2026 |
| `symbols.rs`, `symbols_parse.rs` | Ключ — монета и валюта пары (решение 770). Справочник пар: status, шаги из pricePrecision / quantityPrecision, minTradeUSDT (пары к USDT), minOrderAmount UTA (пары к другой котируемой монете); maxMarketOrderValue (пары к USDT) — только для рыночной продажи (решение 662) |
| `sell_band.rs` | Решение 521: коридор продажи по нажатию человека — лимит ≥ lastPr (/api/v2/spot/market/tickers) × (1 − sellLimitPriceRatio); SpotPairState.price_band = None |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs`, `market.rs` | Снимок пар и SpotPairs, фоновое обновление справочника, подписка (решение 131) |
| `fees.rs` | Ставки ключа all-trade-rate одним запросом; скидка BGB (deduct-info) — расчёт по обычной ставке |
| `wallet.rs`, `networks_parse.rs` | Монеты и сети Get Coin Info (весь — вне рабочих потоков, за Arc; одна монета ?coin=), комиссия вывода |
| `deposit_addr.rs` | Адрес депозита (кэш; tag — не поддерживается); решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `records.rs`, `deposits.rs`, `transfers.rs` | Окно истории venue.history_window_s; статус депозита по хешу; вывод со своим clientOid, статус и поиск |
| `fund_move.rs` | Перевод spot ↔ p2p по настройкам |
| `fund_lookup.rs` | Решение 577: поиск своего перевода при неизвестном исходе — transferRecords по clientOid |
| `account.rs` | Балансы спота (все и одной монеты), «Проверить подключение» (authorities — лишние права только предупреждение, решение 243; IP, Classic/UTA, BGB) |
| `all_balances.rs` | Панель «Балансы»: Спот, Фонд, Боты (спот, фьючерсы), итог всех счетов в USDT |
| `order_rules.rs` | Правила ордера — одни у ордера и у `check_order` (решение 134); пробного ордера нет |
| `trade.rs`, `order_state.rs`, `order_fee.rs` | Ордер limit + ioc/fok, итог по orderInfo, отмена остатка, поиск по clientOid, комиссия из feeDetail — по монетам: BGB и остаток в получаемой монете (решение 219) |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт; решение 662 — сумма не больше maxMarketOrderValue (пары к USDT) |
| `depth.rs`, `ws.rs`, `ws_conn.rs`, `book.rs` | Стаканы books1/5/15 снимками, отсев по seq (решение 109), ping, котировка; решение 202 — учёт свежести для сторожа ядра (gateway/feed_reg.rs), переподписка одной пары (unsubscribe + subscribe) и переподключение одного соединения по команде сторожа |
| `book_decided.rs` | Решение 217: снимок стакана для `quote_snapshot` — тот же, по которому котировали (поток или снимок REST котировки исполнения у пары без потока, решение 201; не старше feed.stale_after_ms), без запросов |

## Расчётный круг USDC Base (gateway/contract.rs)

Решение 539 (шаг 4, часть 3 удаления денежного круга): шаг круга (settlement_intent::scope) у бирж никто не ставит — запись своего ID ордера / вывода в журнал шага до POST удалена; флаги ниже остались как признаки брони денег cash_order (решение 517 п. 8), сверка по своему ID — для ошибок со «чем найти» и старых записей.

- `supports_settlement_withdrawal` = true: свой clientOid сохраняется через `settlement_intent::before_send` ДО перевода
  spot → p2p (`venue.withdraw_from_trade`) и до POST вывода — повтор шага ведёт сверка по clientOid в истории выводов
  (`resolve.rs`), а не второй перевод и второй вывод. Сеть — `venue.base_network` (у Bitget `BASE`).
- `supports_settlement_credit` = **true** — решение Тиграна 28.11.2026. На какой счёт зачисляется депозит, документация
  Classic не говорит (поля счёта нет ни в Get Deposit Address, ни в Get Deposit Records; Modify Deposit Account —
  только запись). Поэтому в круге Base, как в BSC, ядро после зачисления вызывает `deposit_to_trading`, и Bitget
  переводит p2p → spot по `venue.deposit_to_spot` (решение 102, `fund_move::to_spot`).

## Чего нет и почему (вопросы Тиграну)

- **Поток аккаунта (баланс по WS, решение 76)** — страница приватного канала баланса спота Classic не читается
  (переадресация на UTA), а время входа противоречиво (текст — мс, пример Java и SDK — секунды). Зачисление — по
  `deposit_status` (REST). `venue.balance_events` у Bitget не действует.
- **Окна (решение 125, window_tap)** — не подключены (контракт отвечает NotApplicable); канал сделок и снимки — при
  следующем шаге.
- **Удержание вывода (решения 150, 166)** — статуса «предварительно зачислено» и «сколько можно вывести» в документации нет → `withdraw_hold` отвечает «неизвестно» (умолчание контракта; проверка не блокирует, страхует повтор вывода). Кода «заблокировано для вывода» в «Demo error codes» нет — WithdrawLocked не выдаётся.
- **Скидка BGB** — размер скидки не описан: расчёт всегда по обычной ставке (худший случай), факт — из feeDetail.
- **buyLimitPriceRatio / sellLimitPriceRatio** — от какой цены считать, не определено: не проверяются, отказ даст биржа.
- **extraWithdrawFee ≠ 0** — как считать долю (из суммы или сверху), не описано: комиссия неизвестна, вывода нет.

## Что важно знать

- WebSocket: адрес — `venue.ws_url`; «ping» строкой раз в `venue.ws_ping_ms` (< 2 мин), тишина `venue.ws_silence_ms`;
  subscribe и unsubscribe — по 50 за 5 с, ping — 10 за 5 с (на соединение, каждый вид отдельно; сверка 08.11), запрос подписки ≤ 4096 байт, ≤ 1000 каналов на соединение (совет — < 50), 240 подписок в
  час на соединение — подписка только при подключении.
- Лимиты REST: свои на каждом эндпоинте («N times/1s» по UID или IP), общий 6000/IP/мин; Retry-After не описан.
- Функции контракта только для DEX отвечают `NotApplicable`.
- Сторож пар (решения 202/213, 08.11): `feed_health` — scheduled = false, per_pair = true, **confirm = true — по
  содержимому** (Тигран 08.11, `book_print.rs`): номер не сравнивается — `seq` описан только у кадра WebSocket, связи с
  ответом `GET /api/v2/spot/market/orderbook` в документации нет; сравниваются первые `venue.depth_levels` уровней
  ответа (type step0, limit = `venue.depth_levels`) и стакана в памяти: равны — тихая пара подтверждена
  (`book_confirmed`, book.rs), нет — переподписка пары. Запрос делит «20 times/1s (IP)» с котировкой исполнения
  (решение 201). Каждая переподписка пары — 1 из 240 запросов подписки в час на соединение.

## Круг Base: аудит адаптеров (29.11.2026, ветка claude/settle-circle-venues)

- Отказ POST вывода после spot → p2p — возврат p2p → spot (`fund_move::undo_funding`). Статус для заявки — окно от времени заявки (`withdrawal_status_since`), сеть и тикер заявки (../record_view.rs). Сбой поиска вывода по clientOid — сбой, не «не найден». Депозит — по всем страницам окна (idLessThan).

## Решение 688: продажа отклонена по нижнему пределу цены

- `errors.rs` `low`, `mod.rs` `trade`, `../band_sell.rs`: отказ 43008, 43040 — новый IOC по числу из текста, иначе по последней цене × (1 − sellLimitPriceRatio) (`sell_band.rs`), иначе по стакану. 40816 и верхний
  предел — прежний путь. Живых ответов нет. Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка,
  рыночная продажа и FOK не меняются.

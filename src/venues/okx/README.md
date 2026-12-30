# venues/okx — адаптер OKX (спот, API v5)

Реализует контракт `gateway/contract.rs` (решение 161). Только спот: `instType=SPOT`, ордер `tdMode=cash`, режим счёта
Spot (`acctLv = 1`). Всё — только по официальной документации OKX; разбор перед подключением —
`docs/notes/okx-analysis-2026-11-05.md`, как закрыт каждый из 30 уроков — `docs/notes/okx-integration-2026-11-05.md`.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://www.okx.com/docs-v5/en/ | Документация v5: подпись, лимиты, эндпоинты, WebSocket, коды ошибок (одна страница; разделы названы по оглавлению) |
| https://www.okx.com/docs-v5/log_en/ | Журнал изменений: домен openapi.okx.com, закрытие порта 8443, checksum стакана = 0 |
| https://github.com/okxapi/python-okx (v0.4.4) | Официальный SDK: `okx/utils.py` (подпись, время), `okx/websocket/WsUtils.py` (вход WebSocket) |
| https://www.okx.com/en-us/help/trading-fee-rules-faq | Скидки за OKB нет |

Из среды разработки `www.okx.com` закрыт прокси — документация прочитана пересказчиком, живых ответов нет. **Каждое
поле сверить на живых записях** (команды — `tests/README.md`, раздел OKX).

## Домен API — настройкой

Домен зависит от сущности счёта («Overview → Production Trading Services»): основной `https://openapi.okx.com`
(WebSocket `wss://ws.okx.com/ws/v5/{public,private,business}`), EEA — `eea.okx.com`, US — `us.okx.com`. Адаптер домен
не выбирает: `venue.rest_url`, `venue.ws_url` (public), `venue.ws_business_url` (business) задаёт Тигран.

## Счета OKX

- **Trading (18)** — ордера и баланс бота (`GET /api/v5/account/balance`).
- **Funding (6)** — вывод только отсюда («Only supported withdrawal of assets from funding account»).
- Депозит зачисляется на счёт адреса (`to` у `GET /asset/deposit-address`): адрес с `to = 18` берётся первым. Адрес
  только с `to = 6` — при `venue.deposit_to_spot = да` (после зачисления перевод 6 → 18), иначе отказ с причиной.
- Перевод — `POST /api/v5/asset/transfer` (type 0) и проверка `GET /asset/transfer-state` до success / failed
  (`venue.transfer_poll_ms`, `venue.transfer_wait_ms`): ответ на перевод не значит «переведено».
- Перед выводом при `venue.withdraw_from_trade = да` — перевод 18 → 6.

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Реализация контракта `Venue` |
| `ctx.rs` | Окружение: настройки площадки, секреты (ключ, секрет, passphrase), HTTP, журнал, сырые сообщения |
| `delist.rs` | Решение 226: делистинги — `expTime` спот-инструментов GET /api/v5/public/instruments («instrument offline time when there is … manual offline») + анонсы (delist_ann.rs); сбой анонсов — warnings, справочник действует |
| `delist_ann.rs` | Решение 226 (уточнение 08.11): анонсы GET /api/v5/support/announcements?annType=announcements-delistings (Accept-Language en-US, 20 на странице, 5 запросов / 2 с): «OKX to delist A, B and C spot trading pairs»; монеты — из заголовка или со страницы url («selected USDⓈ»); время — только со страницы (таблица «пара | October 3, 2026, 08:00 - 10:00 UTC» — начало окна, у каждой пары своё) |
| `sign.rs` | Подпись Base64(HMAC-SHA256(timestamp+METHOD+путь?запрос+тело)), время ISO 8601 с мс, вход WebSocket |
| `rest.rs` | REST: публичные и подписанные GET/POST, строка запроса = строка подписи; резерв только при сбое сети |
| `reply.rs` | Разбор {code, msg, data} и sCode/sMsg; 50011/50013/50040/50061/58102, HTTP 429 — пауза пути (`venue.rate_limit_pause_ms`) |
| `errors.rs` | Коды OKX → единые коды (501xx ключ и время, 51008 баланс, 58207 адрес вне списка, 58237 rcvrInfo …). Отказы вывода (решение 253, дополнение t82): 58203/58207/58213/58221/58222/58254 → InvalidAddress; 58011/58204/58208…58210/58217/58219/58230/58232/58233/58235/58237…58240/58248/58252/59504/59519/59550 → AccountRestricted; дополнение t85: 58201/58256/58257/58258 (сутки / месяц) → WithdrawLimit, у вывода 58004 → AccountRestricted |
| `num.rs` | Числа и поля без потери точности («» — нет значения) |
| `symbols.rs`, `symbols_parse.rs` | Ключ — монета и валюта пары (решение 770). Справочник `GET /api/v5/public/instruments?instType=SPOT`: tickSz, lotSz, minSz, maxLmtSz, state, ruleType; maxMktAmt и maxMktSz — только для рыночной продажи (решение 662) |
| `pairs.rs`, `pairs_watch.rs`, `subs.rs`, `market.rs` | Снимок пар и SpotPairs, фоновое обновление, подписка; соединений ≤ 3/с, ≤ 30 на канал |
| `fees.rs` | Ставки `GET /api/v5/account/trade-fee` по паре фоном: строка feeGroup с groupId пары из справочника, группы нет — общие taker / maker (решение 770) (≤ 2/с; ставка = −taker — у OKX комиссия отрицательна) |
| `wallet.rs`, `networks_parse.rs` | Монеты и сети `GET /api/v5/asset/currencies` (с ключом; весь — вне рабочих потоков; одна — `ccy=`), chain OKX по сети ядра, комиссия вывода |
| `deposit_addr.rs` | Адрес депозита (кэш; Trading раньше Funding; tag/memo — не поддерживается); решение 411 — память под отпечатком ключа API (gateway/addr_book.rs), режимы «только память» / «только биржа» |
| `deposits.rs` | Статус депозита по txId; удержания вывода — депозиты в state 1 «deposit credited» (решение 150). Решение 166: кода «заблокировано для вывода» в таблице кодов не сверено (сайт документации недоступен из сессии) — WithdrawLocked не выдаётся |
| `transfers.rs` | Вывод `POST /asset/withdrawal` (dest 4, clientId, amt = сумма − fee), статус и поиск по clientId |
| `fund_move.rs` | Перевод Funding ↔ Trading с проверкой transfer-state |
| `fund_lookup.rs` | Решение 577: поиск своего перевода по clientId (transfer-state, 10 запросов/с), свободно на Funding |
| `withdraw_ready.rs` | Решение 528: контракт withdraw_ready — funding availBal + maxWd (`GET /api/v5/account/max-withdrawal`) ≥ суммы; только чтение (перевод trading → funding делает вывод); при venue.withdraw_ready_wait_ms [okx] |
| `account.rs` | Балансы Trading (все и одной монеты), «Проверить подключение» (`/account/config`: perm, acctLv, uid = mainUid, feeType, IP) |
| `all_balances.rs` | Панель «Балансы» (решение 144): Trading, Funding, Simple Earn, итоговая оценка — параллельно, только чтение |
| `order_rules.rs` | Правила ордера — одни у ордера и `check_order` (решение 134); пробного ордера для спота нет |
| `trade.rs`, `order_state.rs`, `order_result.rs`, `resolve.rs` | Ордер limit-цены типа ioc/fok со своим clOrdId, итог по ordId (accFillSz, avgPx, fee, feeCcy; пустая строка avgPx «If none is filled» — не исполнился, решение 264), отмена остатка, поиск по clOrdId; итог неизвестен — PendingRef и позднее выяснение по ordId / clOrdId (решение 231, `resolve.rs`) |
| `market_sell.rs` | Решение 268: рыночная продажа (контракт `trade_market_sell`) — ордер типа «market» на количество базовой монеты после отказа лимитного ордера «цена вне диапазона»; правила пары и разбор итога — те же, что у лимитного (`order_rules.rs`, `trade.rs`); код PriceOutOfRange рыночный ордер не отдаёт; решение 662 — сумма не больше рыночного предела (maxMktAmt, maxMktSz) |
| `depth.rs` | Разбор кадров WS: pong, event (subscribe/login/error/notice), books5, books, данные каналов |
| `local_book.rs` | Локальный стакан канала books: снимок + изменения, prevSeqId = прежний seqId, пустой кадр «живо» |
| `ws.rs`, `ws_conn.rs`, `ws_req.rs`, `book.rs` | Соединения стаканов: подписка запросами ≤ 64 КБ, «ping», разрыв → пересподписка пары, стаканы в памяти и котировка; решение 202 — учёт свежести для сторожа ядра (gateway/feed_reg.rs), переподписка одной пары (unsubscribe + subscribe, `ws_req.rs resub`) и переподключение одного соединения по команде сторожа; решение 213 — срок подтверждения тихой пары (`book_confirmed`) |
| `backup.rs`, `failover.rs` | Решение 429 — страховка стакана: при канале books те же пары ещё и в books5 на соединениях backup-N; быстрый стакан потерял синхронизацию (разрыв prevSeqId, обрыв, отказ подписки, переподписка сторожем) — ядру сразу снимок books5 из памяти (не старше venue.book_stale_ms, не старее отданного по ts), после пересинхронизации — снова books; счёт переключений — журнал venue.book_backup (venue.book_backup_log_s) |
| `book_print.rs` | Решение 213 по содержимому: `GET /api/v5/market/books` (sz = `venue.depth_levels`) — первые N уровней ответа и стакана в памяти для подтверждения тихой пары ядром; Решение 238: тот же запрос — снимок стакана для ордера (`snapshot`, контракт `quote_rest`), все уровни ответа |
| `user_stream.rs`, `user_stream_conn.rs`, `deposit_event.rs` | Поток аккаунта на business: вход, deposit-info → MarketEvent::Balance (депозит с txId) |
| `price_band.rs` | Решение 392 (t180): границы цены считает OKX — GET /api/v5/public/price-limit (buyLmt, sellLmt, enabled; контракт price_band); SPOT — только по ссылке из раздела «Get instruments». НЕ ПОДКЛЮЧЕНО (ревью Н5): контракт price_band не реализован, ядру коридор не отдаётся до живой записи ответа для SPOT |
| `sell_band.rs` | Решение 521: коридор продажи по нажатию человека — sellLmt (/api/v5/public/price-limit, разбор price_band.rs), рынок ≥ лучший bid × 0,95 (справка iii-price-limit-rules); SpotPairState.price_band = None |

## Что важно знать

- Пинг — строка `ping` после `venue.ws_ping_ms` без кадров (< 30 000 мс: сервер рвёт молчащее дольше 30 с); тишина
  дольше `venue.ws_silence_ms` — обрыв. Предел 480 запросов subscribe/unsubscribe/login в час на соединение — при
  исчерпании переподключение. Числа каналов на соединение в документации нет — `venue.ws_symbols_per_conn` по живому
  отказу (коды закрытия 4008/4009).
- `checksum` стакана устарел («fixed to 0») — целостность по prevSeqId/seqId.
- Минимальной суммы ордера в справочнике нет — отказ биржи 51020; maxLmtAmt — в USD, правилами не сверяется.
- Скидки за OKB нет (урок 23 неприменим); «Проверить подключение» требует feeType = 0 (комиссия в получаемой монете).
- Решение 232: котировка (`book.rs`) — комиссия покупки в монете от количества, продажи в USDT от суммы («When you buy on the
  order book, the fee is charged in the crypto you bought», Help «Trading Fee Rules FAQ»); раньше — USDT у обеих сторон.
- Вывод — только на проверенные адреса из кабинета OKX (58207); `rcvrInfo` (Travel Rule) не отправляется — 58237 =
  отказ с причиной (вопрос Тиграну).
- Каналы торгового счёта `account` / `balance_and_position` причину «депозит» не сообщают — не используются; зачисления —
  deposit-info. Итог ордера — опросом REST (канал `orders` «Data will not be pushed when first subscribed»).
- Сторож пар (решения 202/213, 08.11): `feed_health` — scheduled = false, per_pair = true, **confirm = true — по
  содержимому**: seqId ответа REST стакана и seqId кадра в документации не связаны (фраза о связи — только у books-rpi
  и SBE); сравниваются первые `venue.depth_levels` уровней ответа и стакана в памяти (`book_print.rs`). Запрос — «40
  requests per 2 seconds» на IP. Без изменений книги кадр пары — раз в ~60 с («Around 60 seconds»: books5 — повтор
  снимка, books — пустой кадр).
- Запись окна (решение 125) для OKX не сделана — `window_tap` отвечает NotApplicable (по умолчанию контракта).
- Функции контракта только для DEX отвечают `NotApplicable`.

## Решение 688: продажа отклонена по нижнему пределу цены

- `errors.rs` `low`, `mod.rs` `trade`, `../band_sell.rs`: отказ 51138, 51006 — новый IOC по числу из текста 51138, иначе по sellLmt (`price_band.rs` read, без кэша), иначе по стакану. 51137 — прежний путь. Живых ответов нет. Не больше stuck.unsent_retries_max новых ордеров; 0 или не задана — прежний путь. Покупка, рыночная продажа и
  FOK не меняются.

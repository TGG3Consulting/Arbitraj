# venues/bsc_dex/directory — справочник пулов от индексатора (решение 58)

Список пулов монеты берётся у индексатора по REST (как справочник монет BingX). С решения 121 (C3) второй источник —
поиск по фабрикам на своём узле (`pools/factory_scan.rs`, `index.factory_scan`): найденное — в поле `factory` состояния и в
ту же проверку. HTTP 404 по монете — сведение «индексатор не знает пулов монеты» (`note`, Info), не ошибка (C2).
Индексатор — **только справочник адресов**: цены и состояние пулов — со своего узла (подписки logs + чтение состояния).
Основной источник — GeckoTerminal / CoinGecko on-chain; DexScreener — второй источник позже.

## Официальные источники

| Источник | Что там |
| --- | --- |
| https://docs.coingecko.com/demo/reference/top-pools-contract-address | `GET /onchain/networks/{network}/tokens/{token_address}/pools`: `page`, `include=base_token,quote_token,dex`, «up to 20 pools per page», >10 страниц — тариф Analyst, ключ `x-cg-demo-api-key`, поля пула |
| https://docs.coingecko.com/demo/reference/endpoint-overview | `GET /onchain/networks/{network}/dexes` и прочие эндпоинты Demo |
| https://docs.coingecko.com/docs/keyless-public-api | Без ключа: `https://api.geckoterminal.com/api/v2`, ≈10 запросов в минуту; заголовки ключей Demo `x-cg-demo-api-key`, Pro `x-cg-pro-api-key` |
| https://docs.coingecko.com/docs/errors-and-rate-limits | Лимиты в минуту, ошибки тоже считаются, превышение — 429 |
| https://brand.coingecko.com/resources/attribution-guide | Подпись: «On-chain data provided by GeckoTerminal» → https://www.geckoterminal.com |
| tests/data/indexers_2026-10-24 | Живые ответы: формат пулов и DEX, PoolId у V4/Infinity, 400 на странице за пределами |

## Файлы

| Файл | Что делает |
| --- | --- |
| `mod.rs` | Состояние справочника (очередь, DEX индексатора, пулы по монетам и из событий, итог по пулу, взятые и исключённые пулы), отбор пар с USDT/промежуточными |
| `banned_now.rs` | Решение 409 (t194): снимок исключённых пулов (Snap.banned) за ArcSwap — `Directory::banned` на горячем пути котировки без замка справочника, причина Arc<str>; remove — снятие запрета (Directory::unban, аудит settle-node п. 9) |
| `gt_parse.rs` | Разбор ответов: страница пулов (data + included), страница DEX (links.next), текст ошибки; pool_id — составной id индексатора (Ekubo, Carbon) → PoolId (решение 687) |
| `gt_http.rs` | GET к индексатору: адрес, ключ в заголовке, очередь, сырой журнал, коды ответа; 400 на странице > 1 — «страниц больше нет»; 404 — исход NotFound (по монете — «не знает пулов», решение 121) |
| `limit.rs` | Темп: 60 / index.requests_per_min секунд на запрос; 429 — правило шлюза RateLimited (как у узла); исчерпан счёт вызовов — без повтора |
| `fetch.rs` | Запросы: пулы монеты по страницам, список DEX сети по links.next |
| `refresh.rs` | Обновление: монеты, у которых подошёл срок index.refresh_s, по страницам; список DEX; ошибки — в интерфейс и журнал (dex.index); решение 449 — проход сразу после разблокировки/изменения секретов (secrets::vault::changes), остановка прохода (секреты, настройка) срок не сдвигает; restore_factory (restore.rs) — пулы поиска по фабрикам из SQLite при старте подписки, до проверки настроек индексатора (аудит settle-node п. 2); исчерпан счёт вызовов поставщика — проход остановлен, остальные монеты — следующим проходом через index.error_retry_s |
| `due.rs` | Сроки обновления справочника: ближайшая монета или список DEX (у монеты с ошибкой и у неудачного списка DEX — index.error_retry_s); ошибки, которые останавливают проход; calls_spent — исчерпан счёт вызовов поставщика (settle-base-discovery п. 1) |
| `restore.rs` | Состояние при старте подписки: монеты и встречные токены (prepare), ответы индексатора из SQLite (restore), пулы поиска по фабрикам из SQLite (restore_factory) — вынесено из refresh.rs, вызывается через refresh::* |
| `store.rs` | Ответы в SQLite (venue_state): после перезапуска свежие монеты не спрашиваются |
| `boot.rs` | Окончен ли первый проход справочника подписки (индексатор, поиск по фабрикам, обработка их монет) — сводки первого прохода проверок ждут его (ревью 28.11.2026, С2) |
| `store_factory.rs` | Пулы поиска по фабрикам в SQLite (по chainId и монете) и восстановление до стартовой проверки на узле (ревью 28.11.2026, Б4) |
| `view.rs` | Справочник для интерфейса (pool_directory): пулы с итогом, нативный BNB — «не поддержан», пулы из событий создания и найденные фабриками, итог поиска по фабрикам (взято — по итогу проверки) |
| `native_rows.rs` | Решение 584, дополнение И (Н-И2): строки индексатора со встречной 0x0 у DEX Uniswap V4 / Infinity с dex.v4_native_exec и Ekubo (решение 687) — 0x0 → обёртка (область DEX до проверки встречной); без включателя строк нет. |
| `check.rs` | Часть «Проверить подключение» DEX: первая страница списка DEX сети |

## Расход запросов

Монета — `1…index.pages_per_token` запросов раз в `index.refresh_s` (страница короче `index.page_size` — последняя);
список DEX сети — 1–2 запроса за тот же срок. Demo: 10 000 в месяц — например 200 монет × 2 страницы раз в сутки ≈ 12 000,
значит интервал около 1,5 суток или Basic.

Ключ `index.api_key` — один секрет на все площадки DEX (secrets/mod.rs), поэтому месячный счёт вызовов и лимит в минуту
делят все сети (BSC, Base, Ethereum). Счёт расходуют только успешные ответы: «Each successful request (HTTP 200) deducts
1 credit from your monthly quota» (https://docs.coingecko.com/demo/reference/authentication). Исчерпан — 429 с
«You've reached N calls limit» (код поставщика 10006 в записанных ответах; в официальной таблице кодов его нет, время
сброса счёта в документации не указано): проход справочника останавливается (refresh.rs), повтор — index.error_retry_s.
Пулы монет в это время — прежние из SQLite, поиск по фабрикам (index.factory_scan) и события создания (created.rs).

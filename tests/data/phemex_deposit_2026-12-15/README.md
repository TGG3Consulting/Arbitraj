# Phemex 2026-12-15 — записанные ответы инцидента FLOKI (решение 562)

Откуда: сырой журнал живого бота (`raw/phemex/*.jsonl.zst`, строка `{"t": мс, "c": соединение, "m": текст}`), окно
15.12.2026 22:29:50–22:35:00 UTC; выгрузка серверным ИИ 16.12.2026, проверка судьёй (архив floki_phemex_1215).

Что вырезано (и только это): в записях depositHist — `email` и `address` заменены на `<скрыто>` / `0x<скрыто>`,
`userId` — на 0; в кадрах потока аккаунта — `userID` на 0. Остальные поля и значения — как пришли.

| Файл | Что | Факты |
|---|---|---|
| depositHist_page.json | ответ GET /phemex-deposit/wallets/api/depositHist 22:31:31.069 UTC (t 1797373891069), семь записей 1000FLOKI | сумма — `amountRv` (строка, настоящее значение в единицах 1000FLOKI: 1227.904, 76.7407 ×4, 76.7404, 32.8888); полей `amount` и `amountEv` нет; статусы Success (одна) и SecurityChecking (шесть); записи — новые первыми (id 3734323 … 3734317, createdAt убывает) |
| depositHist_429.json | ответ 429 depositHist 22:30:36.088 UTC | `{"code":"39995","msg":"Too many requests."}` — code строкой; заголовков сырой журнал не хранит |
| account_frames_1000FLOKI.jsonl | кадры потока аккаунта wallet-order (incremental) с 1000FLOKI, 22:31:30–22:33:31 | balanceEv в масштабе valueScale 4; orders пустые; в снимке при подключении кошелька 1000FLOKI не было (первое появление монеты — первый incremental-кадр); используются задачей 562-б (docs/TASKS.md) |
| products_1000FLOKI.json | элемент `currencies[]` монеты 1000FLOKI из последнего ответа GET /public/products за 15.12 | valueScale 4; displayCurrency «FLOKI(1K)» (число из него не берётся — в документации описания нет) |

Кто читает: tests/phemex_deposit_562.rs (разбор семи записей, общая страница, ответ 429), tests/phemex_rate_pause_562.rs
(тело 429).

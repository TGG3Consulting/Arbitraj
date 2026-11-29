# Круг Base: зависшие сделки GPS, KOR, MOEW (29.11.2026)

Ветка claude/settle-circle-stuck. Факты — код (файл:строка на коммите ветки) и данные арбитра из GET /api/deals.

## Общий дефект
settlement_run.rs follow: по исчерпании повторов usdt.return_* (или без них) возвращал Ok, сделка оставалась открытой
без алерта, Telegram и кнопок. Теперь settlement_stuck.rs: монета на площадке покупки без живого вывода — обычная
позиция id+«s», продажа здесь как BSC «перевод не состоялся»; иначе — Step::Halted с причиной.

## KOR (Bybit 131002)
- Bybit transfers.rs withdraw: before_send пишет намерение (requestId) до POST; POST → 131002 → errors.rs `rejected(Op::Withdraw)`
  → WithdrawRejected. settlement_withdrawal.rs: запись без результата → следующий проход resolve_withdraw (resolve.rs, поиск по
  монете+сети+адресу+сумме) → None → «Вывод конверсии зарегистрирован, статус ещё не подтверждён» без конца. Исправлено:
  однозначный отказ → архив попыток.
- 131002 по документации — «Withdraw address chain or destination tag are not equal»; вывод — только на адрес из адресной книги.
  Предпроверки адресной книги у Bybit не было (контракт есть, реализован у HTX и Gate). Добавлена.

## GPS
Отказ «После покупки фактический объём и текущий спрос…» (settlement_cycle.rs): evaluate(bought) — модель входа. Найдено:
второй вычет комиссии покупки в монете (settlement_model.rs held = qty − coin_fee), требования к стороне покупки (ликвидность,
коридор цены), строгое сравнение sell_limit. Какое из условий сработало у GPS — по журналу не видно (нужны стаканы).
Исправлено как ошибка расчёта (сообщение проверки само говорит «фактический объём»): settlement_model::after_buy — продаётся
ровно купленное (held = bought), проверки стороны покупки (стакан на весь объём, коридор, пределы ордера) не применяются.
Строгое сравнение худшей цены продажи с сохранённой (exit.sell_limit < p.sell_limit) оставлено: по этой цене уходит ордер
продажи. Монета при отказе теперь не висит: продажа здесь по общим правилам. Открытый вопрос владельцу: переводить ли, как
BSC, всегда (решать на площадке продажи) — меняет торговое решение, не правилось.

## MOEW
Корень (живая запись GET /api/v3/capital/deposit/hisrec 18:34:10, tests/data/mexc_2026-11-29): coin «USDC-BASE»,
netWork «BASE»; verified ждал тикер «USDC». Исправлено в адаптере MEXC (history_norm.rs): «<тикер заявки>-<код сети записи>»
→ тикер заявки; сеть — netWork записи. Тест: history_norm_tests.rs live_moew_usdc_base_deposit_passes_the_circle_check.

Проход падает в verified на денежной ноге (USDC base_dex → mexc). Условий 15; из кода и данных арбитра не выводится, какое.
Теперь текст отказа их перечисляет.

## Запрос серверному ИИ
По живому боту (сборка cb03daa5e), ledger.sqlite и журнал:
1. core_state kind IN ('settlement_action','settlement_path') с id/телом, содержащим 20261129181558589MOEW,
   20261129201218946KOR, 20261129182924662GPS — тела целиком.
2. Журнал за 29.11 18:00–21:00 UTC: все записи с этими id; kind core.settlement_pending, core.transfer, core.transfer_sent,
   core.transfer_credited; записи Bybit с «131002».
3. Сырые записи (zstd) за 18:29:20–18:29:30 UTC: стакан BingX GPS-USDT и события пулов GPS на Base.

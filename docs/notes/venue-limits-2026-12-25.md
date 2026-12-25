# Пределы цены и размера ордера на биржах (решение 662, 25.12.2026)

Этап 2 решения 661. Источники — официальная документация бирж и публичные справочники из tests/data; живых ордеров не ставили.
Решение — DECISIONS 662, открытое — TASKS.

## Binance: правило исполнения PRICE_RANGE

- [price_range_execution_rules.md](https://github.com/binance/binance-spot-api-docs/blob/master/faqs/price_range_execution_rules.md): taker-ордер,
  чьё исполнение вышло бы за диапазон, истекает — EXPIRED с причиной EXECUTION_RULE_PRICE_RANGE_EXCEEDED. Исключения для MARKET нет.
- Было: такой итог отдавался отказом «цена вне диапазона», ветка 268 ставила рыночный ордер под то же правило — он тоже истекал.
- Стало: «не исполнился» с причиной. Замена сделана в trade.rs, а не в order_state::result: result зовёт и выяснение исхода (resolve.rs), а там
  OrderNotFilled не считается окончательным ответом — сделка ждала бы до risk.outcome_max_s.
- Пробный ордер это правило не ловит: он не доходит до движка.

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

## Рыночный максимум

| Биржа | Поле | Что показали записи |
| --- | --- | --- |
| Bybit | [maxMarketOrderQty](https://bybit-exchange.github.io/docs/v5/market/instrument), монеты; меняется 3-го и 17-го числа | 04.11: ниже лимитного у 386 из 388 пар к USDT; CAKE 2 819 против 8 457 |
| HTX | [smmaxoa](https://huobiapi.github.io/docs/spot/v1/en/#get-market-symbols-setting), монеты | 24.12: ниже lomaxsa у 370 из 618 торгуемых пар; ONE 8 028 323 против 250 000 000 |
| Gate | [market_order_max_stock](https://github.com/gate/gateapi-python/blob/master/docs/CurrencyPair.md), монеты; 0 или null — предела нет | 24.12: CAKE 133 654 |
| Binance | [MARKET_LOT_SIZE](https://github.com/binance/binance-spot-api-docs/blob/master/filters.md) maxQty, stepSize; флаги applyMinToMarket, applyMaxToMarket, applyToMarket | записей нет |

Уменьшенный ордер полным никто не принимает: ядро считает остаток по filled_qty, статус после ордера не закрывает сделку. «Чем найти» несёт
отправленное количество — сверка после потери ответа сходится.

## Предел в деньгах

BingX — [maxMarketNotional](https://bingx-api.github.io/docs-v3/#/en/Spot/Market%20Data/Spot%20trading%20symbols), котируемая монета; −1 — неизвестно.
Чем выше цена пересчёта, тем меньше монет: из двух цен стакана лучший продавец завышает предел реже. Но один он резал бы и ордер, который
биржа принимает целиком (спред 100 % — половина ордера), поэтому сначала проверяется сумма по лучшему покупателю.

DEOD-528, кнопка «Продать сейчас», стакан №67 (модель; предел 1 308 и продавец 0,015125 — составлены):

| | Раньше | Теперь |
| --- | --- | --- |
| Рыночный ордер | 113 561,86 — отказ 100400 | 86 479,33 — по стакану 1 081,76 USDT до комиссии |
| Остаток | всё у человека | 27 082,53 |

OKX — [maxMktAmt](https://www.okx.com/docs-v5/en/#public-data-rest-api-get-instruments) в USD и maxMktSz в USDT. Запись 24.12, 503 пары к USDT: maxMktAmt от
1 000, медиана 3 100; maxMktSz везде 1 000 000. USD взят числом как валюта пары — допущение, записано в DECISIONS 662.

MEXC — [maxQuoteAmountMarket](https://mexcdevelop.github.io/apidocs/spot_v3_en/#exchange-information): 02.11 CAKE 200 000, ATOM 600 000, UAI 100 000 USDT. Bitget —
[maxMarketOrderValue](https://www.bitget.com/docs/catalog/classic-spot-market/classic-spot-market#get-symbol-info), USDT: 24.12 от 25 000 до 100 000 у 14 пар с тикером на R, у
остальных от 200 000. Вреда от них на записях не видно — сделано тем же правилом для всех бирж.

## KuCoin: порог защиты цены

[Add Order, Price Protection](https://www.kucoin.com/docs-new/rest/spot-trading/orders/add-order): лимитный ордер при отклонении сверх priceLimitRate снимается целиком,
рыночный исполняется до порога. Порог — 0,05 у CAKE. Лимит на нижнем уровне глубокого стакана мог уйти ниже и сняться; теперь он поднимается
до порога, а непроданное остаётся сделке. Внутри порога запрос прежний.

## Binance: множители PRICE_RANGE

[executionRules](https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#query-execution-rules) — множители референсной цены по сторонам; нет
множителя — нет границы, нет референсной цены — правило не действует. Читает фон. Кнопкам нужна своя граница: правило не отклоняет ордер, а
снимает лишнее, и общая граница «лимит не ниже» запретила бы продажу, которая исполнилась бы частично.

Предпроверка покупки сверяет худшую цену плана с границами. С множителями PRICE_RANGE вход на Binance строже: план, который исполнился бы только
частью, теперь уменьшается или не открывается. Ошибка в множителях сузила бы вход — её видно по пометке PRICE_RANGE в строке «коридор цены».

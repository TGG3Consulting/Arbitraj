//! Файл: core/manual_own/taken_value.rs
//! Что делает: решение 588 (уточнение решения 152) — оценка позиции сделки, которую бот не довёл. Как раньше: стоимость монет
//! по рынку площадки; цены нет — худший случай (монеты = 0). Одно исключение: человек нажал «Беру на себя» у ждущей
//! частичной покупки (Deal.taken_unpriced), а цены нет — монеты считаются по цене покупки: они куплены этой же сделкой на этой
//! же площадке и никуда не уезжали. Цена появилась — оценка по ней. Если монета на деле упала, итог дня покажет это после
//! «Продано вручную».
//! Кто вызывает: core/daily.rs (provisional).
//! От чего зависит: daily_value.rs, deal.rs, deal_cash.rs (цена покупки в валюте сети, решение 770).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::daily_value::{self, Estimate};
use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::notify::human::{money, qty, venue};

/// Оценка позиции по рынку сейчас. Принимает: ядро, сделку. Ошибок нет: цены нет — of.
pub async fn estimate(core: &Core, deal: &Deal) -> Estimate {
    of(deal, daily_value::value_now(core, deal).await)
}

/// Оценка по стоимости монет (Err — цены нет, причина). Принимает: сделку, стоимость. Ошибок нет.
pub fn of(deal: &Deal, value: Result<Decimal, String>) -> Estimate {
    let own = deal.taken_unpriced && deal.at == deal.direction.buy_on && deal.qty > Decimal::ZERO;
    let avg = crate::core::deal_cash::buy_price(deal).filter(|_| own);
    let (Err(why), Some(avg)) = (&value, avg) else {
        return daily_value::estimate(deal, value);
    };
    let worth = deal.qty * avg;
    let amount = deal.result_if(worth);
    let note = format!(
        "цены нет, оценка по цене покупки: {} {} на {} по {avg} = {} USDT, выручка {} − вложено {} − затраты {} → {} USDT; монеты забирает человек, факт — после «Продано вручную» (причина: {why})",
        qty(deal.qty),
        deal.direction.asset.ticker,
        venue(&deal.at.0),
        money(worth),
        money(deal.proceeds),
        money(deal.invested),
        money(deal.spent),
        money(amount)
    );
    Estimate { amount, priced: false, note }
}

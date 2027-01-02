//! Файл: core/dust_pair.rs
//! Что делает: решение 770, П7.2, часть 6 — остаток продажи, который мал паре, где продали, но не другой паре монеты на этой же бирже (dust.rs settle, sell_pair.rs takes). Иначе он был бы пылью, то есть
//! нулём, поэтому продаётся сразу и без порога убытка: любая цена лучше. К моменту котировки не берёт никто — пыль, как раньше, и сделка закрывается. Человеку его не отдают: пока он ждал бы ответа,
//! стоял бы и возврат уже проданного — возврат начинает закрытие сделки (ledger.rs finish).
//! Один на площадке: снимка валют нет, пара одна, стоит замок — сюда не приходят.
//! Кто вызывает: sell.rs (остаток после исполнения), sell_pair.rs (биржа отклонила другую пару). От чего зависит: sell_fact.rs, sell_turn.rs, sell_turn_fresh.rs, trade_ops.rs, sell_pair.rs (fits),
//! sell.rs (sell, over), dust.rs (give_up), risk_count.rs. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::TradeResult;

use super::deal::Deal;
use super::engine::Core;
use super::remeasure::Guard;
use super::sell_loop::Job;
use super::sell_turn_fresh::Use;

/// Продажа остатка (шапка) продолжением цикла продажи. Принимает: ядро, сделку с остатком, прежнюю продажу, цену для оценки пыли в её паре, причину продажи, стоит ли замок обменов. Ошибок нет.
#[inline(never)]
pub fn job(core: &Core, deal: Deal, r: TradeResult, price: Decimal, why: &str, locked: bool) -> Job {
    let (c, why) = (core.clone(), why.to_string());
    let button = why == super::sell::BUTTON;
    let work = Box::pin(async move { sell(&c, deal, r, price, &why, locked).await });
    // Остаток продаёт автоматика, если продажу начал не человек (решение 177).
    if button { work } else { Box::pin(super::risk_count::auto(work)) }
}

async fn sell(core: &Core, mut deal: Deal, r: TradeResult, price: Decimal, why: &str, locked: bool) {
    deal.note(format!("Остаток {}: для ордера в паре прежней продажи он мал — продаём сразу в другой паре биржи; не возьмёт никто — это пыль (решение 770)", deal.qty));
    super::ledger::save(core, &deal).await;
    let Some(mut deal) = Box::pin(super::sell_fact::before(core, deal, why)).await else { return };
    let mut turn = Box::pin(super::sell_turn::take(&deal.at, deal.held_asset())).await;
    let ask = || Box::pin(super::trade_ops::deal_quote_as(core, &deal, locked));
    let got = Box::pin(super::sell_turn_fresh::quote_with(core, &deal, &mut turn, Use::Sale, ask)).await;
    match got {
        Ok(got) if got.0 > Decimal::ZERO && super::sell_pair::fits(core, &deal, &got) => {
            let (net, q, book) = got;
            let rule = super::sell_range::rule_of(why, Guard::Off);
            Box::pin(super::sell::sell(core, deal, (q, book, turn, Some(net)), why, None, rule, None)).await
        }
        _ => {
            drop(turn);
            super::dust::give_up(core, &mut deal, &r.request.cash, price).await;
            Box::pin(super::sell::over(core, deal, r, why)).await
        }
    }
}

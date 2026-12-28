//! Read-only estimate before the existing UI/Telegram sale confirmation.
use rust_decimal::Decimal;

use super::{deal::Deal, engine::Core, manual_price, manual_price_exec, sale_price};
use crate::core::types::ManualAction;
use crate::notify::human;

impl ManualAction {
    pub fn sale_preview_record(&self) -> Option<(String, bool)> {
        match self {
            Self::SellNow { alert_id } => Some((format!("a.{alert_id}"), false)),
            Self::SellNowReturn { alert_id } => Some((format!("a.{alert_id}"), true)),
            Self::SellHalted { deal_id } => Some((format!("d.{deal_id}"), false)),
            Self::SellHaltedReturn { deal_id } => Some((format!("d.{deal_id}"), true)),
            Self::PartialSell { deal_id } => Some((format!("p.{deal_id}"), false)),
            _ => None,
        }
    }
}

/// A direct CEX snapshot only for a user-requested preview. No changes to the shared order cache.
/// Решение 751: просьба человека — обычного снимка не хватило на все монеты сделки, берётся самый полный (deep_book.rs enough).
pub(super) async fn rest_book(
    core: &Core,
    deal: &Deal,
) -> Result<Option<super::exec_book::Book>, String> {
    if super::trade_ops::kind(core, &deal.at)? != crate::gateway::contract::VenueKind::Cex {
        return Ok(None);
    }
    let adapter = core
        .inner
        .deps
        .gw
        .get(&deal.at)
        .await
        .map_err(|e| e.message)?;
    let asset = super::venue_ticker::on_venue(core, deal.held_asset(), &deal.at);
    // Решение 513: нет локальной предпосылки (ставки комиссии пары) — HTTP не отправляется.
    adapter
        .rest_book_prerequisite(&asset)
        .map_err(|e| format!("REST-стакан не запрошен: {}", e.message))?;
    let snap = crate::gateway::patience::exec_scope(
        adapter.quote_rest(&asset, crate::core::types::Side::Sell),
    )
    .await
    .map_err(|e| e.message)?;
    let first = super::exec_book::Book { snap, rest: true };
    let book = super::deep_book::enough(core, &deal.at, deal.held_asset(), deal.qty, first, true).await;
    Ok(Some(book))
}

/// Что делает: решение 661 — сколько из q монет уйдёт дешевле цены покупки (E из sell_rest.rs, после комиссии продажи).
/// Принимает: ядро, сделку, количество, стакан биржи. Возвращает: (монет, выручка за них чистыми, E); None — таких нет
/// или цена покупки не известна. Ошибок нет.
pub(super) async fn below_cost(
    core: &Core,
    deal: &Deal,
    q: Decimal,
    book: &super::exec_book::Book,
) -> Option<(Decimal, Decimal, Decimal)> {
    let super::sell_rest::Cost::Per(e) = super::sell_rest::cost(core, deal) else {
        return None;
    };
    let quote = book.snap.quote(q).await.ok()?;
    let k = super::sell_split::share(core, deal, &quote)?;
    let levels = &book.snap.book()?.bids;
    let all = quote.fillable_qty.min(q);
    let (got, _, _) = super::sell_split::walk(levels, q, e / k);
    let sum = |x: Decimal| crate::gateway::frozen::walk(levels, x).1 * k;
    (got < all).then(|| (all - got, sum(all) - sum(got), e))
}

/// Хвост словами — в подтверждение кнопки и хронологию (решение 661). Принимает и возвращает: как below_cost. Ошибок нет.
pub(super) async fn tail_text(
    core: &Core,
    deal: &Deal,
    q: Decimal,
    book: &super::exec_book::Book,
) -> Option<String> {
    let (n, cash, e) = Box::pin(below_cost(core, deal, q, book)).await?;
    Some(format!(
        "из них {} {} ниже цены покупки ({}), выручка за них {}",
        n.normalize(),
        deal.held_asset().ticker,
        human::qty(e),
        super::quote_unit::amount(core, &deal.at, cash)
    ))
}

impl Core {
    pub async fn manual_sale_preview(
        &self,
        key: &str,
        with_return: bool,
    ) -> Result<String, String> {
        let (_, original) = sale_price::record(self, key)?;
        let qty = manual_price_exec::quote_qty(self, &original).await?;
        let mut position = original.clone();
        position.qty = qty;
        let past = manual_price::previous_cash(self, &position)?;
        let wallet = manual_price_exec::wallet(self, &position, &position.at)?;
        let book = rest_book(self, &position).await?;
        // Решение 661: хвост дешевле цены покупки — человек видит его до нажатия.
        let tail = match &book {
            Some(b) => tail_text(self, &position, qty, b).await,
            None => None,
        };
        // Решение 751: до какой цены дойдёт продажа — человек видит последнюю нужную строку до нажатия.
        let last = book.as_ref().and_then(|b| super::deep_book_text::last_row(b, qty));
        let value = manual_price::scenario(
            self,
            &position,
            &position.at,
            wallet.as_ref(),
            &past,
            book,
            with_return,
        )
        .await?;
        if !manual_price_exec::matches(&original, &sale_price::record(self, key)?.1) {
            return Err("Состояние сделки изменилось. Обновите оценку.".into());
        }
        // Решение 516: валюта сети — единица её учёта, прошлые продажи складываются как есть (курса USDC↔USDT нет).
        let prior_cash: Decimal = past.iter().map(|(_, a)| *a).sum();
        let settlement = if with_return {
            "с возвратом на площадку покупки"
        } else {
            "до возможного возврата выручки"
        };
        Ok(format!(
            "Если продать {} {} здесь ({}){} {}: {}{}. {}",
            qty.normalize(),
            position.direction.asset.ticker,
            position.at.0,
            last.map_or(String::new(), |t| format!(" {t}")),
            settlement,
            human::signed_usd(value),
            tail.map_or(String::new(), |t| format!(" ({t})")),
            pnl_text(&position, value, prior_cash)
        ))
    }
}

/// The displayed proceeds include prior sale cash net of its quote-currency fees.
/// The ledger already books those fills and fees. Add only incremental net cash.
pub(super) fn pnl_text(deal: &Deal, net: Decimal, previous_cash: Decimal) -> String {
    let remaining = net - previous_cash;
    let pnl = deal.result_if(remaining);
    let mut text = format!("Расчётный итог сделки: {}", human::signed_usd(pnl));
    if deal.invested > Decimal::ZERO {
        text.push_str(&format!(" ({:+.2}%)", -deal.loss_pct_if(remaining)));
    }
    if deal.group.as_ref().is_some_and(|g| !g.left) {
        text.push_str(
            ". Сумма относится к этой сделке; при общем возврате группы итог может измениться.",
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_sale_estimate_matches_closed_deal_without_double_counting() {
        let source: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/data/poloniex_manual_2026_11_25/statement.json"
        ))
        .unwrap();
        let number = |k: &str| source[k].as_str().unwrap().parse::<Decimal>().unwrap();
        let mut d = Deal::new(
            source["id"].as_str().unwrap().into(),
            serde_json::from_value(source["direction"].clone()).unwrap(),
            serde_json::Value::Null,
            Decimal::ZERO,
        );
        d.invested = number("invested");
        d.spent = source["costs_before_sale"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().parse::<Decimal>().unwrap())
            .sum();
        let net = number("gross") - number("sale_fee") - number("return_cost");
        let result = number("result");
        assert_eq!(d.result_if(net), result);
        let first = pnl_text(&d, net, Decimal::ZERO);
        assert!(first.contains("−28.05 USDT"));
        assert!(first.contains("-93.51%"));
        // Same ledger after accounting for part of the sale. The visible total still includes both fills.
        d.proceeds = number("gross") / Decimal::TWO;
        let paid_fee = number("sale_fee") / Decimal::TWO;
        d.spent += paid_fee;
        let prior_cash = d.proceeds - paid_fee;
        assert_eq!(pnl_text(&d, net, prior_cash), first);
        d.group = Some(Box::default());
        assert!(pnl_text(&d, net, prior_cash).contains("возврате группы"));
        d.group.as_mut().unwrap().left = true;
        assert_eq!(pnl_text(&d, net, prior_cash), first);
    }
}

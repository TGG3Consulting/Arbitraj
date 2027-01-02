//! Read-only estimate before the existing UI/Telegram sale confirmation.
use rust_decimal::Decimal;

use super::{deal::Deal, engine::Core, manual_price, manual_price_exec, sale_price};
use crate::core::types::{ManualAction, SaleLeast, Side};
use crate::notify::human;

impl ManualAction {
    pub fn sale_preview_record(&self) -> Option<(String, bool)> {
        match self {
            Self::SellNow { alert_id, .. } => Some((format!("a.{alert_id}"), false)),
            Self::SellNowReturn { alert_id, .. } => Some((format!("a.{alert_id}"), true)),
            Self::SellHalted { deal_id, .. } => Some((format!("d.{deal_id}"), false)),
            Self::SellHaltedReturn { deal_id, .. } => Some((format!("d.{deal_id}"), true)),
            Self::PartialSell { deal_id } => Some((format!("p.{deal_id}"), false)),
            _ => None,
        }
    }
}

/// Предел продажи и предел второй кнопки, за валюту возврата (shown_net.rs).
type Limits = (Box<SaleLeast>, Option<Box<SaleLeast>>);

/// A direct CEX snapshot only for a user-requested preview. No changes to the shared order cache. Решение 751: мало — самый полный.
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
    // Решение 770: стакан той пары, за которую сделка продаёт.
    let cash = super::deal_cash::sold_at(deal);
    let ask = super::ask::Ask::of_coin(adapter.as_ref(), asset, &cash, None);
    ask.rest_ready()
        .map_err(|e| format!("REST-стакан не запрошен: {}", e.message))?;
    let snap = crate::gateway::patience::exec_scope(
        ask.rest_view(Side::Sell),
    )
    .await
    .map_err(|e| e.message)?;
    let first = super::exec_book::Book { snap, rest: true };
    Ok(Some(super::deep_book::enough(core, &deal.at, deal.held_asset(), &cash, deal.qty, first, true).await))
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
    let quote = book.snap.price(q).await.ok()?;
    let k = super::sell_split::share(core, deal, &quote)?;
    let bids = book.snap.unit()?;
    let levels = bids.rows(Side::Sell);
    let all = quote.fillable_qty.min(q);
    let (got, _, _) = super::sell_split::walk(levels, q, e / k);
    let sum = |x: Decimal| bids.walk(Side::Sell, x).1 * k;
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
        // Решение 770: выручка — в валюте сети; снимка валют нет — монета площадки.
        deal.cash.as_ref().map_or_else(|| super::quote_unit::amount(core, &deal.at, cash), |c| human::amount(cash, &c.unit))
    ))
}

impl Core {
    pub async fn manual_sale_preview(
        &self,
        key: &str,
        with_return: bool,
    ) -> Result<String, String> {
        self.sale_preview_as(key, with_return, false).await.map(|(text, _)| text)
    }

    /// Оценка и предел, который в ней назван: за валюту возврата не продать, продажа — за валюту сети (shown_net.rs), и рядом — предел второй кнопки. `plan` — её саму и нажали: только за валюту
    /// возврата. Ошибки: оценки нет — и предела нет.
    pub(super) async fn sale_preview_as(
        &self,
        key: &str,
        with_return: bool,
        plan: bool,
    ) -> Result<(String, Option<Limits>), String> {
        let (_, original) = sale_price::record(self, key)?;
        let qty = manual_price_exec::quote_qty(self, &original).await?;
        let mut position = original.clone();
        position.qty = qty;
        let past = manual_price::previous_cash(self, &position)?;
        // За валюту возврата не продать — цена и дальше за валюту сети.
        let (net, other) = if plan {
            let (least, text) = super::shown_net::look_plan(self, &position, super::shown_net::place(with_return)).await?;
            (Some((least, None)), Some(text))
        } else {
            super::shown_net::look(self, &position, super::shown_net::place(with_return)).await.map(|x| ((x.least, x.plan), x.text)).unzip()
        };
        position.sale_for.net = net.is_some() && !plan;
        // Число — за часть монет (ордер части отклонён, глубины на все нет): и оценка — за неё.
        let (whole, qty) = (qty, net.as_ref().map_or(qty, |(x, _)| x.qty.min(qty)));
        position.qty = qty;
        let wallet = manual_price_exec::wallet(self, &position, &position.at)?;
        let mut book = rest_book(self, &position).await?;
        // Решение 770: цены стакана — в валюте сети, по курсам сделки: цена покупки и комиссия — в ней же.
        if let (Some(b), Some(unit)) = (book.as_mut(), super::cash_rate::unit_of_deal(self, &position)) {
            b.snap = b.snap.clone().within(Some(&unit))?;
        }
        let paid = paid_in(&position);
        // Решение 661: хвост дешевле цены покупки — человек видит его до нажатия.
        let tail = match &book {
            Some(b) => tail_text(self, &position, qty, b).await,
            None => None,
        };
        let last = book.as_ref().and_then(|b| super::deep_book_text::last_row(b, qty, paid.as_deref())); // Решение 751.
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
        let prior_cash = manual_price::prior(&position, &past)?;
        let settlement = if with_return {
            "с возвратом на площадку покупки"
        } else {
            "до возможного возврата выручки"
        };
        let text = format!(
            "Если продать {}{} {} здесь ({}){} {}: {}{}. {}{}{}{}",
            qty.normalize(),
            if qty < whole { format!(" из {}", whole.normalize()) } else { String::new() },
            position.direction.asset.ticker,
            position.at.0,
            paid.as_ref().map_or(String::new(), |cur| format!(" за {cur}")),
            settlement,
            signed(&position, value),
            tail.map_or(String::new(), |t| format!(" ({t})")),
            pnl_text(&position, value, prior_cash),
            if qty < whole { format!(". Остаток {} сюда не вошёл: его бот оценит после части", (whole - qty).normalize()) } else { String::new() },
            last.map_or(String::new(), |t| format!(". {t}")),
            other.map_or(String::new(), |t| format!(". {t}"))
        );
        Ok((text, net))
    }
}

/// Решение 770: за какую валюту сделка продаёт здесь, если она не валюта сети. None — та же или снимка валют нет. Ошибок нет.
fn paid_in(deal: &Deal) -> Option<String> {
    let cur = super::deal_cash::name(deal, &deal.at, &super::deal_cash::sold_at(deal))?;
    deal.cash.as_ref().filter(|c| c.unit != cur).map(|_| cur)
}

/// Сумма учёта со знаком: у сделки со снимком валют — с подписью валюты сети. Ошибок нет.
fn signed(deal: &Deal, sum: Decimal) -> String {
    deal.cash.as_ref().map_or_else(|| human::signed_usd(sum), |c| human::signed_amount(sum, &c.unit))
}

/// The displayed proceeds include prior sale cash net of its quote-currency fees.
/// The ledger already books those fills and fees. Add only incremental net cash.
pub(super) fn pnl_text(deal: &Deal, net: Decimal, previous_cash: Decimal) -> String {
    let remaining = net - previous_cash;
    let pnl = deal.result_if(remaining);
    let mut text = format!("Расчётный итог сделки: {}", signed(deal, pnl));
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

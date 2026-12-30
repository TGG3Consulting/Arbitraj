//! Файл: core/fills.rs
//! Что делает: перенос факта исполнения в учёт сделки: сколько монет у бота, сколько вложено и получено,
//! сколько потрачено на комиссии. Комиссия в монете уменьшает количество; в USDT или BNB — идёт в затраты
//! (BNB — по живой цене, convert.rs). Решение 219: комиссия ордера — список по монетам, каждая часть — отдельно; часть
//! со стоимостью в USDT из документации площадки (Fee.usd — баллы HTX, рынка нет) — в затраты как есть. Также затраты перевода (Transfer.fee). В хронологию сделки — кто исполнил своп
//! DEX (TradeResult.executor, решение 121 B7).
//! Решение 236, дополнение п. 8: газ обмена DEX (TradeResult.chain есть) — вид Gas, всегда в затраты, и у сделки с BNB
//! (решение 62, как в плане costs.rs); комиссия биржи в монете сделки — в количество, как раньше.
//! Решение 413 (t198): зачисление перевода на биржу — запись зачисления сделки (credit_fact.rs on_credit).
//! Выручка продажи — через proceeds_ledger.rs (решение 516: в валюте площадки, без курса USDC↔USDT).
//! Решение 770: вложено, выручка и комиссии — в валюте сети D по K входа сделки (deal_cash.rs), каждая сумма — один раз. Комиссия — в монете,
//! которую назвала биржа: деньги (валюта с K в снимке сделки) — по нему; сама монета — в количество; третья монета — живой ценой с K биржи, где
//! она взята. Монета не названа, а комиссия не ноль — в итог не входит: пометка сделки «комиссия не учтена» (Deal.uncounted).
//! Кто вызывает: executor.rs, stuck.rs, manual.rs, relay.rs, manual_relay.rs.
//! От чего зависит: deal.rs, deal_cash.rs, convert.rs, venue_ticker.rs (имя монеты у отправителя), settings, deal_book.rs (статьи затрат, решение 257), credit_fact.rs.
//! Настройки: venue.quote_asset.

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cost, CostKind, Side, TradeResult, Transfer, Unit, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::convert;
use super::deal::Deal;
use super::deal_cash;
use super::engine::{Core, rd};

/// Затрата по живым ценам в валюте сети расчёта `unit`: цена монеты уже в ней, живые цены — через K биржи-источника (решение 770). None —
/// валюта одна: в USDT, как раньше. Ошибка — текст (нет курса): затрата остаётся неучтённой в итоге, и это пишется в журнал (итог сделки
/// помечается). Решение 236: им же — газ возврата USDT (deal_return_cost.rs).
pub(super) async fn usdt_in(
    core: &Core,
    venue: &VenueId,
    coin: &str,
    price: Decimal,
    c: &Cost,
    unit: Option<&Unit>,
) -> Result<Decimal, String> {
    let quote = match unit {
        Some(u) => u.d().to_string(),
        None => crate::settings::venue_quotes::base(&core.inner.deps.settings, At { venue: Some(&venue.0), coin: None })
            .map_err(|e| e.message)?,
    };
    let cex: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    let rates = convert::rates(
        &core.inner.deps,
        &cex,
        vec![quote],
        coin,
        price,
        std::slice::from_ref(c),
        unit,
    )
    .await?;
    convert::to_usdt(c, &rates)
}

/// Добавляет затрату: в монете — уменьшает количество; иначе — в spent (USDT). Газ — всегда в spent, даже у сделки
/// с BNB: он платится из резерва на газ, а не из монет сделки (решение 62, convert::in_coin) — так же, как в плане.
/// Решение 770: `price` — цена монеты в D; деньги — по K сделки.
async fn charge(
    core: &Core,
    deal: &mut Deal,
    venue: &VenueId,
    price: Decimal,
    c: Cost,
) -> Option<Decimal> {
    if c.amount.is_zero() {
        return None;
    }
    let coin = deal.direction.asset.ticker.clone();
    if convert::in_coin(&c, &coin) {
        deal.qty -= c.amount;
        return None;
    }
    if c.asset.trim().is_empty() {
        let what = format!("{} на {}: монета не названа", c.amount.normalize(), crate::notify::human::venue(&venue.0));
        let t = format!("{}: комиссия не учтена ({what}) — итог сделки неточный", deal.id);
        deal_cash::uncounted(deal, what);
        core.inner.deps.log(Level::Warn, "core.ledger", Some(&venue.0), t, None).await;
        return None;
    }
    if let Some(u) = deal_cash::fee_value(deal, venue, &c.asset, c.amount) {
        super::deal_book::spend(deal, c.kind, u);
        return Some(u);
    }
    let unit = super::cash_rate::unit_of_deal(core, deal);
    match usdt_in(core, venue, &coin, price, &c, unit.as_ref()).await {
        // Решение 257: статья затрат — с видом затраты.
        Ok(u) => {
            super::deal_book::spend(deal, c.kind, u);
            Some(u)
        }
        Err(e) => {
            let t = format!(
                "{}: затрата {} {} не переведена в USDT ({e}) — итог сделки без неё",
                deal.id, c.amount, c.asset
            );
            // Решение 164: в хронологии — коротко; подробности (все площадки и причины) — в журнале.
            // Решение 770 (критик П8.1, М3): в итог не вошла — итог неточный, как и у комиссии без названия.
            deal.uncounted.push(format!("{} {}: нет живой цены", c.amount.normalize(), c.asset));
            deal.note(format!(
                "Комиссия {} {} не пересчитана в USDT — нет живой цены {}; итог сделки без неё",
                crate::notify::human::qty(c.amount),
                c.asset,
                c.asset
            ));
            core.inner
                .deps
                .log(Level::Warn, "core.ledger", Some(&venue.0), t, None)
                .await;
            None
        }
    }
}

/// Что делает: вид затраты комиссии исполнения. Обмен в сети (TradeResult.chain есть — DEX) — газ: адаптеры DEX кладут
/// в fees только газ транзакции обмена (venues/bsc_dex/exec/result.rs, venues/kyberswap/trade_fact.rs — Fee::single(газ,
/// BNB)), он платится из BNB кошелька, а не из монет сделки — у сделки с BNB тоже (решение 62; так считает план —
/// CostKind::Gas, costs.rs). Биржа (chain нет) — торговая комиссия: в монете сделки уменьшает количество.
/// Решение 236, дополнение п. 8 (техлид 09.11 по поручению Тиграна): раньше газ шёл видом TradeFee — у сделки с BNB
/// convert::in_coin принимал его за комиссию в монете: количество уменьшалось, в spent газа не было (продажа BNB на DEX —
/// количество уходило в −газ, газ пропадал из итога). Принимает: итог. Возвращает: вид. Ошибок нет.
pub(super) fn fee_kind(chain: bool, f: &crate::core::types::Fee) -> CostKind {
    if f.protocol {
        CostKind::ProtocolFee
    } else if chain {
        CostKind::Gas
    } else {
        CostKind::TradeFee
    }
}

/// Факт покупки или продажи → учёт сделки. Ошибок нет.
pub async fn trade(core: &Core, deal: &mut Deal, r: &TradeResult) {
    let v = r.request.venue.clone();
    match r.request.side {
        Side::Buy => {
            deal.qty += r.filled_qty;
            deal_cash::learn(core, deal, &v);
            deal_cash::bought(deal, r);
        }
        Side::Sell => {
            deal.qty -= r.filled_qty;
            // Решение 516: выручка в валюте площадки — единице учёта её сети, без курса (proceeds_ledger.rs); решение 770: в валюте пары.
            Box::pin(super::proceeds_ledger::add(core, deal, &v, &r.request.cash, r.filled_qty * r.avg_price)).await;
            super::closed_late::credited(&deal.id, r); // Решение 670: второй раз эту транзакцию не засчитать.
            // Решение 413: продажа прошла — отметка отказа «мало средств» снята (sell_fact.rs).
            super::credit_fact::clear_reread(deal);
        }
    }
    // Решение 219: комиссия — по каждой монете отдельно (монета сделки уменьшает количество, остальное — в spent).
    // Газ обмена DEX — всегда в spent, и у сделки с BNB (fee_kind, решение 236, дополнение п. 8).
    let price = deal_cash::fill_price(deal, r);
    for f in &r.fees {
        let kind = fee_kind(r.chain.is_some(), f);
        // Стоимость в USDT задана документацией площадки (Fee.usd: баллы HTX, рынка нет) — в затраты как есть; решение 770: в D по K сделки.
        let paid = if let Some(u) = f.usd {
            let u = deal_cash::usdt_value(deal, &v, u);
            super::deal_book::spend(deal, kind, u);
            Some(u)
        } else {
            let fee = Cost::new(kind, f.amount, f.asset.clone(), false);
            charge(core, deal, &v, price, fee).await
        };
        if let Some(usd) = paid
            && kind == CostKind::Gas
            && let Some(tx) = &r.chain
        {
            super::channel_cost_recovery::charged(deal, tx.hash, true, f.amount);
            super::channel_cost_recovery::remember_rate(deal, tx.hash, usd.checked_div(f.amount));
        }
    }
    // Решение 121 B7: кто исполнил своп DEX (свой сборщик: прямой / умный / бандл или KyberSwap) — в хронологию сделки.
    let by = r
        .executor
        .as_ref()
        .map(|e| format!("; исполнил: {e}"))
        .unwrap_or_default();
    deal.note(format!(
        "{:?} на {}: {} по {} (комиссия {}){by}",
        r.request.side,
        v.0,
        r.filled_qty,
        super::quote_unit::px(r),
        crate::core::types::Fee::text(&r.fees)
    ));
}

/// Комиссия вывода в монетах сделки уже вошла в количество зачисления (отправлено − дошло) — в затраты её второй раз не
/// вносить. Имя монеты у отправителя бывает другим: (а) отправитель прикрепил ту же сеть и контракт, что у пришедшей
/// монеты; (б) решение 618 (561 Р9): адаптер контракта не подставляет (статус вывода большинства бирж), но имя комиссии
/// — это тикер пришедшей монеты у этой биржи (`on` — venue_ticker.rs ticker_on, по адресу справочника).
fn withdrawal_in_received(c: &Cost, sent: &Asset, received: &Asset, on: &str) -> bool {
    convert::in_coin(c, &received.ticker)
        || (c.kind == CostKind::WithdrawFee
            && ((sent.contract.is_some() && sent == received && c.asset == sent.ticker)
                || (c.asset == on && c.paid_in.is_none() && !c.in_price)))
}

/// Факт перевода → учёт: монеты теперь на получателе в количестве «сколько дошло»; затраты вывода
/// не в монете (газ кошелька, у BNB тоже — из резерва) — в spent (в монете они уже в разнице «отправлено − дошло»).
/// Принимает: сделку, вывод (с комиссией), зачисление, получателя, цену монеты в D (deal_cash::buy_price).
pub async fn transfer(
    core: &Core,
    deal: &mut Deal,
    sent: &Transfer,
    t: &Transfer,
    to: &VenueId,
    price: Decimal,
) {
    deal.qty = t.amount;
    deal.at = to.clone();
    // Решение 413 (повторное ревью, С-1): перевод зачислен — сделка больше не в пути.
    deal.transit_to = None;
    // Решение 413 (t198): на биржу — запись зачисления: запись депозита — верхняя граница, доля по факту баланса —
    // перед продажей и выводом (credit_fact.rs, sell_fact.rs); снимок посторонних — по хешу вывода. На DEX — по
    // событию Transfer, как раньше.
    super::credit_fact::on_credit(core, deal, to, sent.tx_hash.as_deref());
    let on = super::venue_ticker::ticker_on(core, deal.held_asset(), &sent.venue);
    if let Some(c) = sent.fee.as_ref()
        && !withdrawal_in_received(c, &sent.asset, deal.held_asset(), &on)
    {
        charge(core, deal, &sent.venue, price, c.clone()).await;
    }
    deal.transfers.push(sent.clone());
    deal.transfers.push(t.clone());
    deal.note(format!(
        "Перевод зачислен на {}: {} {}",
        to.0, t.amount, t.asset.ticker
    ));
}

#[cfg(test)]
#[path = "fills_fee_tests.rs"]
mod fee_identity_tests;

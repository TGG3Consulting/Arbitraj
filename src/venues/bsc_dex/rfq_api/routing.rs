//! Сравнение котировки Swaap / Renegade с обычным маршрутом (venue.rs quote → consider), как dexalot/routing.rs.
//! Котировка только финальная (quote_stage::is_final — путь сделки): живой котировки книги нет — firm-запрос в
//! пределах *.quote_budget_ms (не уложился — обычный маршрут); затем симуляция на свежем блоке, газ по сети
//! (quote/wallet_rfq.rs, предел *.gas_budget_native) и выбор по полной стоимости (hashflow::routing::total).
//! Канал-бандл с чаевыми оплату заявки не несёт — причина событием dex.rfq_skipped (rfq_skip.rs), как у Dexalot.
//! Кто вызывает: venue.rs (quote). От чего зависит: rfq_api/{firm, book}.rs, quote/wallet_rfq.rs, send, rfq_skip.rs.
//! Настройки: *.trading, *.quote_budget_ms, *.gas_budget_native; бюджет покупки — quote_stage::buy_budget.
use super::{Kind, book, book::Book, enabled, firm};
use crate::{
    core::types::{Asset, Quote, Side},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        quote_stage,
    },
    venues::bsc_dex::{hashflow, num, parts::Parts, quote::{wallet_rfq, white_state}, rfq_skip, send},
};
use rust_decimal::Decimal;
use std::{sync::Arc, time::Duration};

/// Что делает: источник может дать котировку монеты (включён, есть роли, есть ключ). Ошибок нет.
pub(in crate::venues::bsc_dex) fn available(p: &Parts, k: Kind, a: &Asset) -> bool {
    let c = &p.ctx;
    let keys: &[&str] = match k {
        Kind::Swaap => &["swaap.api_key"],
        Kind::Renegade => &["renegade.api_key", "renegade.api_secret"],
    };
    enabled(c, k) && a.contract.is_some() && keys.iter().all(|n| c.vault.has_secret(n))
        && c.settings.list(k.keys().roles, c.at()).is_ok_and(|v| !v.is_empty())
}

/// Что делает: лучшая из прежней котировки и котировки источника. Принимает: части, источник, монету, сторону, объём,
/// прежний итог. Возвращает: прежний итог или котировку источника (RouteMode::Rfq, exec_note = подпись). Ошибок своих нет.
pub(in crate::venues::bsc_dex) async fn consider(p: &Parts, k: Kind, a: &Asset, s: Side, qty: Decimal, old: GatewayResult<Quote>) -> GatewayResult<Quote> {
    if !available(p, k, a) || qty <= Decimal::ZERO || old.as_ref().is_err_and(|e| e.code != ErrorCode::NoRoute) {
        return old;
    }
    let Some(pair) = Book::pair(p, a, s) else { return old };
    let c = &p.ctx;
    let buy = s == Side::Buy;
    let matching = || {
        let mut v = book(p, k).candidates(p, k, a, s);
        v.retain(|t| {
            let (coin, _, cd, _) = t.sides(buy);
            num::to_decimal(coin, cd) == Some(qty)
        });
        v
    };
    let mut candidates = matching();
    if candidates.is_empty() {
        if !quote_stage::is_final() {
            return old;
        }
        let Ok(ms) = c.int(k.keys().quote_budget_ms) else { return old };
        let Ok(cd) = p.tokens.decimals(c, a.contract.unwrap_or_default()).await else { return old };
        let Some(raw) = num::to_units(qty, cd) else { return old };
        let max = if buy {
            let Ok(d) = p.tokens.decimals(c, pair.0).await else { return old };
            let Some(m) = quote_stage::buy_budget(c.place.id, pair.0).and_then(|v| num::to_units(v, d)) else { return old };
            m
        } else {
            raw
        };
        let ask = firm::Ask { input: pair.0, output: pair.1, qty: raw, by_target: buy, maximum: max };
        match tokio::time::timeout(Duration::from_millis(ms), Box::pin(firm::ticket(p, k, ask))).await {
            Ok(Ok(t)) => book(p, k).put(Arc::new(t)),
            Ok(Err(e)) => {
                rfq_skip::note(p, k.label(), &e.message);
                return old;
            }
            Err(_) => return old,
        }
        candidates = matching();
    }
    match send::select(c, &p.stats) {
        Ok(ch) if send::tip(&ch).is_none() => {}
        Ok(_) => {
            rfq_skip::note(p, k.label(), "канал-бандл с чаевыми (send::tip): оплата заявки в бандле не поддерживается");
            return old;
        }
        Err(e) => {
            rfq_skip::note(p, k.label(), &format!("каналы отправки: {}", e.message));
            return old;
        }
    }
    let Ok(h) = white_state::head(c, "latest").await else { return old };
    let mut cutoff = if let Ok(q) = &old
        && q.fillable_qty == qty
        && q.route.as_ref().is_some_and(|r| r.executable)
    {
        let Some(v) = hashflow::routing::total(p, q).await else {
            return old;
        };
        Some(v)
    } else {
        None
    };
    let mut best = old;
    for t in candidates {
        let (_, cash, _, sd) = t.sides(buy);
        let Ok((spent, net, gas)) = t.proof.measure(c, h, &t.data).await else { continue };
        if (spent, net) != (t.spent, t.received) {
            continue;
        }
        let terms = wallet_rfq::Terms {
            call: &t.proof.call, data: &t.data, cash, cash_dec: sd, block: h.number.to(), gas,
            gas_setting: k.keys().gas_budget_native, label: k.label(),
        };
        let Some(q) = wallet_rfq::quote(p, a, s, qty, terms).await else { continue };
        let Some(cost) = hashflow::routing::total(p, &q).await else { continue };
        if cutoff.is_none_or(|o| if buy { cost < o } else { cost > o }) {
            cutoff = Some(cost);
            best = Ok(q);
        }
    }
    best
}

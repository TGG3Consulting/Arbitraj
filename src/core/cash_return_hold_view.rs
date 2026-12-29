//! Файл: core/cash_return_hold_view.rs
//! Что делает: решение 405 (t191, ревью 4, Н2) — резерв возвратов USDT на экране «Ручное управление»: по каждой
//! площадке (у DEX — кошельку) строки резерва (cash_return_hold.rs held — те же суммы, что вычитаются из свободного у покупки,
//! ручного перевода и чужих перегонов): сделка, что ждёт (общий возврат группы, возврат идёт, ждёт повтора, не
//! вернулись — ждут человека), сумма. «Не вернулись» резервируется до кнопки человека (ответ Тиграна 18.11) — старая
//! запись уменьшает покупки, пока её не разберут; у такой строки — ключ части (cash_return_parts::key: ID сделки у
//! первой части, «ID@площадка» у остальных), экран рисует кнопки записи «u.<ключ>» («Перегнать», «Перегнано
//! вручную»), те же, что в разделе «USDT не вернулись». Решение 770: по каждой валюте площадки — свои строки; валюта названа у не основной.
//! Кто вызывает: manual_return.rs (Core::manual — reserves).
//! От чего зависит: cash_return_hold.rs, quote_unit.rs, unsettled.rs, cash_return_parts.rs, cash_return_state.rs, engine.rs, trade_ops.rs.
//! Настройки: нет.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{DexAccountId, VenueId};
use crate::gateway::contract::VenueKind;

use super::cash_return_state::UsdtReturn;
use super::engine::{Core, lk};

/// Строка резерва для экрана.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    /// Площадка, где лежат USDT.
    pub venue: String,
    /// Кошелёк DEX (у биржи — нет).
    pub wallet: Option<String>,
    /// Сделка.
    pub deal: String,
    /// Что ждёт.
    pub what: String,
    /// Сумма в резерве, в валюте `cur`.
    pub amount: Decimal,
    /// Решение 770: валюта суммы. Нет — основная валюта площадки.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cur: Option<String>,
    /// Ключ части «не вернулись» для кнопок записи «u.<ключ>»; у остальных строк — нет.
    pub key: Option<String>,
}

/// Площадки (и кошелёк DEX), где у сделок набора unsettled что-то в резерве, и валюта резерва (None — основная). Ошибок нет.
fn places(core: &Core) -> BTreeSet<(String, Option<String>, Option<String>)> {
    let ids = super::unsettled::ids(core);
    let mut out = BTreeSet::new();
    let deals = lk(&core.inner.deals);
    for d in ids.iter().filter_map(|id| deals.get(id)) {
        let mut venues: Vec<(&VenueId, Option<&str>)> = vec![];
        if let Some(g) = &d.group
            && let Some((v, _)) = &g.wait
        {
            venues.push((v, g.cur.as_deref()));
        }
        if d.cash.as_ref().is_some_and(|c| c.closing.is_some()) {
            venues.extend(d.cash_parts.iter().map(|p| (&p.venue, Some(p.quote.as_str()))));
        }
        for p in super::cash_return_parts::all(d) {
            if matches!(
                p,
                UsdtReturn::Pending { .. }
                    | UsdtReturn::Retrying { .. }
                    | UsdtReturn::NotReturned { .. }
            ) {
                venues.push((p.venue(), p.cur()));
            }
        }
        for (v, cur) in venues {
            out.insert((v.0.clone(), d.dex_account.as_ref().map(|a| a.0.clone()), cur.map(str::to_string)));
        }
    }
    drop(deals);
    let own = |(v, w, cur): (String, Option<String>, Option<String>)| {
        let cur = cur.filter(|c| *c != super::quote_unit::of(core, &VenueId(v.clone())));
        (v, w, cur)
    };
    out.into_iter().map(own).collect()
}

/// Ключ части «не вернулись» сделки на площадке (как cash_return_parts::key); None — там не «не вернулись». Ошибок нет.
fn not_returned_key(core: &Core, deal: &str, v: &VenueId) -> Option<String> {
    let deals = lk(&core.inner.deals);
    let d = deals.get(deal)?;
    if let Some(UsdtReturn::NotReturned { at, .. }) = &d.usdt_return
        && at == v
    {
        return Some(d.id.clone());
    }
    d.usdt_return_parts
        .iter()
        .any(|p| matches!(p, UsdtReturn::NotReturned { at, .. } if at == v))
        .then(|| format!("{}@{}", d.id, v.0))
}

/// Что делает: резерв возвратов USDT по площадкам и кошелькам (GET /api/manual — reserves). Ошибок нет.
pub fn rows(core: &Core) -> Vec<Row> {
    let mut out = vec![];
    let mut seen_cex = BTreeSet::new();
    // Кошелёк неизвестен у какой-то сделки — её строка попадёт и в другие кошельки этой площадки: одна строка на
    // (площадка, сделка, что ждёт, валюта).
    let mut seen = BTreeSet::new();
    for (venue, wallet, cur) in places(core) {
        let v = VenueId(venue.clone());
        let cex = super::trade_ops::kind(core, &v) == Ok(VenueKind::Cex);
        // Биржа — один счёт: строки по площадке один раз, без кошелька.
        if cex && !seen_cex.insert((venue.clone(), cur.clone())) {
            continue;
        }
        let wallet = if cex { None } else { wallet };
        let acc = wallet.clone().map(DexAccountId);
        let ticker = cur.clone().unwrap_or_else(|| super::quote_unit::of(core, &v));
        let h = super::cash_return_hold::held(core, &v, acc.as_ref(), &ticker);
        for (deal, what, amount) in h.lines {
            if !seen.insert((venue.clone(), deal.clone(), what.clone(), cur.clone())) {
                continue;
            }
            let key = not_returned_key(core, &deal, &v);
            out.push(Row {
                venue: venue.clone(),
                wallet: wallet.clone(),
                deal,
                what,
                amount,
                cur: cur.clone(),
                key,
            });
        }
    }
    out
}

//! Файл: core/withdraw_recovery/proof.rs
//! Что делает: решение 695 — правило «монеты сделки на месте». Решает только свежее чтение Spot и Funding и учёт:
//! - нашли: свободно на Spot и Funding не меньше количества сделки, монет других сделок и «Беру на себя» на этом счёте (remain_others.rs) и
//!   монет сделок, которые отсюда уезжают и хеша вывода у которых ещё нет (после приёма заявки монеты могут лежать на Spot);
//! - ждём при любых остатках, пока у монеты есть покупка в полёте или сделка с недоказанным местом монет («неясные»): их монеты уже могут
//!   быть на счёте, а в учёте их ещё нет; и пока ждёт монету действие человека (manual_wait.rs) — сумму он уже назвал, сделку закроет он.
//!   Что-то заморожено — ждём и любую другую идущую сделку монеты: замороженными могут быть наши;
//! - на Spot должно хватить и нам, и другим: перед продажей и выводом «Перегон» возьмёт min(учёт, Spot − чужое). Не хватает — недостающее
//!   переводится с Funding;
//! - допуск — меньше шага пары: такой остаток биржа не продаёт. Пары в справочнике нет — допуска нет.
//!
//! Чего правило не видит: наших монет уже нет, а на счёте лежит столько же ничьих (docs/DECISIONS.md, 695).
//! Кто вызывает: withdraw_recovery/pass.rs. От чего зависит: remain_others.rs, coin_account.rs, coin_ride.rs, manual_wait.rs, справочник пар. Настройки: нет.

use std::collections::HashSet;

use rust_decimal::Decimal;

use crate::core::coin_key::CoinKey;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::types::VenueId;
use crate::core::{coin_account, coin_ride, manual_wait, remain_others, venue_ticker};

use super::money::Money;

/// Всё, по чему решаем.
#[derive(Clone, Debug, Default)]
pub(super) struct Facts {
    pub money: Money,
    /// Количество сделки.
    pub qty: Decimal,
    /// Монеты других сделок и «Беру на себя» на этом счёте.
    pub others: Decimal,
    /// Чьи они.
    pub owners: Vec<String>,
    /// Монеты уезжающих сделок, хеша вывода у которых ещё нет.
    pub leaving: Decimal,
    /// Среди тех, кого ждём, есть покупка в полёте.
    pub buying: bool,
    /// Кого ждём: сделка и почему.
    pub wait: Vec<String>,
    /// Шаг количества пары; None — пары в справочнике нет.
    pub step: Option<Decimal>,
}

/// Что делать.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Монеты на Spot — вести сделку дальше.
    Go,
    /// Наши монеты есть, но столько не хватает на Spot — перевести с Funding.
    Move(Decimal),
    /// Не доказано.
    Wait,
}

impl Facts {
    /// Сколько всего должно быть на счёте: своё и чужое.
    fn need(&self) -> Decimal {
        self.qty + self.others + self.leaving
    }

    /// Сколько не хватает на обоих счетах; хватает — не больше нуля.
    pub fn short(&self) -> Decimal {
        self.need() - self.money.spot - self.money.funding
    }
}

/// Правило шапки. Принимает: факты. Ошибок нет.
pub(super) fn judge(f: &Facts) -> Verdict {
    let covered = |lack: Decimal| lack <= Decimal::ZERO || f.step.is_some_and(|s| lack < s);
    if f.qty <= Decimal::ZERO || !f.wait.is_empty() || !covered(f.short()) {
        return Verdict::Wait;
    }
    let lack = f.need() - f.money.spot;
    if covered(lack) {
        return Verdict::Go;
    }
    Verdict::Move(lack.min(f.money.funding))
}

/// Собирает факты. Звать под замком счёта сразу после чтения. Принимает: ядро, сделку, площадку, остатки, сделки, чьи монеты ушли ещё до
/// чтения (stop_wait.rs sent: ушедшие позже могли войти в прочитанный остаток). Ошибок нет.
pub(super) fn gather(core: &Core, deal: &Deal, v: &VenueId, money: Money, sent: &HashSet<String>) -> Facts {
    let key = coin_account::key(v, deal.asset_at(v));
    // Покупки — раньше учёта других: купленное после этой строки в прочитанный остаток не вошло.
    let mut wait: Vec<String> = lk(&core.inner.deals)
        .values()
        .filter(|d| d.id != deal.id && d.step == Step::Buying && d.direction.buy_on == *v)
        .filter(|d| coin_account::key(v, d.asset_at(v)) == key)
        .map(|d| format!("{} — идёт покупка", d.id))
        .collect();
    let buying = !wait.is_empty();
    let coin = CoinKey::of(deal.held_asset());
    if manual_wait::paused(core, &coin) {
        wait.push("ваше действие с этой монетой".into());
    }
    let o = remain_others::on_account(core, deal, v);
    let mut leaving = Decimal::ZERO;
    let owners = {
        let deals = lk(&core.inner.deals);
        for id in &o.unclear {
            let unsure = deals.get(id).is_some_and(|d| d.sale_unsure);
            let why = if unsure { "исход её продажи неизвестен, решите её" } else { "её зачисление не закончено" };
            wait.push(format!("{id} — {why}"));
        }
        for d in o.leaving.iter().filter(|id| !sent.contains(*id)).filter_map(|id| deals.get(id)) {
            leaving += d.qty;
        }
        // Монеты у человека назвать прямо: пока он их держит, карточка ждёт.
        let named = |id: &String| match deals.get(id) {
            Some(d) if d.step == Step::TakenOver => format!("{id} («Беру на себя»)"),
            _ => id.clone(),
        };
        o.deals.iter().map(|x| &x.0).chain(o.pending.iter().map(|p| &p.id)).map(named).collect()
    };
    if money.locked() > Decimal::ZERO {
        wait.extend(o.leaving.iter().map(|id| format!("{id} — идёт её перевод")));
        let known = |id: &String| *id == deal.id || o.leaving.contains(id) || o.unclear.contains(id);
        let rides = coin_ride::of_coin(core, &coin).into_iter().map(|r| r.deal_id);
        wait.extend(rides.filter(|id| !known(id)).map(|id| format!("{id} — ещё в работе")));
    }
    let ticker = venue_ticker::ticker_on(core, deal.held_asset(), v);
    let step = crate::market_rd!(core.inner.market).pair(v, &ticker, &crate::core::types::Cash::Base).map(|p| p.step_size);
    Facts {
        money,
        qty: deal.qty,
        others: o.qty + o.pending.iter().map(|p| p.record).sum::<Decimal>(),
        owners,
        leaving,
        buying,
        wait,
        step,
    }
}

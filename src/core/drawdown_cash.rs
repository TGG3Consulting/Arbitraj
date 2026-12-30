//! Файл: core/drawdown_cash.rs
//! Что делает: решение 770, П5.2 — деньги биржи с несколькими валютами в слепке просадки (решение 414), одной суммой в валюте сети D:
//! - факт — остаток каждой валюты, за которую биржа торгует (и той, что ещё держат сделки), × K этой биржи в момент слепка;
//! - чужое на счёте (выручка и возвраты сделок других направлений) — сырыми суммами по тем же валютам и по тому же K: то, что лежит на счёте,
//!   вычитается ровно тем же числом, каким вошло;
//! - своё в пути считает drawdown_ledger.rs — по K входа сделки: по нему же будет итог закрытия.
//!
//! Дальше баланс просадки двигают только итоги сделок (drawdown.rs advance), поэтому новый K не рисует ни прибыли, ни убытка.
//! K валюты нет, а деньги в ней есть — слепок снимается по остальным, эти деньги записаны в нём отдельно (Snap.missing) и видны на экране. K пришёл —
//! fill прибавляет их и к балансу, и к пику: ни прибыли, ни снятой паузы. Баланс биржи для этого заново не спрашивается.
//! Биржу для всех её направлений спрашивает один запрос: пока он идёт, остальные ждут его ответа.
//! У кошелька DEX валюта одна; у биржи без списка валют — тоже: read — None, слепок считается как раньше.
//! Кто вызывает: drawdown_snap.rs (read, fill), cash_rate_job.rs (fill), drawdown_ledger.rs (on_place, held, lacks, raw). От чего зависит: quotes.rs (валюты биржи), cash_rate.rs, cash_unit.rs (перевод),
//! deal_cash.rs, cash_return_hold.rs, drawdown_fact.rs (остатки), day_pair_cycle.rs, net_cash.rs (валюта сети направления).
//! Настройки: venue.quote_list, venue.quote_asset, dex.net_currency — только чтение.

use std::sync::Arc;

use rust_decimal::Decimal;
use tokio::sync::OnceCell;

use crate::core::types::{Balance, Cash as Label, VenueId};
use crate::settings::venue_dir::DirKind;
use crate::settings::venue_quotes;
use crate::storage::journal::Level;

use super::cash_unit::{self, NoRate, Rates};
use super::deal::Deal;
use super::drawdown_fact::Place;
use super::engine::{Core, lk};
use super::quotes::Quotes;

/// Деньги биржи по валютам и K одного слепка.
pub(super) struct Cash {
    rates: Rates,
    /// Основная валюта биржи: её подписи в записях нет.
    main: String,
    /// Валюта → свободно и заморожено на торговом счёте.
    rows: Vec<(String, Decimal)>,
}

/// Валюта сети D направления. Биржа ↔ биржа сети в имени не несёт: валюта сетей бота одна — она, иначе валюта сети биржи. Ошибки: не задана.
fn unit(core: &Core, p: &str, pl: &Place) -> Result<String, String> {
    if super::day_pair::kind_of(p) != Some(DirKind::CexCex) {
        let dex = super::day_pair_cycle::dex(core, super::day_pair_cycle::chain_of(p));
        return super::net_cash::of_venue(core, &dex.ok_or("DEX нет в реестре площадок")?);
    }
    let mut nets = super::quotes::net_currencies(core);
    nets.sort();
    nets.dedup();
    match nets.as_slice() {
        [one] => Ok(one.clone()),
        _ => super::net_cash::of_venue(core, &pl.venue),
    }
}

/// Идущий запрос остатков биржи: ответ — всем, кто его ждёт.
pub(super) type Reading = Arc<OnceCell<Result<Vec<Balance>, String>>>;

/// Остатки торгового счёта: запрос этой биржи уже идёт — его ответ, иначе свой. Ошибки: сбой баланса.
async fn balances(core: &Core, pl: &Place) -> Result<Vec<Balance>, String> {
    let cell = lk(&core.inner.draw_reads).entry(pl.venue.clone()).or_default().clone();
    let got = cell.get_or_init(|| super::drawdown_fact::trading(core, pl)).await.clone();
    // Ответ отдан: следующий спросит заново.
    let mut all = lk(&core.inner.draw_reads);
    if all.get(&pl.venue).is_some_and(|x| Arc::ptr_eq(x, &cell)) {
        all.remove(&pl.venue);
    }
    got
}

/// Что делает: K валюты пришёл — деньги, которых слепки без него не видели, прибавляются к слепку, балансу и пику (drawdown.rs add). Остальное и паузы
/// не меняются. Запросов нет. Принимает: ядро. Ошибок нет: K ещё нет — ждут дальше.
pub(super) async fn fill(core: &Core) {
    let lock = core.inner.channel_day.write().await;
    let (today, mut book) = super::daily::today_book(core);
    let mut told = vec![];
    for (p, st) in book.draw.iter_mut().filter(|(_, st)| !st.snap.missing.is_empty()) {
        let Ok(pl) = super::drawdown_fact::place(core, p) else { continue };
        let Ok(d) = unit(core, p, &pl) else { continue };
        let rates = super::cash_rate::now(core, &d);
        for (cur, x) in std::mem::take(&mut st.snap.missing) {
            match cash_unit::to_unit(x, &pl.venue, &cur, &rates) {
                Ok(sum) => {
                    super::drawdown::add(st, sum);
                    told.push((pl.venue.clone(), format!("Просадка {}: K {cur} получен — {} {cur} = {} {d} прибавлены к слепку и пику", super::day_pair::label(p), x.normalize(), sum.round_dp(2))));
                }
                Err(_) => st.snap.missing.push((cur, x)),
            }
        }
    }
    if told.is_empty() {
        return;
    }
    let trip = super::daily::commit(core, today, book).await;
    drop(lock);
    super::daily_commit::announce(core, &trip).await;
    for (v, text) in told {
        core.inner.deps.log(Level::Info, "core.drawdown_snap", Some(&v.0), text, None).await;
    }
}

/// Что делает: читает деньги площадки покупки по валютам, одним запросом баланса. Принимает: ядро, id направления, площадку покупки. Возвращает: None —
/// валюта у площадки одна, слепок прежний. Ошибки: валюта сети не задана, сбой баланса.
pub(super) async fn read(core: &Core, p: &str, pl: &Place) -> Result<Option<Cash>, String> {
    if pl.dex {
        return Ok(None);
    }
    let Some(q) = Quotes::of(core, &pl.venue) else { return Ok(None) };
    if q.held.is_empty() && !venue_quotes::is_set(&core.inner.deps.settings, &pl.venue.0) {
        return Ok(None);
    }
    let d = unit(core, p, pl)?;
    let list = balances(core, pl).await?;
    let sum = |cur: &str| list.iter().filter(|b| b.asset == cur).map(|b| b.free + b.locked).sum();
    let rows = q.pairs().map(|(_, cur)| (cur.clone(), sum(cur))).collect();
    Ok(Some(Cash { rates: super::cash_rate::now(core, &d), main: q.main, rows }))
}

impl Cash {
    /// Сумма валюты — в D. Ошибки: NoRate.
    fn to_unit(&self, pl: &Place, cur: &str, sum: Decimal) -> Result<Decimal, NoRate> {
        cash_unit::to_unit(sum, &pl.venue, cur, &self.rates)
    }

    /// Факт в D: валюты, у которых K есть. Ошибок нет.
    pub fn fact(&self, pl: &Place) -> Decimal {
        self.rows.iter().filter_map(|(cur, x)| self.to_unit(pl, cur, *x).ok()).sum()
    }

    /// Валюты без K и их остаток, сырой. Ошибок нет.
    pub fn lacks(&self, pl: &Place) -> Vec<(String, Decimal)> {
        self.rows.iter().filter(|(cur, x)| self.to_unit(pl, cur, *x).is_err()).cloned().collect()
    }

    /// Остатки словами: «1000 USDT + 300 USDC». Ошибок нет.
    pub fn words(&self) -> String {
        let all: Vec<String> = self.rows.iter().map(|(cur, x)| format!("{} {cur}", x.normalize())).collect();
        all.join(" + ")
    }

    /// Выручка продаж сделки на этом счёте в валюте `cur`, сырая, без комиссий в ней же. `unpriced` — только продажи, у которых нет K входа. Ошибок нет.
    pub fn raw(&self, d: &Deal, pl: &Place, cur: &str, unpriced: bool) -> Decimal {
        let here = d.sells.iter().filter(|s| pl.same(&s.request.venue, d.dex_account.as_ref()));
        let mine = here.filter(|s| !unpriced || super::deal_cash::net_value(d, s, &self.main).is_err());
        mine.map(|s| {
            let name = super::deal_cash::name(d, &s.request.venue, &s.request.cash).unwrap_or_else(|| match &s.request.cash {
                Label::Base => self.main.clone(),
                Label::Named(t) => t.to_string(),
                Label::Token(x) => x.0.to_string(),
            });
            let got = if name == cur { s.filled_qty * s.avg_price } else { Decimal::ZERO };
            got - s.fee_in(cur)
        })
        .sum()
    }

    /// Выручка продаж чужой сделки, лежащая на этом счёте, в D по K слепка. Ошибок нет: валюты без K нет и в факте.
    pub fn on_place(&self, d: &Deal, pl: &Place) -> Decimal {
        self.rows.iter().filter_map(|(cur, _)| self.to_unit(pl, cur, self.raw(d, pl, cur, false)).ok()).sum()
    }

    /// Строки резерва возвратов на счёте: (сделка, сумма в D по K слепка). Ошибок нет.
    pub fn held(&self, core: &Core, pl: &Place) -> Vec<(String, Decimal)> {
        let of = |cur: &str| super::cash_return_hold::held(core, &pl.venue, pl.acc.as_ref(), cur).lines;
        let rows = self.rows.iter().flat_map(|(cur, _)| of(cur).into_iter().map(move |(id, _, x)| (id, cur, x)));
        rows.filter_map(|(id, cur, x)| Some((id, self.to_unit(pl, cur, x).ok()?))).collect()
    }
}

//! Файл: core/manual_price/near.rs
//! Что делает: решение 732 — «Запрос цены» видит наши сделки, которые продадут ту же монету на этой площадке раньше (решение 682): цена цели
//! считается после них, как у «Перегона», и человеку названо, кто это. Соседей нет — прежний расчёт, новых запросов нет. Посчитать с ними
//! не вышло (DEX не ответил на пару котировок) — тоже прежний.
//! Кого видела эта оценка, в сверку перед переводом (return_again.rs seen) не пишется: здесь только показ, перевод оценит цель заново.
//! Кто вызывает: manual_price.rs (scenario_for). От чего зависит: return_depth.rs (look, Ahead), return_depth_book.rs, deep_book.rs,
//! trade_ops.rs (kind). Настроек нет.

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cash, DexAccountId, Quote, VenueId};
use crate::gateway::contract::VenueKind;

use super::super::deal::Deal;
use super::super::engine::Core;
use super::super::deep_book;
use super::super::exec_book::Book;
use super::super::return_depth::{self, Ahead};
use super::super::relay_target::Leg;
use super::super::return_depth_book;
use super::super::trade_ops;

/// Соседи на цели и сколько их монет уйдёт раньше.
pub(super) struct Around {
    ids: String,
    pub off: Decimal,
    ticker: String,
}

/// Соседи сделки на цели. None — их нет, это площадка, где монета лежит, или их количество не посчиталось. Ошибок нет.
pub(super) fn around(core: &Core, deal: &Deal, venue: &VenueId, asset: &Asset) -> Option<Around> {
    if *venue == deal.at {
        return None;
    }
    let near = return_depth::look(core, deal, venue, asset)?;
    Some(Around { ids: near.ids, off: near.off.ok()?, ticker: asset.ticker.clone() })
}

impl Around {
    /// Строка человеку. Ошибок нет.
    pub fn text(&self) -> String {
        format!("Раньше там продадут наши сделки {} — {} {}; сумма посчитана после них.", self.ids, self.off.normalize(), self.ticker)
    }

    /// Причина отказа вместе с соседями. Ошибок нет.
    pub fn explain(&self, why: &str) -> String {
        format!("{why} (раньше там продадут наши сделки {} — {} {})", self.ids, self.off.normalize(), self.ticker)
    }

    /// Стакан биржи после соседей; DEX — None. Решение 751: не хватило обычного на соседей и наши `n` — самый полный. Ошибки:
    /// снимок не взят.
    pub async fn book(&self, core: &Core, venue: &VenueId, asset: &Asset, cash: &Cash, n: Decimal) -> Result<Option<Book>, String> {
        if trade_ops::kind(core, venue)? != VenueKind::Cex {
            return Ok(None);
        }
        let b = deep_book::book(core, venue, asset, cash, self.off + n).await.map_err(|e| e.message)?;
        Ok(Some(return_depth_book::after(&b, self.off)?))
    }

    /// DEX: выручка и котировка наших `n` монет после соседей. None — посчитать не вышло. Ошибка: глубины на всё не осталось.
    pub async fn dex(&self, core: &Core, wallet: Option<&DexAccountId>, venue: &VenueId, asset: &Asset, n: Decimal, leg: &Leg) -> Option<Result<(Decimal, Quote), String>> {
        let (net, q, left) = Ahead::new(self.off, leg).sell(core, wallet, venue, asset, n).await.ok()?;
        if left < n {
            return Some(Err(self.explain(&format!("{}: глубины хватает на {} из {n}", venue.0, left.normalize()))));
        }
        Some(Ok((net, q)))
    }
}

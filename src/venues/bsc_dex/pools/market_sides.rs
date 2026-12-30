//! Файл: venues/bsc_dex/pools/market_sides.rs
//! Что делает: решение 750 — запись пула рынка перевернулась. Пул «монета — промежуточная», обе монеты которого — в подписке и в списке
//! промежуточных, лежит в реестре монетой той, что в списке позже (market_mids.rs). Список сменили — retain снимает запись, а новая
//! читается с другой монетой: «покупка» и «продажа» в прежних итогах проверок поменялись бы местами.
//! - Left — память реестра рынка «снятый пул → его монета»: пишет Registry::retain, чьим бы вызовом он ни был (подписка, снятие
//!   рынка, перечитывание);
//! - flipped — найденный пул снят раньше с другой монетой: итоги проверок, сверенные стороны и слот глубины стираются, до новых
//!   проверок пул не торгуется — и продажа монеты, что уже на кошельке, через него тоже. Монета прежняя — ничего не стирается.
//!
//! Опоздавшая проба прежней подписки не запишется (check/newest.rs), сверка квотера сверяет монету записи (check/quoter_one.rs); проба
//! крючка не сверяется — её заменит следующий замер, а перед сделкой крючок пробуется заново. У вселенной — universe_sides.rs.
//! Кто вызывает: pools/{registry, market, attach}.rs.
//! От чего зависит: check/newest.rs (flipped), pools/{registry, quoter_marks, depth_book, discover, listen}.rs. Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::discover::Found;
use super::listen::Pools;

/// Монеты снятых пулов (см. шапку). Дёшево клонируется.
#[derive(Clone, Default)]
pub struct Left(Arc<Mutex<HashMap<PoolRef, Address>>>);

impl Left {
    /// Запомнить снятые пулы. Ошибок нет.
    pub(super) fn note(&self, gone: Vec<(PoolRef, Address)>) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).extend(gone);
    }

    /// Монета, с которой пул был снят; память о нём — долой. None — не снимался. Ошибок нет.
    fn take(&self, r: &PoolRef) -> Option<Address> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).remove(r)
    }
}

/// Найденные пулы, снятые раньше с другой монетой, — прежние итоги долой (см. шапку). Принимает: окружение, пулы до чтения. Ошибок
/// нет.
pub(super) fn flipped(p: &Pools, found: &[Found]) {
    for f in found {
        let r = &f.reference;
        if p.reg.contains(r) || p.reg.left().take(r).is_none_or(|coin| coin == f.coin) {
            continue;
        }
        p.checks.flipped(r);
        p.reg.set_verified(r, 0);
        p.reg.depth().lock().remove(r);
    }
}

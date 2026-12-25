//! Файл: venues/bsc_dex/quote/cycle_uni_memo.rs
//! Что делает: решение 668 — итог расчёта круга на следующий проход. Проход считал заново все отобранные круги, хотя пулы
//! большинства не менялись. Круг берётся из памяти, если у всех его пулов те же поколение и блок состояния и те же итоги
//! проверок, не менялись настройки, чаевые и режимы, а вход помещается в сегодняшний потолок. Цена газа, курс натива и курс
//! базы не порог, а поправка: затраты и прибыль пересчитываются по сегодняшним. В займе у того же кредитора на этом блоке
//! должно хватать суммы при той же комиссии; составная база (bases_convert.rs) считается всегда. Иначе — полный расчёт. Помнятся только сигналы: отказ и ожидание считаются.
//! Кто вызывает: quote/cycle_uni_calc.rs; хранит cycle_wait.rs Memory. От чего зависит: quote/{cycle, cycle_bases,
//! flash_book, bases_liquid}.rs, check/state.rs (PoolFacts), num.rs. Настройки: нет.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolState;

use super::super::check::state::PoolFacts;
use super::super::num;
use super::bases_liquid::Via;
use super::cycle_bases::{Pass, Pick};
use super::route_paths::RoutePath;
use super::{cycle::CycleSignal, flash_book};
use crate::core::types::FlashInfo;

/// Курсы баз за единицу — один раз на проход.
#[derive(Default)]
pub struct Prices(HashMap<Address, Option<Decimal>>);

impl Prices {
    pub fn get(&mut self, p: &Pass<'_>, t: Address) -> Option<Decimal> {
        *self.0.entry(t).or_insert_with(|| {
            let dec = p.q.tokens.decimals_known(t)?;
            p.price(t, dec, Decimal::ONE, true).filter(|x| *x > Decimal::ZERO)
        })
    }
}

/// Сигнал режима: сигнал, займ, курс базы за единицу в момент расчёта.
type Row = (CycleSignal, Option<FlashInfo>, Decimal);

/// Итог круга и то, при чём он верен.
pub struct Done {
    pools: u64,
    facts: Vec<Arc<PoolFacts>>,
    settings: u64,
    modes: [bool; 2],
    tip: Decimal,
    gas: U256,
    native: Decimal,
    rows: Vec<Row>,
}

/// Отпечаток состояния пулов круга. None — запись вне реестра или курс зависит от времени. Ошибок нет.
fn pools(path: &RoutePath) -> Option<u64> {
    let mut h = DefaultHasher::new();
    for s in &path.steps {
        let e = &s.edge.entry;
        if e.state_gen == 0 || matches!(&e.pool.state, PoolState::Ekubo(d) if d.twamm.is_some()) {
            return None;
        }
        (e.state_gen, e.pool.block, s.token_in).hash(&mut h);
    }
    Some(h.finish())
}

fn facts(p: &Pass<'_>, path: &RoutePath) -> Vec<Arc<PoolFacts>> {
    path.steps.iter().map(|s| p.q.checks.pool_arc(&s.edge.entry.pool.reference)).collect()
}

/// Что делает: запомнить сигналы круга. Принимает: проход, путь, режимы, сигналы, курсы баз. Возвращает: None — помнить
/// нечего или нельзя. Ошибок нет.
pub fn keep(p: &Pass<'_>, path: &RoutePath, modes: [bool; 2], picks: &[Pick], prices: &mut Prices) -> Option<Done> {
    let rows: Option<Vec<Row>> =
        picks.iter().map(|x| Some((x.sig.clone(), x.flash.clone(), prices.get(p, x.sig.base)?))).collect();
    Some(Done {
        pools: pools(path)?,
        facts: facts(p, path),
        settings: p.q.ctx.settings.generation(),
        modes,
        tip: p.tip,
        gas: p.gas,
        native: p.native?,
        rows: rows.filter(|r| !r.is_empty())?,
    })
}

impl Done {
    /// Что делает: сигналы круга по сегодняшним газу и курсам (см. шапку). Возвращает: None — считать заново. Ошибок нет.
    pub fn again(&self, p: &Pass<'_>, path: &RoutePath, modes: [bool; 2], prices: &mut Prices) -> Option<Vec<Pick>> {
        let now = facts(p, path);
        let same = now.len() == self.facts.len() && now.iter().zip(&self.facts).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same
            || pools(path) != Some(self.pools)
            || self.settings != p.q.ctx.settings.generation()
            || (self.modes, self.tip) != (modes, p.tip)
        {
            return None;
        }
        self.rows.iter().map(|r| self.renew(p, r, prices)).collect()
    }

    fn renew(&self, p: &Pass<'_>, (old, flash, was): &Row, prices: &mut Prices) -> Option<Pick> {
        let mut sig = old.clone();
        let price = prices.get(p, sig.base)?;
        // Обмен выручки составной базы зависит от рынка, а не от пулов круга: проверяется каждый проход.
        let market = p.liquid.via(p.ladder, sig.base) != Via::Direct;
        if market || sig.input > p.cap_usd.checked_div(price)? {
            return None;
        }
        if p.gas != self.gas {
            let (then, today) = (num::to_decimal(self.gas, num::BNB_DECIMALS)?, num::to_decimal(p.gas, num::BNB_DECIMALS)?);
            // Комиссия L1 сетей OP Stack от цены газа не пропорциональна — такой круг считается заново.
            if then * Decimal::from(sig.gas_units) != sig.gas_bnb {
                return None;
            }
            sig.gas_bnb = today * Decimal::from(sig.gas_units);
        }
        // Курс базы на входе сигнала сдвинулся во столько же раз, что и за единицу.
        let pin = (self.native * old.bnb_cost).checked_div(old.bnb_cost_in_base?)? * price.checked_div(*was)?;
        sig.bnb_cost = sig.gas_bnb + sig.tip_bnb;
        let cost = (p.native? * sig.bnb_cost).checked_div(pin)?;
        let fee = match flash {
            Some(f) => self.loan(p, &sig, f)?,
            None => Decimal::ZERO,
        };
        (sig.bnb_cost_in_base, sig.net_profit) = (Some(cost), Some(sig.gross_profit - cost - fee));
        let usd = sig.net_profit.map(|v| v * pin);
        Some(Pick { sig, flash: flash.clone(), usd })
    }

    /// Комиссия займа, если у того же кредитора на этом блоке хватает суммы и комиссия прежняя. Ошибок нет.
    fn loan(&self, p: &Pass<'_>, sig: &CycleSignal, f: &FlashInfo) -> Option<Decimal> {
        let lender = p.lenders.iter().find(|l| l.label() == f.lender)?;
        let dec = p.q.tokens.decimals_known(sig.base)?;
        let amount = num::to_units(sig.input, dec)?;
        let (_, offer) = flash_book::known(&p.q.ctx, &[*lender], sig.base, p.block)?.pop()?;
        let offer = offer.ok().filter(|o| o.available >= amount)?;
        num::to_decimal(offer.fee.of(amount), dec).filter(|x| *x == f.fee_base)
    }
}

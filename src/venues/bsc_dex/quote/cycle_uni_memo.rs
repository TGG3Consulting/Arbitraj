//! Файл: venues/bsc_dex/quote/cycle_uni_memo.rs
//! Что делает: решение 668 — итог расчёта круга на следующий проход. Проход считал заново все отобранные круги, хотя пулы
//! большинства не менялись. Круг берётся из памяти, если у всех его пулов те же поколение и блок состояния и те же итоги
//! проверок, не менялись настройки, чаевые, режимы и кошельки (исполнитель, заёмщик, маппинг — accounts/mark.rs), те же монеты
//! круга есть на кошельках, а вход помещается в сегодняшний потолок режима (у займа свой — cycle_bases_gate.rs top_usd). Цена газа, курс натива и курс
//! базы не порог, а поправка: затраты и прибыль пересчитываются по сегодняшним. В займе у того же кредитора на этом блоке
//! должно хватать суммы при той же комиссии; составная база (bases_convert.rs) считается всегда. Иначе — полный расчёт. Помнятся только сигналы: отказ и ожидание считаются.
//! Кто вызывает: quote/cycle_uni_calc.rs; хранит cycle_wait.rs Memory. От чего зависит: quote/{cycle, cycle_bases,
//! flash_book, bases_liquid}.rs, check/state.rs (PoolFacts), settings/accounts/mark.rs, num.rs. Настройки: нет.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolState;

use super::super::check::state::PoolFacts;
use super::super::num;
use super::bases_liquid::{Fair, Via};
use super::cycle_bases::{Pass, Pick, top_usd};
use super::route_paths::RoutePath;
use super::{Quoting, cycle::CycleSignal, flash_book};
use crate::core::types::FlashInfo;
use crate::settings::accounts::mark::Mark;

/// Курсы баз за единицу — один раз на проход.
#[derive(Default)]
pub struct Prices(HashMap<Address, Option<Fair>>);

impl Prices {
    pub fn get(&mut self, p: &Pass<'_>, t: Address) -> Option<Decimal> {
        self.fair(p, t).map(|x| x.0)
    }

    /// Курс и верят ли ему (решение 720).
    fn fair(&mut self, p: &Pass<'_>, t: Address) -> Option<Fair> {
        *self.0.entry(t).or_insert_with(|| {
            let dec = p.q.tokens.decimals_known(t)?;
            p.priced(t, dec, Decimal::ONE).filter(|x| x.0 > Decimal::ZERO)
        })
    }
}

/// Сигнал режима: сигнал, займ, курс базы за единицу в момент расчёта.
type Row = (CycleSignal, Option<FlashInfo>, Decimal);

/// Общее для всех кругов прохода, при чём сигналы верны. Снимается до расчёта (of): сменилось по ходу — круг посчитается снова.
#[derive(Clone, PartialEq)]
pub struct At {
    settings: u64,
    wallets: Mark,
    modes: [bool; 2],
    tip: Decimal,
}

impl At {
    /// Принимает: проход, режимы, поколение настроек на начало прохода. Ошибок нет.
    pub fn of(p: &Pass<'_>, modes: [bool; 2], settings: u64) -> Self {
        Self { settings, wallets: p.q.ctx.settings.accounts().state_mark(), modes, tip: p.tip }
    }
}

/// Итог круга и то, при чём он верен.
pub struct Done {
    pools: u64,
    facts: Vec<Arc<PoolFacts>>,
    at: At,
    /// Какие монеты круга могут быть базой режима кошелька (по порядку шагов).
    own: Vec<bool>,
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

/// Итоги проверок пулов круга — снимаются до расчёта, как At. Ошибок нет.
pub fn facts(q: &Quoting, path: &RoutePath) -> Vec<Arc<PoolFacts>> {
    path.steps.iter().map(|s| q.checks.pool_arc(&s.edge.entry.pool.reference)).collect()
}

/// Базы режима кошелька среди монет круга — то же условие, что у выбора базы (cycle_bases.rs choose): список, касса с
/// остатком от шага, наличие на кошельке. Ошибок нет.
fn own(p: &Pass<'_>, path: &RoutePath, prices: &mut Prices) -> Vec<bool> {
    let mut one = |t: Address| {
        let rich = |p1: Decimal| p.q.tokens.decimals_known(t).is_some_and(|d| p.enough(t, d, p1));
        p.owned(t) && (p.bases.contains(&t) || prices.get(p, t).is_none_or(rich))
    };
    path.steps.iter().map(|s| one(s.token_in)).collect()
}

/// Что делает: запомнить сигналы круга. Принимает: проход, путь, (итоги проверок и общее — снятые до расчёта), сигналы,
/// курсы баз. Возвращает: None — помнить нечего или нельзя. Ошибок нет.
pub fn keep(p: &Pass<'_>, path: &RoutePath, (facts, at): (Vec<Arc<PoolFacts>>, &At), picks: &[Pick], prices: &mut Prices) -> Option<Done> {
    let rows: Option<Vec<Row>> =
        picks.iter().map(|x| Some((x.sig.clone(), x.flash.clone(), prices.get(p, x.sig.base)?))).collect();
    Some(Done {
        pools: pools(path)?,
        facts,
        at: at.clone(),
        own: own(p, path, prices),
        gas: p.gas,
        native: p.native?,
        rows: rows.filter(|r| !r.is_empty())?,
    })
}

impl Done {
    /// Что делает: сигналы круга по сегодняшним газу и курсам (см. шапку). Возвращает: None — считать заново. Ошибок нет.
    pub fn again(&self, p: &Pass<'_>, path: &RoutePath, (now, at): (&[Arc<PoolFacts>], &At), prices: &mut Prices) -> Option<Vec<Pick>> {
        let same = now.len() == self.facts.len() && now.iter().zip(&self.facts).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same || self.at != *at || pools(path) != Some(self.pools) || self.own != own(p, path, prices) {
            return None;
        }
        self.rows.iter().map(|r| self.renew(p, r, prices)).collect()
    }

    fn renew(&self, p: &Pass<'_>, (old, flash, was): &Row, prices: &mut Prices) -> Option<Pick> {
        let mut sig = old.clone();
        let (price, sure) = prices.fair(p, sig.base)?;
        // Решение 698: сомнение в курсе снимается проверкой чужих пулов — такой круг считается заново.
        if !sure || sig.exec_note.as_deref() == Some(super::side_trust::DOUBT) {
            return None;
        }
        // Обмен выручки составной базы зависит от рынка, а не от пулов круга: проверяется каждый проход.
        let market = p.liquid.via(&p.q.ctx, p.g, p.ladder, sig.base) != Via::Direct;
        if market || sig.input > top_usd(&p.q.ctx, p.cap_usd, flash.is_some()).checked_div(price)? {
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
        // Решение 697: круг не пересчитан, но курс прохода свежий — сделка берёт его, а не прошлый (feed.stale_after_ms).
        p.tell(sig.base, (pin, sure));
        let usd = sig.net_profit.map(|v| v * pin);
        Some(Pick { sig, flash: flash.clone(), usd, sure })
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

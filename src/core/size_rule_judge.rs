//! Файл: core/size_rule_judge.rs
//! Что делает: судья бисекции границ по правилам (решение 644): объём, уже посчитанный полностью, — по его расчёту, остальные —
//! пробой кривой (size.rs Curve::rules) без котировки DEX. Помнит пробы: по ним счётчик знает, сколько котировок сбережено.
//! Кто вызывает: core/size_rule_bounds.rs.
//! От чего зависит: core/size.rs, core/size_memo.rs, core/size_bisect.rs. Настройки: нет.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

use super::size::{Curve, Fail, Point};
use super::size_bisect::{Judge, Mark, mark_of};
use super::size_memo::Memo;

/// Уже посчитанные объёмы подбора.
type Known<C> = BTreeMap<u64, Result<Point<<C as Curve>::Data>, Fail>>;

/// Судья по правилам.
pub(super) struct Rules<'a, C: Curve> {
    curve: &'a mut C,
    step: Decimal,
    budget: Decimal,
    known: &'a Known<C>,
    /// Полный расчёт наибольшего объёма (нужен низу DEX → биржа).
    full: Option<&'a C::Data>,
    /// Объём → вид и сколько котировок DEX спросил бы здесь полный расчёт.
    seen: BTreeMap<u64, (Mark, u32)>,
    /// Хоть одна проба состоялась.
    works: bool,
}

/// Сколько котировок DEX спросила бы прежняя бисекция.
pub(super) struct Asked {
    by: BTreeMap<u64, (Mark, u32)>,
    /// На один допустимый объём.
    pub per: u32,
}

impl Asked {
    /// Сбережено: пробы без тех объёмов, что посчитаны полностью. Ошибок нет.
    pub fn saved(&self, counted: &[u64]) -> u32 {
        let left = self.by.iter().filter(|(n, _)| !counted.contains(n));
        left.map(|(_, (_, q))| q).sum()
    }
}

impl<'a, C: Curve> Rules<'a, C> {
    pub fn new(m: &'a mut Memo<'_, C>, hi: Option<u64>) -> Self {
        let known = &m.map;
        let full = hi.and_then(|n| known.get(&n)?.as_ref().ok());
        Rules {
            curve: &mut *m.curve,
            step: m.step,
            budget: m.budget,
            known,
            full: full.map(|p| &p.data),
            seen: BTreeMap::new(),
            works: false,
        }
    }

    /// Счёт проб; None — кривая проб не даёт (круг, докупка, снимок, обе стороны биржи). Ошибок нет.
    pub fn asked(self) -> Option<Asked> {
        let per = self.seen.values().map(|x| x.1).max().unwrap_or(0);
        self.works.then_some(Asked { by: self.seen, per })
    }
}

impl<C: Curve> Judge for Rules<'_, C> {
    /// Проба дешёвая и идёт по одной; поток уступаем раз в шаг бисекции (решение 90). Ошибок нет.
    async fn many(&mut self, _ns: &[u64]) {
        tokio::task::yield_now().await;
    }

    async fn mark(&mut self, n: u64) -> Result<Mark, Fail> {
        if let Some(r) = self.known.get(&n) {
            return mark_of(r);
        }
        if let Some((mark, _)) = self.seen.get(&n) {
            return Ok(*mark);
        }
        let q = Decimal::from(n) * self.step;
        let Some(r) = self.curve.rules(q, self.budget, self.full).await else {
            return Err(Fail::Stop("проба по правилам невозможна".into()));
        };
        self.works = true;
        let mark = mark_of(&r.verdict)?;
        self.seen.insert(n, (mark, r.quotes));
        Ok(mark)
    }
}

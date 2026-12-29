//! Файл: core/size_rules.rs
//! Что делает: решение 644 — проба объёма по одним правилам, без котировки DEX. Правила не копируются: считает та же модель
//! costs.rs evaluate_capped, а источник данных (costs_source.rs Source) — пробник:
//! - биржа → DEX: бюджет по стакану, пределы ордера и коридор A, вывод, депозит, шаг — как в расчёте; первое же обращение к
//!   DEX значит «правила пройдены», дальше не считаем;
//! - DEX → биржа (только низ): покупку DEX берём из полного расчёта наибольшего объёма — та же средняя цена, затраты в монете
//!   и затраты перевода по доле объёма; депозит, шаг, стакан, пределы ордера B и минимум возврата — как в расчёте.
//!
//! Проба — не ответ: найденную границу и соседний шаг подтверждает полный расчёт (size_rule_bounds.rs).
//! Обе стороны DEX, обе биржи — пробы нет: первое считает круг, второму котировка DEX не нужна.
//! Кто вызывает: core/size_source.rs, core/size_curve.rs SourceCurve (Curve::rules); on — size_source.rs, replay/ctx.rs.
//! От чего зависит: costs.rs, costs_exit.rs (coin_fee), costs_source.rs, dirctx.rs.
//! Настройки: size.bounds_by_rules (вся система, необязательная).

use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;

use crate::settings::read::At;
use crate::settings::store::Store;

use super::convert::Rates;
use super::costs::{self, Calc, Source};
use super::costs_exit::coin_fee;
use super::dirctx::DirCtx;
use super::size::Fail;
use super::types::{Cost, Direction, OwnPx, Quote};

/// Имя настройки.
pub const NAME: &str = "size.bounds_by_rules";

/// Искать ли границы объёма по правилам. Не задана или неверна — нет. Ошибок нет.
pub fn on(s: &Store) -> bool {
    s.flag(NAME, At::default()).unwrap_or(false)
}

/// Итог пробы.
#[derive(Debug)]
pub struct Rule {
    /// Ok — все правила до DEX пройдены.
    pub verdict: Result<(), Fail>,
    /// Сколько котировок DEX спросил бы здесь полный расчёт (для счётчика): продажа — доля глубины и цена.
    pub quotes: u32,
}

/// Что делает: проба объёма (см. шапку). Принимает: контекст, объём, источник расчёта, бюджет, полный расчёт наибольшего
/// объёма (нужен, когда покупка на DEX). Возвращает: итог; None — проба здесь невозможна. Ошибок нет.
pub async fn check<S: Source>(
    cx: &DirCtx,
    qty: Decimal,
    src: &S,
    budget: Decimal,
    top: Option<&Calc>,
) -> Option<Rule> {
    // Правил пары нет — сторона не биржа (dirctx_venue.rs pair_rules).
    let sells = match (&cx.pair_a, &cx.pair_b) {
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => return None,
    };
    let probe = Probe {
        src,
        top: if sells { None } else { Some(top?) },
        passed: AtomicBool::new(false),
    };
    let r = costs::evaluate_capped(cx, qty, &probe, Some(budget)).await;
    let verdict = match r {
        Err(e) if !probe.passed.load(Ordering::Relaxed) => Err(e),
        _ => Ok(()),
    };
    let quotes = match (sells, &verdict) {
        (true, Ok(())) => 2,
        (true, Err(_)) => 0,
        (false, _) => 1,
    };
    Some(Rule { verdict, quotes })
}

/// Источник-пробник.
struct Probe<'a, S> {
    src: &'a S,
    /// Полный расчёт наибольшего объёма: покупка — на DEX. None — на DEX продажа.
    top: Option<&'a Calc>,
    /// Дошли до того, чего правила не требуют: расчёт остановлен нами, а не отказом.
    passed: AtomicBool,
}

impl<S> Probe<'_, S> {
    fn stop<T>(&self) -> Result<T, Fail> {
        self.passed.store(true, Ordering::Relaxed);
        Err(Fail::Stop("правила пройдены".into()))
    }
}

/// Затрата по доле объёма. Ошибок нет.
fn part(mut c: Cost, share: Decimal) -> Cost {
    c.amount *= share;
    c
}

impl<S: Source> Source for Probe<'_, S> {
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        match self.top {
            None if sell => self.stop(),
            Some(c) if !sell => {
                let (q, share) = (&c.buy_quote, qty / c.qty);
                Ok(Quote {
                    venue: q.venue.clone(),
                    asset: q.asset.clone(),
                    side: q.side,
                    qty,
                    fillable_qty: qty,
                    avg_price: q.avg_price,
                    costs: q.costs.iter().map(|x| part(x.clone(), share)).collect(),
                    route: None,
                    signal_route: None,
                    pick: None,
                    at: q.at,
                    cash: crate::core::types::Cash::Base,
                    raw: None,
                })
            }
            _ => self.src.quote(d, sell, qty).await,
        }
    }

    async fn fillable(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Decimal, Fail> {
        if sell && self.top.is_none() {
            return self.stop();
        }
        self.src.fillable(d, sell, qty).await
    }

    fn worst(
        &self,
        d: &Direction,
        sell: bool,
        qty: Decimal,
        avg: Decimal,
    ) -> Result<OwnPx, Fail> {
        self.src.worst(d, sell, qty, avg)
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        let Some(c) = self.top else {
            return self.src.withdraw(cx, amount).await;
        };
        // Перевод с DEX — из того же полного расчёта: шлюз на пробе не спрашиваем.
        let held = || c.qty - coin_fee(&c.buy_quote.costs, &c.direction.asset.ticker);
        let sent = c.transfer_sent_a.unwrap_or_else(held);
        let lines = c.costs.iter().filter(|l| l.stage == "перевод");
        let cost = lines.map(|l| Cost::new(l.kind, l.amount, l.asset.clone(), l.in_price));
        Ok(cost.map(|x| part(x, amount / sent)).collect())
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.src.ret(cx, amount).await
    }

    /// Курсы нужны только прибыли: все правила уже пройдены.
    async fn rates(
        &self,
        _cx: &DirCtx,
        _coin: &str,
        _price: Decimal,
        _must: &[Cost],
    ) -> Result<Rates, Fail> {
        self.stop()
    }
}

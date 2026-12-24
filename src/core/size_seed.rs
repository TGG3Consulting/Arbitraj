//! Файл: core/size_seed.rs
//! Что делает: решение 602 (t159 рев.1) — итог обычного подбора кандидата (границы, найденный объём, пороги), отданный
//! верху прибыли (size_topup.rs, size_check.rs), и порядок «сначала ответ»: пока size.bound_mode задана, расчёт кандидата идёт под
//! коробкой SEED; верх для уже отвеченного кандидата считается в своей задаче ПОСЛЕ того, как расчёт полностью закончен
//! (принятый уже отдан исполнителю) — перед ордером новых операций нет (Р1 критики). Режим не задан — ничего не делает.
//! Кто вызывает: core/candidates.rs (after), core/profit.rs (keep), core/size_topup.rs (take, answered).
//! От чего зависит: core/{size, size_mode, size_check, sieve_trim}.rs.
//! Настройки: size.bound_mode (через size_mode.rs).

use std::cell::RefCell;
use std::future::Future;
use std::time::Instant;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::core::types::Direction;

use super::engine::Core;
use super::size::{Found, Params, SizeChoice};

tokio::task_local! { static SEED: RefCell<Held>; }

/// Коробка кандидата: итог подбора и ответ расчёта (принят ли; None — расчёта не было или вышел срок).
#[derive(Default)]
struct Held {
    seed: Option<Seed>,
    accepted: Option<bool>,
}

/// Что известно после обычного подбора.
#[derive(Debug, Clone)]
pub struct Seed {
    pub choice: SizeChoice,
    pub budget: Decimal,
    pub step: Decimal,
    /// Наименьший и наибольший допустимый объём и найденный — номера шагов; None — сетка объёмов не равномерная.
    pub range: Option<(u64, u64, u64)>,
    /// Пороги направления: прибыль и %.
    pub min: (Decimal, Decimal),
    /// Ранний выход 337: уточнения и финальной котировки не было.
    pub early: bool,
    /// Когда подбор кончился (дальше — финальная котировка).
    pub at: Instant,
}

/// Что делает: кладёт итог подбора в коробку кандидата; коробки нет (режим не задан, предпроверка) — ничего. Принимает:
/// параметры и итог подбора. Ошибок нет.
pub fn keep<T>(p: &Params, f: &Found<T>) {
    let _ = SEED.try_with(|s| {
        let c = &f.choice;
        let n = |q: Decimal| (q / p.step).floor().to_u64();
        let range = (p.ext.sell_grid.is_none() && p.step > Decimal::ZERO)
            .then(|| Some((n(c.min_qty)?, n(c.max_qty)?, n(c.qty)?)))
            .flatten();
        s.borrow_mut().seed = Some(Seed {
            choice: c.clone(),
            budget: p.budget,
            step: p.step,
            range,
            min: (
                p.ext.min_usd.unwrap_or_default(),
                p.ext.min_pct.unwrap_or_default(),
            ),
            early: f.early,
            at: Instant::now(),
        });
    });
}

/// Забирает итог подбора из коробки. Ошибок нет: None — подбора не было или итог уже забран.
pub fn take() -> Option<Seed> {
    SEED.try_with(|s| s.borrow_mut().seed.take()).ok().flatten()
}

/// Кладёт ответ расчёта в коробку (решение 632, запись sieve_trim.rs); коробки нет — ничего. Ошибок нет.
pub fn answered(accepted: bool) {
    let _ = SEED.try_with(|s| s.borrow_mut().accepted = Some(accepted));
}

/// Что делает: расчёт кандидата целиком, затем (режим задан) фоновая сверка верха своей задачей. Принимает: ядро,
/// направление, расчёт. Ошибок нет.
pub async fn after(core: &Core, d: &Direction, work: impl Future<Output = ()>) {
    let Some(rule) = super::size_mode::rule(&core.inner.deps.settings) else {
        return work.await;
    };
    let work = Box::pin(work);
    let held = SEED
        .scope(RefCell::default(), async {
            work.await;
            SEED.with(RefCell::take)
        })
        .await;
    if held.seed.is_none() && held.accepted.is_none() {
        return;
    }
    let (core, d) = (core.clone(), d.clone());
    tokio::spawn(async move {
        if let Some(ok) = held.accepted {
            super::sieve_trim::count(&core, &d, ok).await;
        }
        if let Some(seed) = held.seed {
            super::size_check::background(&core, &d, rule, seed).await;
        }
    });
}

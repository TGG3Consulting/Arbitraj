//! Файл: venues/bsc_dex/pools/universe_judge.rs
//! Что делает: оценка прочитанных денег пулов вселенной (вынесена из universe_screen.rs, решение 669) — чистый счёт без узла.
//! - Деньги пула: курс есть у обеих монет — сумма двух сторон; у одной — две её стороны (вторая оценивается такой же).
//!   Раньше считалась одна сторона дважды: у пула, где деньги в другой монете, их не было видно, и он спал. На записи Umbrae
//!   (13 подключаемых при пороге 10) пул с 345 USD в WETH и 1 USDC по одной из сторон — мелкий;
//! - курс монеты без курса — от этого пула: сторона, чей курс от пула денежнее, делится на остаток второй. Вес курса — деньги
//!   этой же стороны, а не всего пула: у перекошенного пула он мал и чужой курс не вытеснит, — и не больше веса курса, от
//!   которого он посчитан: выведенный курс не надёжнее своего источника.
//!
//! Кто вызывает: pools/universe_screen.rs; тесты universe_small_tests.rs. От чего зависит: pools/{universe_prices, universe_store}.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::universe_prices::Prices;
use super::universe_store::UniPool;

/// Остатки (token0, token1) в целых токенах; None — decimals монеты неизвестны (их не спрашивают, пока у монеты нет курса).
pub type Bal = (Option<Decimal>, Option<Decimal>);

/// Итог предотбора куска.
#[derive(Default)]
pub struct Verdict {
    /// Подключать: пул и оценка ликвидности (USD-монета сети).
    pub on: Vec<(UniPool, Decimal)>,
    /// Ниже порога — спят.
    pub asleep: usize,
    /// Без курса обоих токенов.
    pub unpriced: Vec<UniPool>,
    /// Ниже порога — сами пулы (для uni_sleep — пробуждение по событию добавления ликвидности).
    pub sleepers: Vec<UniPool>,
    /// Ниже порога, а деньги на одной из сторон есть (наибольшая сторона, USD-монета сети) — решает universe_small.rs.
    pub weak: Vec<(UniPool, Decimal)>,
    /// Не оцениваются (нативная валюта V4 — С11, нет настройки читателя вида).
    pub singletons: usize,
}

impl Verdict {
    /// Пул спит. Ошибок нет.
    pub(super) fn sleep(&mut self, p: UniPool) {
        self.asleep += 1;
        self.sleepers.push(p);
    }
}

/// Оценка (см. шапку): `pools` — пулы и остатки (None — не прочитан: спит). Курсы учатся по ходу; не оценённые повторяются один
/// раз после курсов куска. Ошибок нет.
pub fn judge(prices: &Prices, pools: Vec<(UniPool, Option<Bal>)>, min: Decimal) -> Verdict {
    let mut v = Verdict::default();
    let mut again = Vec::new();
    let mut list = pools;
    for round in 0..2 {
        for (p, bal) in std::mem::take(&mut list) {
            let Some((b0, b1)) = bal else {
                v.sleep(p);
                continue;
            };
            // Курс и вес его источника — у стороны, остаток которой известен.
            let s0 = prices.source(&p.token0).filter(|_| b0.is_some());
            let s1 = prices.source(&p.token1).filter(|_| b1.is_some());
            if s0.is_none() && s1.is_none() {
                if round == 0 {
                    again.push((p, bal));
                } else {
                    v.unpriced.push(p);
                }
                continue;
            }
            // Переполнение Decimal (огромный остаток × курс) — оценка вне разумного: пул не подключается.
            let side = |s: Option<(Decimal, Decimal)>, b: Option<Decimal>| s.zip(b).and_then(|(s, b)| b.checked_mul(s.0));
            let (v0, v1) = (side(s0, b0), side(s1, b1));
            let (sure, from) = if s0.map(|x| x.1) >= s1.map(|x| x.1) { (v0, s0) } else { (v1, s1) };
            let twice = sure.and_then(|x| x.checked_mul(Decimal::TWO));
            let usd = if s0.is_some() && s1.is_some() { v0.zip(v1).and_then(|(a, b)| a.checked_add(b)) } else { twice };
            let Some(usd) = usd.filter(|u| *u >= min && !u.is_zero()) else {
                v.weak.push((p, v0.unwrap_or_default().max(v1.unwrap_or_default())));
                continue;
            };
            if let (Some(half), Some(money), Some((_, base))) = (sure.filter(|x| !x.is_zero()), twice, from) {
                // Нулевой остаток — checked_div даёт None, курс не учится.
                for (t, b) in [(p.token0, b0), (p.token1, b1)] {
                    if let Some(x) = b.and_then(|b| half.checked_div(b)) {
                        prices.learn(t, x, money.min(base));
                    }
                }
            }
            v.on.push((p, usd));
        }
        list = std::mem::take(&mut again);
    }
    v
}

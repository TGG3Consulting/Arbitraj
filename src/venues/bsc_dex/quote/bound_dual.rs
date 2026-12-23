//! Файл: venues/bsc_dex/quote/bound_dual.rs
//! Что делает: решение 602 (t159 рев.1, теоремы 2 и 3) — строгая прямая стороны DEX: при ЛЮБОЙ цене монеты ν и ценах
//! промежуточных μ
//! - продажа: k·выручка − газ ≤ k·ν·s + A;   - покупка: −k·вложение − газ ≤ −k·ν·q + A,
//!   A = Σ (k·a_e − g_e)⁺ по пулам, a_e — верх выгоды пула (bound_tangent.rs), g_e — газ его обмена в валюте сети; если у
//!   всех пулов монеты скобка < 0 — вместо их суммы одна наибольшая (маршрут проходит хотя бы один пул монеты).
//!
//! Верность от подбора ν и μ не зависит — от него зависит только теснота. Подбор: функция выпукла, при данной ν
//! промежуточные независимы; секущие с концов отрезка по знаку производной (поток токена), стоп — прямая в x не выше
//! нужного, доказанно выше него или отрезок сжался. Все пулы — из белого списка (bound_gas.rs white), иначе n/a.
//! Кто вызывает: venues/bsc_dex/frozen_upper.rs, тесты.
//! От чего зависит: quote/{bound_tangent, bound_lowest}.rs, pools/registry.rs (Entry), ctx.rs.
//! Настройки: через bound_tangent.rs — dex.v2_fee_pct [вид пула V2].

use alloy_primitives::Address;
use rust_decimal::Decimal;

use super::super::ctx::Ctx;
use super::super::pools::registry::Entry;
use super::bound_lowest::lowest;
use super::bound_tangent::{Touch, sup};
use super::bound_touch::{BIG, Res};

/// Пул стороны и газ его обмена (валюта сети, ≥ 0; 0 — низ газа не доказан).
#[derive(Clone)]
pub struct PoolIn {
    pub entry: Entry,
    pub gas: Decimal,
}

/// Промежуточная: пулы «монета — она» и «она — валюта сети», её лучший курс к валюте сети (начало подбора).
#[derive(Clone)]
pub struct MidIn {
    pub token: (Address, u8),
    pub coin: Vec<PoolIn>,
    pub cash: Vec<PoolIn>,
    pub price: Decimal,
}

/// Сторона DEX целиком (маршруты до двух обменов).
#[derive(Clone)]
pub struct Net {
    pub sell: bool,
    pub coin: (Address, u8),
    pub cash: (Address, u8),
    /// Пулы «монета — валюта сети».
    pub direct: Vec<PoolIn>,
    pub mids: Vec<MidIn>,
    /// Лучшая цена монеты (продажа — ρ, покупка — 1/ρ): начало подбора ν.
    pub price: Decimal,
}

/// Прямая: вклад стороны не больше slope·x + add (x — монет).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tangent {
    pub slope: Decimal,
    pub add: Decimal,
}

/// Группа пулов при заданных ценах: сумма положительных скобок, наибольшая скобка, потоки входа и выхода открытых.
#[derive(Clone, Copy)]
struct Sum {
    plus: Decimal,
    top: Option<Decimal>,
    x_in: Decimal,
    x_out: Decimal,
}

impl Net {
    /// Что делает: прямая стороны, тесная в точке x (см. шапку). Принимает: окружение, монет x, множитель k (0…1), нужное
    /// значение прямой в x, точность подбора промежуточных (≥ 0). Возвращает: Tangent. Ошибки: текст — верх не строится.
    pub fn line(
        &self,
        ctx: &Ctx,
        x: Decimal,
        k: Decimal,
        want: Decimal,
        tol: Decimal,
    ) -> Res<Tangent> {
        let two = Decimal::TWO;
        let ends = if self.sell {
            (self.price / two, self.price)
        } else {
            (self.price, self.price * two)
        };
        let sign = if self.sell { k } else { -k };
        let at = |nu: Decimal| -> Res<(Decimal, Decimal, Decimal)> {
            let (add, flow) = self.total(ctx, nu, k, tol)?;
            let value = sign
                .checked_mul(nu)
                .and_then(|v| v.checked_mul(x))
                .ok_or(BIG)?;
            let slope = sign * (x - flow);
            Ok((value.checked_add(add).ok_or(BIG)?, slope, add))
        };
        let best = lowest(at, ends, Some(want), Decimal::ZERO)?;
        Ok(Tangent {
            slope: sign.checked_mul(best.at).ok_or(BIG)?,
            add: best.data,
        })
    }

    /// A при цене монеты ν (лучшие μ) и поток монеты через открытые пулы. Ошибки: как line.
    fn total(&self, ctx: &Ctx, nu: Decimal, k: Decimal, tol: Decimal) -> Res<(Decimal, Decimal)> {
        let one = Decimal::ONE;
        let mut coin = self.group(ctx, &self.direct, (self.coin, self.cash), (nu, one), k)?;
        let mut rest = Decimal::ZERO;
        for m in &self.mids {
            let two = Decimal::TWO;
            let ends = if self.sell {
                (m.price / two, m.price)
            } else {
                (m.price, m.price * two)
            };
            let at = |mu: Decimal| -> Res<(Decimal, Decimal, (Sum, Sum))> {
                let a = self.group(ctx, &m.coin, (self.coin, m.token), (nu, mu), k)?;
                let b = self.group(ctx, &m.cash, (m.token, self.cash), (mu, one), k)?;
                // Поток промежуточной: пришло − ушло (производная по её цене).
                let slope = k * (a.mid_flow(self.sell) - b.mid_flow(!self.sell));
                let slope = if self.sell { slope } else { -slope };
                Ok((a.plus.checked_add(b.plus).ok_or(BIG)?, slope, (a, b)))
            };
            let (a, b) = lowest(at, ends, None, tol)?.data;
            coin = coin.join(a)?;
            rest = rest.checked_add(b.plus).ok_or(BIG)?;
        }
        // Ни одна скобка пулов монеты не положительна — ровно одна, наибольшая.
        let own = if coin.plus > Decimal::ZERO {
            coin.plus
        } else {
            coin.top.ok_or("пулов монеты нет")?
        };
        let flow = if self.sell { coin.x_in } else { coin.x_out };
        Ok((own.checked_add(rest).ok_or(BIG)?, flow))
    }

    /// Скобки пулов пары (a, b): продажа меняет a → b, покупка b → a; цены токенов пары — (p_a, p_b). Ошибки: как line.
    fn group(
        &self,
        ctx: &Ctx,
        pools: &[PoolIn],
        (a, b): ((Address, u8), (Address, u8)),
        (p_a, p_b): (Decimal, Decimal),
        k: Decimal,
    ) -> Res<Sum> {
        let zero = Decimal::ZERO;
        let mut s = Sum {
            plus: zero,
            top: None,
            x_in: zero,
            x_out: zero,
        };
        let ((i, o), prices) = if self.sell {
            ((a, b), (p_b, p_a))
        } else {
            ((b, a), (p_a, p_b))
        };
        for p in pools {
            let t: Touch = sup(ctx, &p.entry, i.0, (i.1, o.1), prices)?;
            let v = k
                .checked_mul(t.value)
                .ok_or(BIG)?
                .checked_sub(p.gas)
                .ok_or(BIG)?;
            s.top = Some(s.top.map_or(v, |m| m.max(v)));
            if v > zero {
                s.plus = s.plus.checked_add(v).ok_or(BIG)?;
                s.x_in = s.x_in.checked_add(t.x_in).ok_or(BIG)?;
                s.x_out = s.x_out.checked_add(t.x_out).ok_or(BIG)?;
            }
        }
        Ok(s)
    }
}

impl Sum {
    /// Сколько промежуточной прошло через группу: она выход (true) или вход. Ошибок нет.
    fn mid_flow(self, out: bool) -> Decimal {
        if out { self.x_out } else { self.x_in }
    }

    /// Две группы пулов монеты вместе. Ошибки: переполнение.
    fn join(self, o: Sum) -> Res<Sum> {
        let add = |a: Decimal, b: Decimal| a.checked_add(b).ok_or(BIG);
        Ok(Sum {
            plus: add(self.plus, o.plus)?,
            top: self.top.max(o.top),
            x_in: add(self.x_in, o.x_in)?,
            x_out: add(self.x_out, o.x_out)?,
        })
    }
}

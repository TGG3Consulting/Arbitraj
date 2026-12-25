//! Файл: venues/bsc_dex/check/quoter_fee_sums.rs
//! Что делает: решение 560 — входы доказательства комиссии пары по роутеру (суммы условия (а) правила), по сторонам.
//! Новых чисел и настроек нет: суммы — то, чем бот и так меряет этот пул, в расчётной монете. Порядок набора на
//! стороне: сумма сверки самой стороны (у сверяемой стороны — её вход первой сверки как есть), сумма сверки другой
//! стороны (check/quoter_amount.rs side_usd), наш максимум на сделку (max_trade_usd), check.probe_usdt, наименьший
//! signal.probe_usd (probe_low); у бота без бирж, где максимум и есть check.probe_usdt (решение 665), — ещё его половина (667). Сумма не задана, равна нулю или не переводится во вход — пропускается; сумма, равная
//! своей сумме сверки стороны, заново не пересчитывается (дала бы вторую, почти равную точку). Перевод суммы во вход
//! — как у сверки (check/quoter_verify.rs): покупка — встречный токен пула (counter: курс промежуточной монеты,
//! решение 52), продажа — монеты на эту сумму по цене пула на блоке сверки (quote/spot.rs coins_for). Повторы
//! снимаются по входу в единицах токена, отдельно на каждой стороне. На каждую сторону нужно не меньше двух разных
//! входов (MIN — константа логики решения 560: смысл слов «на нескольких суммах», не порог из настроек); меньше —
//! «мало сумм» (few). Точки берутся и в сторону, которая сама не сверяется: это только чтение роутера, сверенной оно
//! сторону не делает. Три функции: sums — суммы из хранилища настроек; inputs — чистое снятие повторов по входам;
//! both — склейка с курсом промежуточной монеты и ценой пула (тесты покрывают первые две и few).
//! Кто вызывает: check/quoter_fee.rs; тесты (tests/v2_fee_router_560/sums.rs).
//! От чего зависит: check/quoter_amount.rs, check/quoter_verify.rs (counter), check/quoter_fee_batch.rs (Inputs),
//! quote/spot.rs, pools/listen.rs (Pools).
//! Настройки: money.max_per_trade_usd, check.probe_usdt, signal.probe_usd (только чтение; через side_usd — глубина).

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::Side;

use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::quote::spot;
use super::quoter_fee_batch::Inputs;
use super::{quoter_amount, quoter_verify};

/// Наименьшее число разных входов на сторону (решение 560: «на нескольких суммах» — не меньше двух; не настройка).
pub const MIN: usize = 2;

/// Суммы из хранилища настроек в расчётной монете, по порядку набора: наш максимум, check.probe_usdt, наименьший
/// signal.probe_usd, без бирж — половина максимума. Не задана, не читается или ноль — пропущена, без ошибки. Принимает: пулы. Ошибок нет.
pub fn sums(p: &Pools) -> Vec<Decimal> {
    let max = quoter_amount::max_trade_usd(p).ok();
    let probe = p.ctx.dec("check.probe_usdt").ok();
    let low = quoter_amount::probe_low(p).ok().flatten();
    // Решение 667: без бирж наш максимум — сам check.probe_usdt; вторая сумма — его половина (в пределах измеренного).
    let half = max.filter(|m| probe == Some(*m) && low.is_none() && circle_only(p)).map(|m| m / Decimal::TWO);
    [max, probe, low, half]
        .into_iter()
        .flatten()
        .filter(|v| !v.is_zero())
        .collect()
}

/// Наш максимум задан только строкой «DEX ↔ DEX»: ни у одного направления с биржей его нет. Ошибок нет.
fn circle_only(p: &Pools) -> bool {
    let (s, dex) = (&p.ctx.settings, p.ctx.place.id);
    let acc = s.accounts();
    let cexes = s.venue_kinds().cexes().unwrap_or_default();
    let mapped: Vec<String> = cexes.into_iter().filter(|c| acc.row_at(c, dex).is_some()).collect();
    matches!(quoter_amount::fold_of(s, quoter_amount::MAX, (dex, &mapped, false), Decimal::max), Ok(None))
}

/// Входы стороны без повторов (чистая). Первая точка — свой вход стороны как есть; дальше суммы по порядку: равная
/// своей сумме сверки — не пересчитывается, не перевелась или дала ноль — пропускается, повтор по единицам токена —
/// снимается. Принимает: (свою сумму сверки, её вход; None — нет), прочие суммы, перевод суммы во вход. Ошибок нет.
pub fn inputs(
    own: (Option<Decimal>, Option<U256>),
    sums: &[Decimal],
    to_input: impl Fn(Decimal) -> Option<U256>,
) -> Vec<U256> {
    let mut out: Vec<U256> = own.1.into_iter().filter(|x| !x.is_zero()).collect();
    for s in sums.iter().filter(|s| Some(**s) != own.0) {
        if let Some(x) = to_input(*s).filter(|x| !x.is_zero())
            && !out.contains(&x)
        {
            out.push(x);
        }
    }
    out
}

/// Причина «мало сумм» (None — входов хватает). Принимает: число разных входов покупки и продажи. Ошибок нет.
pub fn few(buy: usize, sell: usize) -> Option<String> {
    (buy < MIN || sell < MIN).then(|| {
        format!(
            "мало сумм: на сторону нужно не меньше двух разных входов (покупка {buy}, продажа {sell}); суммы — из \
             money.max_per_trade_usd, check.probe_usdt и signal.probe_usd; задайте check.probe_usdt или \
             signal.probe_usd, отличные от суммы сверки"
        )
    })
}

/// Входы обеих сторон (склейка, см. шапку). Принимает: пулы, запись из памяти, свежую запись на блоке сверки, знаки
/// расчётной монеты, сверяемую сторону с её суммой сверки и входом первой сверки. Возвращает: входы по сторонам.
/// Ошибки (текст причины «не доказано»): на стороне меньше двух разных входов.
pub fn both(
    p: &Pools,
    e: &Entry,
    fresh: &Entry,
    usdt_dec: u8,
    (side, usd, amount): (Side, Decimal, U256),
) -> Result<Inputs, String> {
    let common = sums(p);
    // Сумма → встречный токен пула (покупка) или → монеты по цене пула на блоке сверки (продажа).
    let counter = |v: Decimal| quoter_verify::counter(p, e, usdt_dec, v).ok();
    let convert = |s: Side, v: Decimal| match s {
        Side::Buy => counter(v),
        Side::Sell => counter(v).and_then(|c| spot::coins_for(fresh, c)),
    };
    let other = match side {
        Side::Buy => Side::Sell,
        Side::Sell => Side::Buy,
    };
    let other_usd = quoter_amount::side_usd(p, e, usdt_dec, other)
        .ok()
        .map(|a| a.usd);
    let one = |s: Side| {
        let (own, cross) = if s == side {
            ((Some(usd), Some(amount)), other_usd)
        } else {
            let first = other_usd.and_then(|v| convert(s, v));
            ((other_usd, first), Some(usd))
        };
        let list: Vec<Decimal> = cross.into_iter().chain(common.iter().copied()).collect();
        inputs(own, &list, |v| convert(s, v))
    };
    let out = Inputs {
        buy: one(Side::Buy),
        sell: one(Side::Sell),
    };
    match few(out.buy.len(), out.sell.len()) {
        Some(why) => Err(why),
        None => Ok(out),
    }
}

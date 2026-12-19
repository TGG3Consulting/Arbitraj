//! Файл: venues/bsc_dex/check/quoter_verify.rs
//! Что делает: сверка одной стороны пула с квотером своей DEX (после фильтра ликвидности): пустой пул / не хватает
//! ликвидности на сумму — честная причина; у пула с крючком B/C — за вычетом измеренного влияния крючка на сторону;
//! покупка и продажа — независимо (решение 73).
//! Решение 261 (Тигран 12.11): сверка — на ОДНОМ блоке: пул прочитан заново на голове H (check/quoter_block.rs at_head —
//! один раз на пул, после проверки настроек, лениво), математика по свежему состоянию и квотер на H
//! (check/quoter_compare.rs); сумма стороны —
//! min(наш максимум money.max_per_trade_usd среди направлений с DEX, ликвидность стороны в полосе) USDT
//! (check/quoter_amount.rs; пул с крючком B/C — прежняя check.probe_usdt), для пула с промежуточной монетой — пересчёт
//! во встречный токен по живому пулу (решение 52, quote/rate.rs). Итог: прошла / пауза (расхождение на одном блоке) /
//! иная причина / «не сверено (блок)».
//! Решение 335: влияние крючка — check/hook_store.rs for_verify; пауза у пула с крючком B/C в безопасную сторону —
//! перемер на том же H и повтор (check/quoter_reprobe.rs). Настройки не заданы — как раньше.
//! Решение 560: пауза с цифрами у простой пары V2 — сначала доказательство комиссии пары по ответу роутера на том же H
//! (check/quoter_fee.rs): доказана — сторона «прошла» с ней, нет — прежняя пауза с припиской.
//! Решение 581 (Б): после 335 и 560 — правило «в нашу сторону» (check/quoter_favour.rs); итог — check/quoter_verdict.rs.
//! Кто вызывает: check/quoter_one.rs.
//! От чего зависит: check/quoter_block.rs, check/quoter_compare.rs, check/quoter_amount.rs, check/hook_store.rs,
//! check/quoter_reprobe.rs, check/quoter_fee.rs, check/quoter_favour.rs, check/quoter_verdict.rs, quote/emptiness.rs,
//! quote/spot.rs, pools/registry.rs.
//! Настройки: dex.quoter_max_diff_pct, money.max_per_trade_usd, check.probe_usdt,
//! hooks.reprobe_before_pause, dex.quoter_favour_max_pct [bsc_dex] (через вызываемые).

use rust_decimal::Decimal;

use crate::core::types::{HookImpact, Side};

use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::quote::emptiness;
use super::quoter_amount;
use super::quoter_block::{self, Head, NOT_CHECKED};
use super::quoter_verdict::verdict;
use super::{hook_store, reprobe_rule};
/// Решение 581 (Б5): итог стороны и перевод суммы — check/quoter_verdict.rs (прежние пути импорта сохранены).
pub use super::quoter_verdict::{Verdict, usdt_decimals};
pub(super) use super::quoter_verdict::counter;

/// Причина «влияние крючка ещё не измерено»: такой пул сверяется снова, как только крючок измерен (check/cycle.rs
/// будит цикл сигналом «пул готов», check/quoter_cycle.rs hook_measured).
pub const HOOK_WAIT: &str = "влияние крючка ещё не измерено — сверка с квотером невозможна";

/// Отказ сверки: причина и, если это «не задана настройка», её имя — из ошибки там, где она возникла
/// (GatewayError.setting): по нему сторона перепроверяется при задании именно этой настройки (решение 75).
pub type Fail = (String, Option<String>);

/// Причина без имени настройки. Ошибок нет.
pub(super) fn plain(why: impl Into<String>) -> Fail {
    (why.into(), None)
}

/// Ошибка шлюза → отказ с именем настройки, если оно есть. Ошибок нет.
pub(super) fn from_err(e: crate::gateway::errors::GatewayError) -> Fail {
    // Решение 449 (общее правило): закрытые секреты (ключ узла {key}) — ожидание secrets_wait::KEY, сторона сверяется
    // сразу при разблокировке (quoter_cycle.rs), а не через dex.quoter_check_s.
    super::super::secrets_wait::split(e)
}

/// Сверка стороны пула (после фильтра глубины этой стороны; решение 73 — стороны независимо): покупка — сумма стороны
/// во встречном токене в пул; продажа — монеты на эту сумму по цене пула на H (quote/spot.rs, без обмена). Настройки
/// (влияние крючка, сумма, допуск) — до обращения к узлу (ревью #65); голова и свежее чтение — в `head` (одно на пул:
/// None — ещё не читали); перемер влияния на блоке (решение 335) — в `cache` (один на пул); `at` — голова пачки сверки
/// (check/quoter_batch.rs; None — своя голова). Принимает: пулы, запись из памяти, (голову пула, перемер, голову
/// пачки), знаки USDT, сторону. Возвращает: итог. Ошибок нет.
pub async fn verify(
    p: &Pools,
    e: &Entry,
    (head, cache, at): (
        &mut Option<Head>,
        &mut Option<(u64, HookImpact)>,
        Option<u64>,
    ),
    usdt_dec: u8,
    side: Side,
) -> Verdict {
    if emptiness::empty(e) {
        return Verdict::Fail(plain(emptiness::EMPTY));
    }
    let old = match hook_store::for_verify(&p.checks, e) {
        Ok(v) => v,
        Err(why) => return Verdict::Fail(plain(why)),
    };
    // Ревью 3 (Б4, Н-в): сторона пула с крючком «не прошла» — её сверять не на чем (в котировку она не идёт).
    if let Some(why) = old
        .as_ref()
        .and_then(|i| super::hook_fold::side_fail(i, side == Side::Buy))
    {
        return Verdict::Fail(plain(format!(
            "проверка крючка на эту сторону не прошла: {why}"
        )));
    }
    // Решение «335 (лесенка влияния)»: пул с крючком B/C сверяется на верхней точке лесенки стороны — её входе и
    // влиянии на нём (как сумма сверки пулов без крючка: min(наш максимум, ликвидность стороны), решение 261).
    let top = old
        .as_ref()
        .and_then(|i| reprobe_rule::side_steps(i, side).last().cloned());
    let pct = match &top {
        Some(t) => t.pct,
        None => old
            .as_ref()
            .map_or(Decimal::ZERO, |i| reprobe_rule::side_pct(i, side)),
    };
    // Сумма — по глубине стороны в памяти (её же фильтр глубины пропустил сторону; кэш глубины свежим чтением не
    // трогается).
    let a = match &top {
        Some(t) => quoter_amount::Amount {
            usd: t.usd,
            physical_input: None,
            shallow: false,
            source: format!(
                "верхняя точка лесенки влияния крючка ({} {})",
                t.usd,
                super::quote_label::of(&p.ctx)
            ),
        },
        None => match quoter_amount::side_usd(p, e, usdt_dec, side) {
            Ok(a) => a,
            Err(f) => return Verdict::Fail(f),
        },
    };
    let amount = match (&top, a.physical_input) {
        (Some(t), _) => t.amount_in,
        (None, Some(input)) => input,
        (None, None) => match counter(p, e, usdt_dec, a.usd) {
            Ok(v) => v,
            Err(f) => return Verdict::Fail(f),
        },
    };
    if let Err(err) = p.ctx.dec("dex.quoter_max_diff_pct") {
        return Verdict::Fail(from_err(err));
    }
    // Задача settle-base-verify: голова пачки известна (`at`) — пул читается на ней без своего eth_blockNumber.
    if head.is_none() {
        *head = Some(match at {
            Some(b) => quoter_block::read_at(p, e, b).await,
            None => quoter_block::at_head(p, e).await,
        });
    }
    let fresh: &Entry = match head.as_ref() {
        Some(Head::Ready { entry, .. }) => &**entry,
        Some(Head::NoBlock(why)) => return Verdict::NoBlock(why.clone()),
        Some(Head::Fail(f)) => return Verdict::Fail(f.clone()),
        None => return Verdict::NoBlock(format!("{NOT_CHECKED}: голова не прочитана")),
    };
    if emptiness::empty(fresh) {
        return Verdict::Fail(plain(emptiness::EMPTY));
    }
    // Аудит 28.11.2026, п. 3: мелкая сторона — доля суммы, которую сторона пропускает целиком, заново по состоянию на H
    // (check/quoter_shallow.rs): сумма по памяти у края карты тиков после сдвига цены к H выходила за карту.
    let (amount, a) = match super::quoter_shallow::at_head(&p.ctx, fresh, side, amount, a) {
        Ok(v) => v,
        Err(why) => return Verdict::Fail(plain(why)),
    };
    let (token_in, amount) = match side {
        Side::Buy => (fresh.usdt, amount),
        // Верхняя точка лесенки продажи — уже монеты (вход пула продажи).
        Side::Sell if top.is_some() || a.physical_input.is_some() => (fresh.coin, amount),
        // Продажа — монеты на ту же сумму по цене пула на H, без обмена на стороне покупки (решение 73): у пула с
        // ликвидностью только с одной стороны цены покупка невозможна, а продажа глубокая — стороны независимы.
        Side::Sell => match super::super::quote::spot::coins_for(fresh, amount) {
            Some(c) if !c.is_zero() => (fresh.coin, c),
            _ => {
                return Verdict::Fail(plain(
                    "цены пула нет — монет на сумму сверки продажи не посчитать",
                ));
            }
        },
    };
    let sum = format!(
        "сумма сверки {} {} — {}",
        a.usd.round_dp(2),
        super::quote_label::of(&p.ctx),
        a.source
    );
    // Решения 335, 560, 581: первая сверка, перемер крючка, комиссия пары V2, «в нашу сторону» (check/quoter_favour.rs).
    let asked = (side, token_in, amount, a.usd, usdt_dec);
    let got = super::quoter_favour::chain(p, e, (head, cache), (old, pct), asked).await;
    verdict(p, e, got, sum, a.usd).await
}

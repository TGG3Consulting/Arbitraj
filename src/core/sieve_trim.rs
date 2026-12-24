//! Файл: core/sieve_trim.rs
//! Что делает: решение 632 — отсев по границе (sieve.rs) с верхом курса DEX без пустых пулов V3 (venues/bsc_dex/quote/
//! bound_empty.rs: доказанно ничего не отдают). Прежний отсев их считает: пустой пул с ценой у края диапазона делает верх
//! слабым или недействующим, и такие кандидаты идут в расчёт. Отсечь их раньше значит посчитать меньше кандидатов,
//! поэтому включение проверяется записью:
//! - size.bound_mode не задана — этот файл не работает, отсев прежний;
//! - record — после ответа, своей задачей (count): счётчики сводки dex.quote_count, поле size_bound: empty_seen — посчитан
//!   кандидат, у которого исключение меняет верх; empty_cut — отсев без пустых пулов отсёк бы его; empty_cut_accepted —
//!   расчёт его при этом принял (и запись core.sieve_audit). Данные — на миг после ответа: их могла сдвинуть и своя
//!   сделка. Строгая сверка прибыльных — на снимке: size_live.rs берёт тот же верх без пустых пулов, отсёк бы проходящий
//!   объём — violation, и search для этих видов пулов не действует до перезапуска;
//! - search — отсекает (cut, счётчик empty_applied), но только с допуском усиленного отсева: sieve.audit_share > 0,
//!   сверок достаточно, нарушений нет (size_ready.rs), направление не исключено. Иначе — как record.
//!
//! Кто вызывает: core/sieve.rs (cut), core/size_seed.rs (count), тесты (allowed, tally).
//! От чего зависит: core/{sieve, sieve_side, size_live, size_mode, size_ready, size_bound_rec}.rs, gateway/rate_bound.rs.
//! Настройки: size.bound_mode, size.bound_min_tight, sieve.audit_share (через size_mode.rs).

use serde_json::json;

use crate::core::types::{Direction, Side};
use crate::gateway::rate_bound::{DexBound, without_empty};
use crate::settings::store::Store;
use crate::storage::journal::Level;

use super::dirctx::DirCtx;
use super::engine::Core;
use super::sieve::{Checked, Sieve, check, verdict};
use super::sieve_side::{Got, side};
use super::size_bound_rec as rec;

/// Верх стороны DEX без пустых пулов и тип направления. None — стороны DEX нет, верх не строится или исключение его не
/// меняет. Ошибок нет.
async fn bound(core: &Core, d: &Direction) -> Option<(&'static str, DexBound)> {
    let (sell, v) = super::size_live::dex_of(core, d)?;
    let s = if sell { Side::Sell } else { Side::Buy };
    let was = side(core, d, &v, s).await;
    let Ok(Got::Dex(now)) = without_empty(side(core, d, &v, s)).await else {
        return None;
    };
    let same = match &was {
        Ok(Got::Dex(b)) => *b == now,
        Ok(Got::Book(..)) => true,
        // Прежний верх не помещался в число; прочие причины от пустых пулов не зависят.
        Err((class, _)) => *class != "overflow",
    };
    (!same).then_some((rec::way(Some(sell)), now))
}

/// Что делает: можно ли отсекать по верху без пустых пулов (см. шапку). Принимает: настройки, направление, его тип, виды
/// пулов набора. Ошибок нет.
pub fn allowed(s: &Store, d: &Direction, way: &str, kinds: &[&'static str]) -> bool {
    super::size_mode::sieve_on(s)
        && !rec::excluded(d)
        && super::size_mode::rule(s)
            .is_some_and(|r| super::size_ready::lack_sieve(&r, way, kinds).is_none())
}

/// Что делает: отсев без пустых пулов для кандидата, которого прежний отсев пропустил. Принимает: ядро, направление,
/// контекст. Возвращает: Cut — только в режиме search с допуском; иначе None. Ошибок нет.
pub(super) async fn cut(core: &Core, d: &Direction, cx: &DirCtx) -> Option<Sieve> {
    let s = &core.inner.deps.settings;
    // Режим — первым: без него ни одной новой операции.
    if !super::size_mode::sieve_on(s) {
        return None;
    }
    let (way, b) = bound(core, d).await?;
    if !allowed(s, d, way, &b.kinds) {
        return None;
    }
    let Sieve::Cut { reason, mut data } = without_empty(verdict(core, d, cx)).await else {
        return None;
    };
    rec::bump_plain("empty_applied");
    data["empty_pools"] = json!("исключены");
    let reason = format!("{reason}; пустые пулы V3 исключены (решение 632)");
    Some(Sieve::Cut { reason, data })
}

/// Что делает: какие счётчики записи отметить по отсеву прежнему и без пустых пулов. Принимает: оба итога, принял ли
/// расчёт. Возвращает: имена счётчиков. Ошибок нет.
pub fn tally(was: &Sieve, now: &Sieve, accepted: bool) -> &'static [&'static str] {
    match (was, now) {
        // Прежний отсев отсекает и сам — данные сменились, исключение ни при чём.
        (Sieve::Cut { .. }, _) => &[],
        (_, Sieve::Cut { .. }) if accepted => &["empty_seen", "empty_cut", "empty_cut_accepted"],
        (_, Sieve::Cut { .. }) => &["empty_seen", "empty_cut"],
        _ => &["empty_seen"],
    }
}

/// Что делает: запись для посчитанного кандидата (см. шапку) — после ответа, решений не меняет. Принимает: ядро,
/// направление, принял ли расчёт. Ошибок нет.
pub(super) async fn count(core: &Core, d: &Direction, accepted: bool) {
    if bound(core, d).await.is_none() {
        return;
    }
    // Контекста нет — отсев к кандидату не применяется (проверки до расчёта, внешний исполнитель).
    let Checked {
        sieve: was,
        cx: Some(cx),
    } = Box::pin(check(core, d)).await
    else {
        return;
    };
    let now = Box::pin(without_empty(verdict(core, d, &cx))).await;
    let names = tally(&was, &now, accepted);
    names.iter().for_each(|n| rec::bump_plain(n));
    if let Sieve::Cut { reason, data } = now
        && names.contains(&"empty_cut_accepted")
    {
        let text = format!(
            "{} {} → {}: расчёт кандидата принял, а отсев без пустых пулов V3 сразу после ответа отсёк бы: {reason}. \
             Решение прежнее; данные могли смениться, в том числе от своей сделки — строгая сверка идёт на снимке \
             (size_bound: live_checked, violation)",
            d.asset.ticker, d.buy_on.0, d.sell_on.0
        );
        let deps = &core.inner.deps;
        let v = Some(d.buy_on.0.as_str());
        deps.log(Level::Info, "core.sieve_audit", v, text, Some(data))
            .await;
    }
}

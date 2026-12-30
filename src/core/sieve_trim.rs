//! Файл: core/sieve_trim.rs
//! Что делает: решение 632 — отсев по границе (sieve.rs) с верхом курса DEX без пустых пулов V3 (venues/bsc_dex/quote/
//! bound_empty.rs: доказанно ничего не отдают). Прежний отсев их считает: пустой пул с ценой у края диапазона делает верх
//! слабым или недействующим, и такие кандидаты идут в расчёт. Отсечь их раньше значит посчитать меньше кандидатов,
//! поэтому включение проверяется записью:
//! - size.bound_mode не задана — этот файл не работает, отсев прежний;
//! - record — после ответа, своей задачей (count), только у доли sieve.audit_share посчитанных кандидатов (свой
//!   накопитель; не задана — не считает, счётчик empty_unset): счётчики сводки dex.quote_count, поле size_bound:
//!   empty_checked — проверено кандидатов; empty_seen — из них тех, у кого исключение меняет верх; empty_cut — скольких
//!   из них отсёк бы отсев без пустых пулов; empty_cut_accepted — скольких из отсечённых расчёт принял (и запись core.sieve_audit). Данные — на миг после ответа: их могла сдвинуть и своя
//!   сделка. Строгая сверка прибыльных — на снимке: size_live.rs берёт тот же верх без пустых пулов (счётчик live_empty на
//!   пару «тип · вид пула»), отсёк бы проходящий объём — violation, и search для этих видов пулов не действует до перезапуска;
//! - search — отсекает (cut), но только с допуском: sieve.audit_share > 0, тесных сверок достаточно, живой отсев сверен
//!   именно с исключёнными пулами (live_empty > 0), нарушений нет (size_ready.rs lack_empty), направление не исключено.
//!   Иначе — как record. Счётчик empty_applied поднимает только настоящий отсев кандидата (sieve_gate.rs applied), не
//!   пересчёты границы.
//!
//! Кто вызывает: core/sieve.rs (cut), core/sieve_gate.rs (applied), core/size_seed.rs (count), core/size_live.rs (bound),
//! core/size_live.rs (checked), тесты (allowed, applied, changed, checked, tally).
//! От чего зависит: core/{sieve, sieve_audit, sieve_side, size_live, size_mode, size_ready, size_bound_rec}.rs, gateway/rate_bound.rs.
//! Настройки: size.bound_mode, size.bound_min_tight, sieve.audit_share (через size_mode.rs).

use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;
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

/// Признак в данных отсева: верх посчитан без пустых пулов.
const MARK: &str = "empty_pools";

/// Классы отказа верха, которые даёт пул набора (quote/bound_graph.rs rho_raw). Пустой пул у края диапазона даёт оба
/// первых: цена у верхнего края не помещается в число — overflow, у нижнего округляется до нуля — pool_kind.
const BY_POOLS: [&str; 3] = ["overflow", "pool_kind", "mid_pool"];

/// Накопитель доли проверок записи (свой: контроль отсева sieve_audit.rs не сдвигается).
static ACC: LazyLock<Mutex<Decimal>> = LazyLock::new(|| Mutex::new(Decimal::ZERO));

/// Верх стороны DEX без пустых пулов и тип направления. None — стороны DEX нет, верх не строится или исключение его не
/// меняет. Ошибок нет.
pub(super) async fn bound(core: &Core, d: &Direction) -> Option<(&'static str, DexBound)> {
    let (sell, v) = super::size_live::dex_of(core, d)?;
    let s = if sell { Side::Sell } else { Side::Buy };
    // Сторона DEX: её пара — к валюте сети, K не нужен.
    let was = side(core, d, &v, s, None).await;
    let Ok(Got::Dex(now)) = without_empty(side(core, d, &v, s, None)).await else {
        return None;
    };
    let was = match &was {
        Ok(Got::Dex(b)) => Ok(b),
        Ok(Got::Book(..)) => return None,
        Err((class, _)) => Err(*class),
    };
    changed(was, &now).then_some((rec::way(Some(sell)), now))
}

/// Что делает: изменило ли исключение пустых пулов сам верх — курс или газ. Число пулов не сравнивается: пулов стало
/// меньше почти всегда, а верх часто тот же. Принимает: прежний верх или класс причины, почему его нет; верх без пустых
/// пулов. Ошибок нет.
pub fn changed(was: Result<&DexBound, &str>, now: &DexBound) -> bool {
    match was {
        Ok(b) => b.rho != now.rho || b.gas != now.gas,
        // Отказ из-за самого набора пулов, а без пустых верх есть; прочие причины от пустых пулов не зависят.
        Err(class) => BY_POOLS.contains(&class),
    }
}

/// Что делает: счётчик live_empty — живой отсев сверен с верхом, который изменило исключение. Принимает: ключи «тип · вид
/// пула», верх без пустых пулов (None — исключение его не меняет), верх, с которым шла сверка. Ошибок нет.
pub fn checked(keys: &[String], trimmed: Option<&DexBound>, live: Option<&DexBound>) {
    // Тот же ли верх сверен: рынок мог сдвинуться между замерами.
    if let (Some(t), Some(l)) = (trimmed, live)
        && !changed(Ok(l), t)
    {
        keys.iter().for_each(|k| rec::add(k, rec::LIVE_EMPTY, 1));
    }
}

/// Что делает: можно ли отсекать по верху без пустых пулов (см. шапку). Принимает: настройки, направление, его тип, виды
/// пулов набора. Ошибок нет.
pub fn allowed(s: &Store, d: &Direction, way: &str, kinds: &[&'static str]) -> bool {
    super::size_mode::sieve_on(s)
        && !rec::excluded(d)
        && super::size_mode::rule(s)
            .is_some_and(|r| super::size_ready::lack_empty(&r, way, kinds).is_none())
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
    // Признак — только в данных: текст причины прежний, вид причины и строка журнала не меняются.
    data[MARK] = json!("исключены");
    Some(Sieve::Cut { reason, data })
}

/// Что делает: счётчики кандидата, отсечённого на самом деле: empty_applied — без пустых пулов, sieve_more — усиленным
/// отсевом. Пересчёты границы (count, sieve_audit.rs) их не поднимают. Принимает: итог отсева. Ошибок нет.
pub fn applied(s: &Sieve) {
    let Sieve::Cut { data, .. } = s else { return };
    if data.get(MARK).is_some() {
        rec::bump_plain("empty_applied");
    }
    if data.get("more").is_some() {
        super::sieve_log::bump("sieve_more");
    }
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
    // Доля — первой: у остальных ни одной новой операции.
    let Some(share) = super::sieve_audit::share(core) else {
        return rec::bump_plain("empty_unset: sieve.audit_share");
    };
    if !super::sieve_audit::turn(&ACC, share) {
        return;
    }
    rec::bump_plain("empty_checked");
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

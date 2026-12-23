//! Файл: core/size_bound_rec.rs
//! Что делает: решение 602 (решение 347, Р5 критики) — счётчики верха прибыли в сводке dex.quote_count (поле
//! size_bound) и нарушения. Ключ — «тип направления · вид пула · имя»; имена:
//! - checked — КАНДИДАТОВ, у которых хоть одна точка сверена с верхом на том же снимке (не точек: точки одного
//!   кандидата зависимы); violation — из них с расчётом выше верха;
//! - closed_free — закрыты без расчётов сверх прежнего объёма; open — не закрыты; extra_evals — расчётов добора;
//! - gain — на снимке нашёлся объём прибыльнее прежнего больше чем на g (ещё строка журнала core.size_gain);
//! - early_unproven — ранний выход 337, а отсутствие проходящего не доказано.
//!
//! Без ключа направления: na_<класс>, skip_busy, skip_excluded, sieve_more (усиленный отсев отсёк бы), rescue_*.
//! Нарушение — Error core.sieve_violation и Telegram тем же кодом; направление исключается до перезапуска. Курс газовой
//! монеты упал между верхом и расчётом — не нарушение (skip_rate): расчёт берёт курс живым.
//! Кто вызывает: core/size_topup.rs, core/quote_count_log.rs (snapshot), core/sieve_more.rs (excluded).
//! От чего зависит: core/{size_market, size_cover, size_upper, gas_low, daily_venue}.rs.
//! Настройки: нет.

use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::Direction;
use crate::storage::journal::Level;

use super::dirctx::DirCtx;
use super::engine::{Core, lk};
use super::size_cover::{Broken, Cover};
use super::size_market::Built;
use super::size_upper::Upper;

static COUNTS: LazyLock<Mutex<BTreeMap<String, u64>>> = LazyLock::new(Default::default);
static OUT: LazyLock<Mutex<HashSet<Direction>>> = LazyLock::new(Default::default);

fn bump(key: String, n: u64) {
    *lk(&COUNTS).entry(key).or_default() += n;
}

/// Счётчик ключа направления («тип · вид пула») на n. Ошибок нет.
pub fn add(key: &str, name: &str, n: u64) {
    bump(format!("{key} {name}"), n);
}

/// +1 к счётчику без ключа направления. Ошибок нет.
pub fn bump_plain(key: &str) {
    bump(key.to_string(), 1);
}

/// Счётчики с запуска. Ошибок нет.
pub fn snapshot() -> BTreeMap<String, u64> {
    lk(&COUNTS).clone()
}

/// Направление исключено: на нём верх уже ошибся (до перезапуска). Ошибок нет.
pub fn excluded(d: &Direction) -> bool {
    lk(&OUT).contains(d)
}

/// Усиленный отсев отсёк бы кандидата (счётчик sieve_more). Принимает: верх без касательных, пороги. Ошибок нет.
pub fn sieve_more(up: &Upper, min: (Decimal, Decimal)) {
    let top = up
        .q_hi()
        .and_then(|q| up.max(Decimal::ZERO, q, Some(min.1)));
    if top.is_some_and(|t| t.fails(min.0)) {
        bump_plain("sieve_more");
    }
}

/// Ключи кандидата: тип направления и каждый вид пула. Ошибок нет.
fn keys(b: &Built) -> Vec<String> {
    let way = match b.dex.as_ref().map(|x| x.0) {
        Some(true) => "cex_dex",
        Some(false) => "dex_cex",
        None => "cex_cex",
    };
    b.kinds.iter().map(|k| format!("{way} {k}")).collect()
}

/// Что делает: счётчики фоновой сверки. Принимает: ядро, контекст, снимок и верх, итог закрытия, (g, ранний выход 337).
/// Ошибок нет.
pub async fn note(core: &Core, cx: &DirCtx, b: &Built, c: &Cover, (gap, early): (Decimal, bool)) {
    // Прежний объём — первый расчёт; остальные — добор.
    let more = c.evals.saturating_sub(1);
    let gain = c
        .star
        .map(|s| s.1)
        .zip(c.first)
        .map(|(s, f)| s - f)
        .filter(|g| *g > gap);
    let open = c.stop.is_some();
    for k in keys(b) {
        let add = |on: bool, name: &str, n: u64| {
            if on {
                bump(format!("{k} {name}"), n);
            }
        };
        add(c.checked > 0, "checked", 1);
        add(!open && more == 0, "closed_free", 1);
        add(open, "open", 1);
        add(more > 0, "extra_evals", u64::from(more));
        add(gain.is_some(), "gain", 1);
        add(early && (open || c.star.is_some()), "early_unproven", 1);
    }
    if let Some(g) = gain {
        let d = &cx.dir;
        let text = format!(
            "{} {} → {}: на снимке после ответа есть объём прибыльнее найденного на {} — подбор недобрал",
            d.asset.ticker,
            d.buy_on.0,
            d.sell_on.0,
            g.round_dp(4)
        );
        let data = json!({ "gain": g, "evals": c.evals, "left": c.left });
        core.inner
            .deps
            .log(
                Level::Info,
                "core.size_gain",
                Some(&d.buy_on.0),
                text,
                Some(data),
            )
            .await;
    }
}

/// Что делает: расчёт выше верха на том же снимке (см. шапку). Принимает: ядро, контекст, снимок, нарушение. Ошибок нет.
pub fn broken(core: &Core, cx: &DirCtx, b: &Built, x: Broken) {
    let now = b
        .dex
        .as_ref()
        .map(|(_, v)| super::gas_low::price(core, cx, v));
    if now.is_some_and(|p| p < b.gas_price) {
        return bump_plain("skip_rate");
    }
    let what = format!(
        "на одном снимке прибыль {} на объёме {} выше верха {}",
        x.profit.round_dp(6),
        x.q.normalize(),
        x.upper.round_dp(6)
    );
    let data = json!({ "q": x.q, "profit": x.profit, "upper": x.upper, "kinds": b.kinds, "snapshot": b.frozen.describe() });
    violation(core, &cx.dir, &keys(b), &what, data);
}

/// Что делает: нарушение доказательства — счётчики, исключение направления, Error и Telegram. Принимает: ядро,
/// направление, ключи счётчиков, что случилось, данные. Ошибок нет.
pub fn violation(core: &Core, d: &Direction, keys: &[String], what: &str, data: serde_json::Value) {
    for k in keys {
        add(k, "violation", 1);
    }
    lk(&OUT).insert(d.clone());
    let text = format!(
        "{} {} → {}: НАРУШЕНИЕ ДОКАЗАТЕЛЬСТВА (подбор объёма) — {what}; направление исключено из верха прибыли до \
         перезапуска",
        d.asset.ticker, d.buy_on.0, d.sell_on.0
    );
    // Запись и уведомление — своей задачей: добор до ответа их не ждёт.
    let (deps, venue) = (core.inner.deps.clone(), d.buy_on.0.clone());
    tokio::spawn(async move {
        let v = Some(venue.as_str());
        deps.log(
            Level::Error,
            "core.sieve_violation",
            v,
            text.clone(),
            Some(data),
        )
        .await;
        deps.notify("core.sieve_violation", v, &text).await;
    });
}

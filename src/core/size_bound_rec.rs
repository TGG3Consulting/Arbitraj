//! Файл: core/size_bound_rec.rs
//! Что делает: решение 602 (решение 347, Р5 критики) — счётчики верха прибыли в сводке dex.quote_count (поле
//! size_bound) и нарушения. Ключ — «тип направления · вид пула · имя»; сами счётчики кандидата — size_bound_note.rs.
//! Без ключа направления: na_<класс> (na_unset — имена незаданных настроек), skip_busy, skip_excluded, sieve_more
//! (усиленный отсев отсёк бы), live_moved / live_na (живой отсев, size_live.rs; live_checked, live_empty — с ключом), rescue_*, cycle_*.
//! Нарушение (violation) — расчёт выше верха или живой отсев отсёк бы прошедшего: Error core.sieve_violation и Telegram
//! тем же кодом; направление исключается до перезапуска, а search для этих видов пулов не действует (size_ready.rs).
//! Курс газовой монеты упал между верхом и расчётом — не нарушение (skip_rate): расчёт берёт курс живым.
//! Кто вызывает: core/{size_check, size_topup, size_bound_note, size_ready, size_live, sieve_more, cycle_topup}.rs.
//! От чего зависит: core/{size_market, size_cover, size_upper, gas_low}.rs.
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

/// Счётчик ключа: живой отсев сверен с верхом, который изменило исключение пустых пулов (решение 632).
pub const LIVE_EMPTY: &str = "live_empty";

/// Типы направления — первое слово ключа.
pub const WAYS: [&str; 4] = ["cex_dex", "dex_cex", "cex_cex", "cycle"];

/// Тип направления по стороне DEX (true — продажа). Ошибок нет.
pub fn way(dex: Option<bool>) -> &'static str {
    match dex {
        Some(true) => WAYS[0],
        Some(false) => WAYS[1],
        None => WAYS[2],
    }
}

/// Ключи кандидата: тип направления и каждый данный вид пула. Ошибок нет.
pub(super) fn keys(b: &Built, kinds: &[&'static str]) -> Vec<String> {
    let way = way(b.dex.as_ref().map(|x| x.0));
    kinds.iter().map(|k| format!("{way} {k}")).collect()
}

/// Что делает: живой усиленный отсев отсёк бы объём, который на том же рынке прошёл пороги (size_live.rs) — нарушение.
/// Принимает: ядро, контекст, снимок, итог сверки, чем отсёк бы. Ошибок нет.
pub(super) fn wrong_cut(core: &Core, cx: &DirCtx, b: &Built, c: &Cover, why: &str) {
    let p = c.star.map(|s| s.1);
    let what = format!(
        "усиленный отсев отсёк бы кандидата с прибылью {} на снимке: {why}",
        p.unwrap_or_default().round_dp(6)
    );
    let data =
        json!({ "profit": p, "why": why, "kinds": b.kinds, "snapshot": b.frozen.describe() });
    violation(core, &cx.dir, &keys(b, &b.kinds), &what, data);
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
    violation(core, &cx.dir, &keys(b, &b.kinds), &what, data);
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

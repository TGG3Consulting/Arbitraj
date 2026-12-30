//! Файл: core/evaluate_order.rs
//! Что делает: решение 582 (часть D) — порядок и итог направлений прохода монеты под сроком (вынос из evaluate.rs:
//! sample — замеры σ, pool_first — решение 322). Срок прохода — started + profit.calc_timeout_ms (не задан — без срока,
//! как раньше). Итог направления (Н23) — свой тип прохода, а не причина «нет цены»: Ready (цены или причина — дальше
//! сигнал как раньше) или Deferred (срок): сигнал, Track, эпизод, таймер дозревания, очередь кандидатов, строка экрана —
//! не трогаются (И6). Отложено: «не начато» (срок вышел до начала — Н6, или котировка DEX «поздно»), «срезано»
//! (котировка DEX отвязана по сроку, signal_deadline.rs), «котировка жива» (прежняя отвязанная ещё идёт — новая не
//! начинается, Б7-2).
//! Отложенные запоминаются по (ядро, монета) в статике этого файла (пишет только задача монеты — одна на монету,
//! tick_plan.rs; читает и чистит её следующий проход) в порядке «не начатые», затем «срезанные» (Б7-1: срезанное — в
//! конец). Порядок следующего прохода (Н18, решение 322 не меняется): направления площадки события пула (внутри —
//! сначала отложенные), затем прочие отложенные, затем остальные; без отложенных — побайтно прежний pool_first.
//! Решение по направлению зависит только от его цен и Track (signal.rs) — порядок меняет «когда», не «что». Граница:
//! направление всегда дольше срока — проход 1 его режет, проход 2 считает остальные первыми, его пропускает (жива).
//! Решение 770: пары одной монеты и тех же двух площадок меняются местами между собой (pairs): раньше та, у которой спред прошлого
//! прохода больше; у кого-то его нет — основная; пара без денег в своей валюте (free_cash.rs short) — после пары с деньгами. Отложенные и прочие направления места не меняют; пара одна — менять нечего.
//! Кто вызывает: core/evaluate.rs, core/signal_timeout_log.rs (Pass, store), tests/core_signal_deadline_582.rs.
//! От чего зависит: core/{engine, prices, signal_deadline, vol}.rs, core/types, settings.
//! Настройки: profit.calc_timeout_ms (срок прохода), profit.sigma_window_min (через evaluate::window_min).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Utc;
use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::core::types::{Asset, Cash, Direction, Side, VenueId};
use crate::settings::read::At;

use super::engine::{Core, lk, rd};
use super::no_price::NoPriceReason;
use super::pass_quote::Round;
use super::signal::Prices;
use super::signal_deadline::{self, Cut};

/// Почему направление отложено: срок вышел до начала (или котировка DEX «поздно»); котировка DEX отвязана по сроку;
/// прежняя отвязанная котировка направления ещё жива — новая не начиналась.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    NotStarted,
    Cut,
    Alive,
}

/// Итог шага направления (Н23): готово (итог работы) или отложено.
pub enum Step<T> {
    Ready(T),
    Deferred(Why),
}

/// Отложенные направления монеты по порядку следующего прохода.
pub type Left = Vec<(Direction, Why)>;

/// Отложенные: (ядро, монета) → список (пишет только задача монеты).
type Stored = HashMap<(usize, Asset), Left>;

static LEFT: LazyLock<Mutex<Stored>> = LazyLock::new(Default::default);

/// Замок отложенных (отравленный — как есть). Ошибок нет.
fn left() -> MutexGuard<'static, Stored> {
    LEFT.lock().unwrap_or_else(|p| p.into_inner())
}

/// Срок прохода T = profit.calc_timeout_ms (не задан или 0 — None, без срока). Ошибок нет.
pub fn limit(core: &Core) -> Option<Duration> {
    core.inner
        .deps
        .settings
        .integer("profit.calc_timeout_ms", At::default())
        .ok()
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
}

/// Шаг направления под сроком: срок вышел — «не начато»; отвязанная котировка направления жива — «жива»; иначе работа
/// под сроком (signal_deadline::scope) и её итог или отложено по тому, что стало с котировкой DEX. Принимает: ключ
/// ядра, направление, срок (None — работа как есть), работу. Ошибок нет.
pub async fn step<F: Future>(owner: usize, dir: &Direction, deadline: Option<Instant>, work: F) -> Step<F::Output> {
    if let Some(d) = deadline {
        if Instant::now() >= d {
            return Step::Deferred(Why::NotStarted);
        }
        if signal_deadline::alive(owner, dir) {
            return Step::Deferred(Why::Alive);
        }
    }
    match signal_deadline::scope(deadline, work).await {
        (out, Cut::Clean) => Step::Ready(out),
        (_, Cut::Late) => Step::Deferred(Why::NotStarted),
        (_, Cut::Detached) => Step::Deferred(Why::Cut),
    }
}

/// Цены направления на тике под сроком прохода (prices.rs for_books). Принимает: ядро, направление, опорные стаканы,
/// курсы и котировки DEX прохода (решение 770; пусто — валюта одна), срок. Возвращает: итог шага. Ошибок нет.
pub(super) async fn prices(
    core: &Core,
    dir: &Direction,
    books: &[(VenueId, Decimal)],
    round: Round<'_>,
    deadline: Option<Instant>,
) -> Step<Result<Prices, NoPriceReason>> {
    let owner = signal_deadline::owner(core);
    step(owner, dir, deadline, super::prices::for_books(core, dir, books, round)).await
}

/// Порядок прохода (Н18): площадки события пула (сначала отложенные), прочие отложенные, остальные. Отложенные, которых
/// больше нет среди направлений монеты (`all`), выбрасываются. Принимает: отложенные прошлым проходом, все направления
/// монеты, направления этого прохода, площадки события пула. Возвращает: порядок. Ошибок нет.
pub fn merge(left: Left, all: &[Direction], mut dirs: Vec<Direction>, first: &HashSet<VenueId>) -> Vec<Direction> {
    pool_first(&mut dirs, first);
    let late: Vec<Direction> = left.into_iter().map(|(d, _)| d).filter(|d| all.contains(d)).collect();
    if late.is_empty() {
        return dirs;
    }
    let hot = |d: &Direction| first.contains(&d.buy_on) || first.contains(&d.sell_on);
    let mut out: Vec<Direction> = late.iter().filter(|d| hot(d)).cloned().collect();
    out.extend(dirs.iter().filter(|d| hot(d) && !late.contains(d)).cloned());
    out.extend(late.iter().filter(|d| !hot(d)).cloned());
    out.extend(dirs.into_iter().filter(|d| !hot(d) && !late.contains(d)));
    out
}

/// Порядок прохода монеты: берёт (и стирает) её отложенные, сливает (merge) и ставит пары по прошлому спреду (pairs). Звать без замков
/// справочника и рынка. Ошибок нет.
pub(super) fn order(
    core: &Core,
    asset: &Asset,
    all: &[Direction],
    dirs: Vec<Direction>,
    first: &HashSet<VenueId>,
) -> Vec<Direction> {
    let stored = take(signal_deadline::owner(core), asset);
    // Решение 770: у всех направлений основная валюта — пар одной монеты на тех же площадках не бывает.
    if dirs.iter().all(|d| d.buy_cash.is_base() && d.sell_cash.is_base()) {
        return merge(stored, all, dirs, first);
    }
    let late: Vec<Direction> = stored.iter().map(|(d, _)| d.clone()).collect();
    let dirs = merge(stored, all, dirs, first);
    // До замка строк экрана: short берёт свои. Один раз на биржу и валюту (критик П5.1, М5).
    let mut poor: HashMap<(VenueId, Cash), bool> = HashMap::new();
    for d in &dirs {
        poor.entry((d.buy_on.clone(), d.buy_cash.clone())).or_insert_with(|| super::free_cash::short(core, d));
    }
    let seen = rd(&core.inner.spreads);
    pairs(dirs, &late, |d| seen.get(d).and_then(|v| v.spread_pct), |d| poor.get(&(d.buy_on.clone(), d.buy_cash.clone())) == Some(&true))
}

/// Решение 770 (5.2 проекта): направления одной монеты на тех же двух площадках — сначала те, у кого есть деньги (критик П3.3, О1); среди равных —
/// по спреду прошлого прохода, больший раньше; хоть у одного его нет — раньше основная валюта. Места меняют только они между собой. Принимает: порядок, отложенные (стоят на месте), прошлый спред, нет ли денег.
/// Ошибок нет.
pub fn pairs(
    mut dirs: Vec<Direction>,
    late: &[Direction],
    spread: impl Fn(&Direction) -> Option<Decimal>,
    poor: impl Fn(&Direction) -> bool,
) -> Vec<Direction> {
    let mut done = vec![false; dirs.len()];
    for i in 0..dirs.len() {
        if done[i] || late.contains(&dirs[i]) {
            continue;
        }
        let same = |d: &Direction| d.buy_on == dirs[i].buy_on && d.sell_on == dirs[i].sell_on && !late.contains(d);
        let seats: Vec<usize> = (i..dirs.len()).filter(|j| same(&dirs[*j])).collect();
        let mut group: Vec<(Direction, Option<Decimal>)> = seats.iter().map(|j| (dirs[*j].clone(), spread(&dirs[*j]))).collect();
        if group.iter().all(|(_, s)| s.is_some()) {
            group.sort_by_key(|(_, s)| std::cmp::Reverse(*s));
        } else {
            group.sort_by_key(|(d, _)| !(d.buy_cash.is_base() && d.sell_cash.is_base()));
        }
        group.sort_by_key(|(d, _)| poor(d));
        for (j, (d, _)) in seats.into_iter().zip(group) {
            dirs[j] = d;
            done[j] = true;
        }
    }
    dirs
}

/// Взять и стереть отложенные монеты. Принимает: ключ ядра, монету. Ошибок нет.
pub fn take(owner: usize, asset: &Asset) -> Left {
    left().remove(&(owner, asset.clone())).unwrap_or_default()
}

/// Запомнить отложенные монеты (пусто — запись стирается). Принимает: ключ ядра, монету, список. Ошибок нет.
pub fn store(owner: usize, asset: &Asset, list: Left) {
    let mut m = left();
    if list.is_empty() {
        m.remove(&(owner, asset.clone()));
    } else {
        m.insert((owner, asset.clone()), list);
    }
}

/// Итог прохода: посчитанные направления и отложенные («не начатые», «срезанные / жива») по порядку прохода.
#[derive(Debug, Default)]
pub struct Pass {
    pub ready: Vec<Direction>,
    pub not_started: Vec<Direction>,
    pub cut: Vec<Direction>,
}

impl Pass {
    /// Отметить посчитанное (цены или причина «нет цены»). Ошибок нет.
    pub fn ready(&mut self, dir: &Direction) {
        self.ready.push(dir.clone());
    }

    /// Отметить отложенное. Ошибок нет.
    pub fn defer(&mut self, dir: &Direction, why: Why) {
        match why {
            Why::NotStarted => self.not_started.push(dir.clone()),
            Why::Cut | Why::Alive => self.cut.push(dir.clone()),
        }
    }

    /// Список для следующего прохода: «не начатые», затем «срезанные» (Б7-1). Ошибок нет.
    pub fn into_left(self) -> Left {
        let ns = self.not_started.into_iter().map(|d| (d, Why::NotStarted));
        ns.chain(self.cut.into_iter().map(|d| (d, Why::Cut))).collect()
    }
}

/// Решение 322: направления с площадкой события пула — первыми; сортировка устойчивая (остальные в прежнем порядке);
/// first пуст — порядок прежний. Принимает: направления, площадки события пула. Ошибок нет.
pub fn pool_first(dirs: &mut [Direction], first: &HashSet<VenueId>) {
    if !first.is_empty() {
        dirs.sort_by_key(|d| !(first.contains(&d.buy_on) || first.contains(&d.sell_on)));
    }
}

/// Замеры цен сигнала для σ (vol.rs) — единственная запись рядов σ направления: покупка на A и продажа на B — отдельные
/// ряды, у каждого направления свои (решение 118: ключ — со площадкой-напарником). Продажа — в единицах B
/// (Prices.venue_sale), иначе Prices.sell. У денежного круга (найдено в живом боте 28.11.2026) цены сигнала считаются
/// без σ (settlement_model::signal), поэтому ряд копится с первого тика. Принимает: ядро, направление, цены, время.
/// Решение 770: в ряд идёт цена пары (Prices.own), а не переведённая: доля изменения та же, а смена K — не движение цены. Ошибок нет.
pub(super) fn sample(core: &Core, dir: &Direction, p: &Prices, now: chrono::DateTime<Utc>) {
    let w = super::evaluate::window_min(core);
    let (a, b) = (&dir.buy_on, &dir.sell_on);
    let mut vol = lk(&core.inner.vol);
    let given = || (p.buy, p.venue_sale.as_ref().map_or(p.sell, |s| s.price));
    let (buy_price, sell_price) = p.own.unwrap_or_else(given);
    vol.sample(a, &dir.asset, &dir.buy_cash, Side::Buy, b, buy_price, now, w);
    vol.sample(b, &dir.asset, &dir.sell_cash, Side::Sell, a, sell_price, now, w);
}

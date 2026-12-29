//! Файл: core/cash_rate_job.rs
//! Что делает: решение 770 (С11, К32, К33) — получает K валют биржи фоном, по задаче на биржу:
//! - запуск: последнее сохранённое значение из учёта (вид quote_k, id — биржа) — сразу, до первого расчёта;
//! - первый годный кадр пары обмена — новый K; дальше — раз в venue.quote_k_refresh_s (по умолчанию 3 часа). Источник — стакан в памяти ядра,
//!   середина лучших цен; пара перевёрнута (USDT/USDC у Poloniex) — единица, делённая на середину. REST не зовётся;
//! - стакана нет или он старше venue.book_stale_ms без подтверждения тихой пары — действует прежний K, в журнале core.quote_k причина, одна
//!   запись на причину; повтор — по следующему кадру или пересборке справочника, а не по таймеру;
//! - галочка «Ручной коэффициент» — числа человека, автоматика стоит; сняли — сразу стакан, до него — последнее автоматическое значение.
//!
//! Списка валют у биржи нет — задача ждёт его: ни чтений, ни записей. CoinEx держит одну валюту — задачи нет. Предела расхождения нет (С11).
//! Нет пары обмена или числа человека — уведомление quotes.k_missing, одно на биржу и валюту за случай.
//! Кто вызывает: core/engine.rs (start). От чего зависит: cash_rate.rs, quotes.rs (known), ask.rs (own_book), market_read.rs, persist.rs,
//! settings/venue_quotes.rs.
//! Настройки: venue.quote_list, venue.quote_k_manual, venue.quote_k, venue.quote_k_refresh_s, venue.quote_asset, venue.book_stale_ms,
//! venue.enabled [биржа]; dex.net_currency — через quotes.rs.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::Utc;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio::time::Instant;

use crate::core::types::{Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::live::Change;
use crate::settings::read::At;
use crate::settings::{net_currency, venue_quotes};
use crate::storage::journal::Level;

use super::cash_rate::Rate;
use super::engine::{Core, lk, rd};

/// Вид записи в учёте ядра и в журнале.
const KIND: &str = "quote_k";
const LOG: &str = "core.quote_k";
/// Настройки, после которых K считается заново.
const NAMES: [&str; 8] = [
    venue_quotes::LIST,
    venue_quotes::KEY,
    venue_quotes::K,
    venue_quotes::K_MANUAL,
    venue_quotes::K_REFRESH,
    net_currency::KEY,
    "venue.enabled",
    "venue.book_stale_ms",
];

/// Автоматические K биржи в учёте ядра.
#[derive(Serialize, Deserialize)]
struct Saved {
    venue: VenueId,
    rates: HashMap<String, Rate>,
}

/// Почему K не взять.
enum No {
    /// Подписки с этой парой ещё не было — ждём молча.
    Early,
    /// Стакан пока не годится.
    Book(String),
    /// Пары обмена у биржи нет: без человека K не будет.
    Pair(String),
}

/// Чего ждёт задача.
#[derive(Default)]
struct Next {
    at: Option<Instant>,
    frame: bool,
}

/// Задача K одной биржи.
struct Job {
    core: Core,
    venue: VenueId,
    /// Последние автоматические значения.
    auto: HashMap<String, Rate>,
    /// Когда валюта обновлена в этом запуске; нет — обновить при первой возможности.
    got: HashMap<String, Instant>,
    /// Причина, о которой уже сказано.
    told: HashMap<String, String>,
    /// Валюты, о которых ушло уведомление «нет K».
    missing: HashSet<String>,
}

/// Поднимает сохранённые K и запускает задачи бирж. Сохранённые действуют к возврату функции. Ошибка базы — в журнал.
pub async fn start(core: &Core) {
    let mut saved: HashMap<VenueId, HashMap<String, Rate>> = match super::persist::load::<Saved>(&core.inner.deps.db, KIND).await {
        Ok(all) => all.into_iter().map(|s| (s.venue, s.rates)).collect(),
        Err(e) => {
            core.inner.deps.log(Level::Error, LOG, None, format!("Сохранённые коэффициенты валют не загружены: {e}"), None).await;
            HashMap::new()
        }
    };
    let kinds = rd(&core.inner.kinds).clone();
    for (venue, _) in kinds.into_iter().filter(|(v, k)| *k == VenueKind::Cex && !crate::gateway::pair_cash::one_cash(&v.0)) {
        let auto = saved.remove(&venue).unwrap_or_default();
        let job = Job { core: core.clone(), venue, auto, got: HashMap::new(), told: HashMap::new(), missing: HashSet::new() };
        job.publish(&job.currencies());
        tokio::spawn(job.run());
    }
}

impl Job {
    /// Работает, пока жива рассылка настроек. Ошибок нет.
    async fn run(mut self) {
        let wake = self.core.inner.cash_rates.waker(&self.venue);
        let mut changes = self.core.inner.deps.settings.subscribe();
        loop {
            // Ожидание толчка — до чтения стакана: кадр между чтением и ожиданием не теряется.
            let woken = wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            let next = self.step().await;
            let later = async {
                match next.at {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = &mut woken, if next.frame => {}
                _ = later => {}
                alive = changed(&mut changes, &self.venue) => if !alive { return },
            }
        }
    }

    fn at(&self) -> At<'_> {
        At { venue: Some(&self.venue.0), coin: None }
    }

    /// Валюты биржи, которым нужен K: её деньги, кроме USDT. Списка нет — пусто. Ошибок нет.
    fn currencies(&self) -> Vec<String> {
        if !venue_quotes::is_set(&self.core.inner.deps.settings, &self.venue.0) {
            return vec![];
        }
        super::quotes::known(&self.core, &self.venue).into_iter().filter(|t| t != venue_quotes::K_MEASURE).collect()
    }

    /// Действующие K — в память: числа человека или автоматические. Ошибок нет.
    fn publish(&self, all: &[String]) {
        let s = &self.core.inner.deps.settings;
        let old = self.core.inner.cash_rates.all();
        let old = old.get(&self.venue);
        let hand = |cur: &String| {
            let k = venue_quotes::k_of(s, &self.venue.0, cur)?;
            let had = old.and_then(|m| m.get(cur));
            // То же число — прежняя запись: время ввода не сдвигается.
            Some(had.filter(|r| r.manual && r.k == k).cloned().unwrap_or_else(|| Rate { k, manual: true, at: Utc::now(), from: "вручную".into(), was: had.map(|r| r.k) }))
        };
        // Списка валют нет и не было — память не трогается.
        if all.is_empty() && old.is_none() {
            return;
        }
        let manual = venue_quotes::manual(s, &self.venue.0);
        let rate = |cur: &String| if manual { hand(cur) } else { self.auto.get(cur).cloned() };
        self.core.inner.cash_rates.put(&self.venue, all.iter().filter_map(|c| Some((c.clone(), rate(c)?))).collect());
    }

    /// Один проход: что пора обновить — обновляет. Возвращает: чего ждать. Ошибок нет.
    async fn step(&mut self) -> Next {
        let all = self.currencies();
        self.publish(&all);
        for cur in self.told.keys().filter(|c| !all.contains(c)) {
            self.core.inner.cash_rates.why(&self.venue, cur, None);
        }
        self.told.retain(|c, _| all.contains(c));
        self.missing.retain(|c| all.contains(c));
        if all.is_empty() || !super::registry_sync::enabled(&self.core, &self.venue) {
            return Next::default();
        }
        if venue_quotes::manual(&self.core.inner.deps.settings, &self.venue.0) {
            // Галочку снимут — стакан нужен сразу.
            self.got.clear();
            for cur in &all {
                if venue_quotes::k_of(&self.core.inner.deps.settings, &self.venue.0, cur).is_some() {
                    self.clear(cur);
                } else {
                    let why = format!("включён ручной коэффициент, а числа для {cur} нет — задайте его или снимите галочку");
                    self.refused(cur, why, true).await;
                }
            }
            return Next::default();
        }
        let period = Duration::from_secs(venue_quotes::refresh_s(&self.core.inner.deps.settings, self.at()));
        let mut next = Next::default();
        for cur in &all {
            let due = self.got.get(cur).map(|t| *t + period);
            if due.is_none_or(|t| t <= Instant::now()) {
                match self.source(cur) {
                    Ok((k, from)) => self.took(&all, cur, k, from).await,
                    Err(no) => {
                        next.frame = true;
                        match no {
                            No::Early => {}
                            No::Book(why) => self.refused(cur, why, false).await,
                            No::Pair(why) => self.refused(cur, why, true).await,
                        }
                        continue;
                    }
                }
            }
            let due = self.got.get(cur).map(|t| *t + period);
            next.at = next.at.into_iter().chain(due).min();
        }
        next
    }

    /// K по стакану пары обмена в памяти ядра. Возвращает: K и откуда он. Ошибки: No.
    fn source(&self, cur: &str) -> Result<(Decimal, String), No> {
        let s = &self.core.inner.deps.settings;
        let usdt = venue_quotes::K_MEASURE;
        let Ok(main) = venue_quotes::base(s, self.at()) else { return Err(No::Early) };
        let sides = [(cur, venue_quotes::label(&main, usdt), usdt), (usdt, venue_quotes::label(&main, cur), cur)];
        let found = {
            let m = crate::market_rd!(self.core.inner.market);
            sides.iter().find(|(t, q, _)| m.pair(&self.venue, t, q).is_some_and(|p| p.online)).map(|(t, q, quote)| {
                let name = format!("{t}/{quote}");
                if let Some(why) = m.no_channel(&self.venue, t, q) {
                    return Err(No::Book(format!("стакана {name} нет: {why}")));
                }
                let Some(book) = super::ask::own_book(&m, &self.venue, t, q) else {
                    return Err(No::Book(format!("стакана {name} ещё нет")));
                };
                let Ok(max) = s.integer("venue.book_stale_ms", self.at()) else {
                    return Err(No::Book("не задана venue.book_stale_ms — годность стакана не проверить".into()));
                };
                let now = Utc::now().timestamp_millis();
                let quiet = m.quiet_until(&self.venue, t, q).is_some_and(|until| until > now);
                if !quiet && now - book.at().timestamp_millis() > max as i64 {
                    return Err(No::Book(format!("стакан {name} старше {max} мс")));
                }
                match (book.best(Side::Sell), book.best(Side::Buy)) {
                    (Some(bid), Some(ask)) if bid.get() > Decimal::ZERO && ask >= bid => Ok(((bid.get() + ask.get()) / Decimal::TWO, name)),
                    _ => Err(No::Book(format!("в стакане {name} нет покупателя или продавца"))),
                }
            })
        };
        match found {
            Some(got) => {
                let (mid, name) = got?;
                let k = if name.starts_with(&format!("{usdt}/")) { Decimal::ONE / mid } else { mid };
                Ok((k, format!("стакан {name}")))
            }
            None => {
                // Пару ещё не подписывали (валюту только что добавили, запуск) — рано говорить, что её нет.
                let asked = |t: &str, q: &crate::core::types::Cash| {
                    lk(&self.core.inner.subs).have(&self.venue).is_some_and(|h| h.iter().any(|p| p.ticker == t && p.cash() == q))
                };
                if sides.iter().any(|(t, q, _)| asked(t, q)) {
                    Err(No::Pair(format!("пары {cur}/{usdt} у биржи нет, задайте K вручную")))
                } else {
                    Err(No::Early)
                }
            }
        }
    }

    /// Новый K: память → учёт фоном → журнал. Ошибок нет.
    async fn took(&mut self, all: &[String], cur: &str, k: Decimal, from: String) {
        let was = self.auto.get(cur).map(|r| r.k);
        let text = match was {
            Some(w) => format!("K {cur} на {}: {} → {}, {from}", self.name(), show(w), show(k)),
            None => format!("K {cur} на {}: {}, {from}", self.name(), show(k)),
        };
        self.auto.insert(cur.to_string(), Rate { k, manual: false, at: Utc::now(), from, was });
        self.got.insert(cur.to_string(), Instant::now());
        self.publish(all);
        self.clear(cur);
        let deps = &self.core.inner.deps;
        super::persist::save_nowait(&deps.db, KIND, &self.venue.0, &Saved { venue: self.venue.clone(), rates: self.auto.clone() });
        deps.log(Level::Info, LOG, Some(&self.venue.0), text, None).await;
    }

    /// K валюты есть: прежняя причина снята, следующий случай — новое уведомление. Ошибок нет.
    fn clear(&mut self, cur: &str) {
        if self.told.remove(cur).is_some() {
            self.core.inner.cash_rates.why(&self.venue, cur, None);
        }
        self.missing.remove(cur);
    }

    /// K не взять: причина — в журнал один раз и на экран; `person` — без человека не решится: ещё и уведомление, если K нет совсем. Ошибок нет.
    async fn refused(&mut self, cur: &str, why: String, person: bool) {
        let have = self.core.inner.cash_rates.all().get(&self.venue).and_then(|m| m.get(cur)).map(|r| r.k);
        let deps = self.core.inner.deps.clone();
        if self.told.get(cur) != Some(&why) {
            let text = match have {
                Some(k) => format!("K {cur} на {} не обновлён: {why}. Действует прежний {}", self.name(), show(k)),
                None => format!("K {cur} на {} нет: {why}. Пары, которым он нужен, не торгуются", self.name()),
            };
            self.core.inner.cash_rates.why(&self.venue, cur, Some(why.clone()));
            self.told.insert(cur.to_string(), why.clone());
            deps.log(if person { Level::Warn } else { Level::Info }, LOG, Some(&self.venue.0), text, None).await;
        }
        if person && have.is_none() && self.missing.insert(cur.to_string()) {
            let text = crate::notify::human::Msg::event("quotes.k_missing")
                .line(format!("{} {cur}: {why}", self.name()))
                .line("Пары, которым он нужен, не торгуются; остальные работают".to_string())
                .render();
            deps.notify("quotes.k_missing", Some(&self.venue.0), &text).await;
        }
    }

    fn name(&self) -> String {
        crate::notify::human::venue(&self.venue.0)
    }
}

/// K для человека: не больше 8 знаков. Ошибок нет.
fn show(k: Decimal) -> Decimal {
    k.round_dp(8).normalize()
}

/// Ждёт изменения настройки, от которой зависит K. Отставание подписчика — тоже повод перечитать. Возвращает: нет — рассылка закрыта. Ошибок нет.
async fn changed(rx: &mut Receiver<Change>, venue: &VenueId) -> bool {
    loop {
        match rx.recv().await {
            Ok(c) if NAMES.contains(&c.name.as_str()) && ours(&c, venue) => return true,
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => return true,
            Err(RecvError::Closed) => return false,
        }
    }
}

/// Касается ли изменение этой биржи: её настройка, общая или валюта сети и включение площадки DEX (деньги биржи — и валюты сетей). Ошибок нет.
fn ours(c: &Change, venue: &VenueId) -> bool {
    use crate::settings::scope::Scope;
    let shared = [net_currency::KEY, "venue.enabled"].contains(&c.name.as_str());
    shared || !matches!(&c.scope, Scope::Venue(v) if *v != venue.0)
}

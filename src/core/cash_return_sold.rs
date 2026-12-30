//! Файл: core/cash_return_sold.rs
//! Что делает: решение 770 (критик П2.2, О1) — в какой валюте получена выручка части возврата:
//! - продажа в валюте списка биржи (Cash::Named) называет её сама;
//! - продажа без подписи — в основной валюте биржи на время сделки: значение venue.quote_asset по истории настроек от начала сделки до
//!   продажи. За это время валюта менялась — ответа нет, решает человек. Время ордера в записи одно — конец исполнения, поэтому
//!   отрезок начинается с начала сделки;
//! - ввод «Продано вручную» — основная валюта от начала сделки до ввода; ни продаж, ни ввода в записи нет — до сейчас;
//! - у сделки общего возврата группы (решение 394) — выручка всех её сделок; валюты разные — ответа нет.
//!
//! У DEX валюта одна (С6) — история не читается.
//! Кто вызывает: cash_return_drift.rs. От чего зависит: settings/history.rs (база), settings/venue_quotes.rs, ledger (память).
//! Настройки: venue.quote_asset — только чтение.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::core::types::{Cash, VenueId};
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::settings::store::Store;
use crate::settings::venue_quotes::{KEY, base, own};

use super::deal::Deal;
use super::engine::{Core, lk};

/// Одно изменение основной валюты биржи: когда, было, стало.
struct Change {
    at: DateTime<Utc>,
    old: Option<String>,
    new: Option<String>,
}

/// Валюта выручки сделки на площадке. Принимает: ядро, сделку, площадку, ID остальных сделок общего возврата (пусто — из записи
/// группы). Ошибки: текст для человека — однозначного ответа нет (валюта менялась, разные валюты, сделки нет, база).
pub(super) async fn currency(core: &Core, d: &Deal, at: &VenueId, with: &[String]) -> Result<String, String> {
    let s = &core.inner.deps.settings;
    let now = own(s, at).or_else(|| base(s, At { venue: Some(&at.0), coin: None }).ok());
    if super::daily_venue::is_dex(core, &at.0) {
        return now.ok_or_else(|| format!("{KEY} у {} не задана", at.0));
    }
    let history = changes(s, at).await?;
    let mut all = named(d, at);
    all.extend(unsigned(d, at, &history, now.as_deref()));
    let shared = d.group.as_ref().and_then(|g| g.sum.as_ref()).map(|x| x.deals.as_slice());
    let others = if with.is_empty() { shared.unwrap_or_default() } else { with };
    for id in others {
        let Some(x) = lk(&core.inner.deals).get(id).cloned() else {
            return Err(format!("сделки {id} из общего возврата нет в учёте"));
        };
        all.extend(named(&x, at));
        all.extend(unsigned(&x, at, &history, now.as_deref()));
    }
    all.sort();
    all.dedup();
    match all.as_slice() {
        [Some(one)] => Ok(one.clone()),
        many => {
            let names: Vec<&str> = many.iter().map(|x| x.as_deref().unwrap_or("не задана")).collect();
            Err(format!("основная валюта биржи ({KEY}) за время сделки менялась или выручка в разных валютах ({})", names.join(", ")))
        }
    }
}

/// Валюты продаж, названные в самих продажах. Ошибок нет.
fn named(d: &Deal, at: &VenueId) -> Vec<Option<String>> {
    let of = |c: &Cash| if let Cash::Named(t) = c { Some(Some(t.to_string())) } else { None };
    d.sells.iter().filter(|r| r.request.venue == *at).filter_map(|r| of(&r.request.cash)).collect()
}

/// Основная валюта биржи на время продаж без подписи и ввода человека: все значения отрезка; None внутри — была не задана. Ошибок нет.
fn unsigned(d: &Deal, at: &VenueId, history: &[Change], now: Option<&str>) -> Vec<Option<String>> {
    let here = || d.sells.iter().filter(|r| r.request.venue == *at);
    let bot = here().filter(|r| r.request.cash.is_base()).map(|r| r.finished_at);
    let human = d.human_sales.iter().filter(|h| h.venue == *at).map(|h| h.at);
    let end = match bot.chain(human).max() {
        Some(t) => t,
        None if here().next().is_some() => return vec![],
        None => Utc::now(),
    };
    let from = d.started_at;
    let mut all = vec![value_at(history, from, now)];
    all.extend(history.iter().filter(|c| c.at > from && c.at <= end).map(|c| c.new.clone()));
    all
}

/// Значение на момент: последнее изменение не позже него; раньше первого — его прежнее значение; изменений нет — нынешнее. Ошибок нет.
fn value_at(history: &[Change], t: DateTime<Utc>, now: Option<&str>) -> Option<String> {
    match (history.iter().find(|c| c.at <= t), history.last()) {
        (Some(c), _) => c.new.clone(),
        (None, Some(first)) => first.old.clone(),
        (None, None) => now.map(str::to_string),
    }
}

/// Изменения основной валюты биржи, новые первыми. Ошибки: база, дата в записи не разобрана — текст.
async fn changes(s: &Store, at: &VenueId) -> Result<Vec<Change>, String> {
    let bad = |e: String| format!("история настройки {KEY} не прочитана ({e})");
    let rows = s.history_in(Some(KEY.into()), Some(Scope::Venue(at.0.clone()).to_key()), u32::MAX).await.map_err(|e| bad(e.to_string()))?;
    let text = |v: &Value| v.as_str().map(str::to_string);
    rows.iter()
        .map(|r| {
            let at = DateTime::parse_from_rfc3339(r["at"].as_str().unwrap_or_default()).map_err(|e| bad(e.to_string()))?;
            Ok(Change { at: at.with_timezone(&Utc), old: text(&r["old"]), new: text(&r["new"]) })
        })
        .collect()
}

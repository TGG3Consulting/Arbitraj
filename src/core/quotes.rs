//! Файл: core/quotes.rs
//! Что делает: решение 770 — деньги биржи для ядра.
//! - Quotes — валюты биржи для справочника монет: за что она торгует и какие тикеры на ней не монеты;
//! - known — валюты, которые ядро считает деньгами этой биржи: её список, основная, валюты сетей бота, USDT (мера K) и валюты
//!   незавершённых сделок и возвратов (критик П3.1, О1: убранная из списка валюта до их конца монетой не становится); без списка и
//!   без них — одна основная, как раньше. is_money — деньги ли тикер;
//! - is_cash — то же для монеты с адресом (возврат в пути): сверяется и адрес;
//! - report_drift — запись в журнал при запуске: у биржи был список валют, а после отката на прежнюю сборку её основную валюту сменили.
//!
//! - loaded — набор валют подписки: known без основной (её адаптер знает сам).
//!
//! Кто вызывает: loaded — subscribe_pairs.rs; Quotes — rebuild.rs, registry_build.rs, registry_chains.rs, presence.rs, replay/raw_filter.rs; is_money — cash_same.rs,
//! venue_ticker.rs; report_drift — engine.rs start. От чего зависит: settings/venue_quotes.rs, gateway/pair_cash.rs, chain.rs, net_cash.rs.
//! Настройки: venue.quote_list, venue.quote_asset — через venue_quotes.rs; dex.net_currency — через net_cash.rs.

use crate::core::types::{Cash, VenueId};
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::settings::venue_quotes;
use crate::storage::journal::Level;

use super::engine::Core;

/// Валюты биржи для справочника монет.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quotes {
    /// Основная валюта (venue.quote_asset).
    pub main: String,
    /// За что биржа торгует: подпись и тикер, основная — первой. Основной здесь нет — её убрали из списка.
    pub list: Vec<(Cash, String)>,
    /// Валюты незавершённых сделок, возвратов и обменов, которых в списке нет: новых направлений в них нет, идущее доводится.
    pub held: Vec<(Cash, String)>,
    /// Деньги: на этой бирже они монетами не торгуются.
    pub money: Vec<String>,
}

impl From<String> for Quotes {
    /// Одна валюта — биржа без списка.
    fn from(main: String) -> Self {
        Quotes { list: vec![(Cash::Base, main.clone())], held: vec![], money: vec![main.clone()], main }
    }
}

impl Quotes {
    /// Валюты биржи по настройкам. Принимает: ядро, биржу. None — основная не задана. Ошибок нет.
    pub fn of(core: &Core, v: &VenueId) -> Option<Quotes> {
        let s = &core.inner.deps.settings;
        let at = At { venue: Some(&v.0), coin: None };
        let main = venue_quotes::base(s, at).ok()?;
        let one = crate::gateway::pair_cash::one_cash(&v.0);
        let running = if one { vec![] } else { super::feed_hold::currencies(core, v) };
        let set = venue_quotes::is_set(s, &v.0);
        if !set && running.is_empty() {
            return Some(main.into());
        }
        let all = venue_quotes::list(s, at).ok()?;
        let mut money = all.clone();
        let nets = if set { net_currencies(core) } else { vec![] };
        for t in std::iter::once(main.clone()).chain(nets).chain(running.iter().cloned()) {
            if !money.contains(&t) {
                money.push(t);
            }
        }
        let tag = |t: String| (venue_quotes::label(&main, &t), t);
        let held = running.into_iter().filter(|t| !all.contains(t)).map(tag).collect();
        let mut list: Vec<_> = all.into_iter().map(tag).collect();
        if one {
            list.retain(|(c, _)| c.is_base());
        }
        Some(Quotes { main, list, held, money })
    }

    /// Валюты пар биржи: список и те, что ещё держат сделки и возвраты. Ошибок нет.
    pub fn pairs(&self) -> impl Iterator<Item = &(Cash, String)> {
        self.list.iter().chain(&self.held)
    }

    /// Торгует ли биржа за эту валюту или доводит в ней начатое. Ошибок нет.
    pub fn trades(&self, ticker: &str) -> bool {
        self.pairs().any(|(_, t)| t == ticker)
    }
}

/// Валюты сетей, чьи площадки DEX в игре. Не заданы — пусто. Ошибок нет.
pub(super) fn net_currencies(core: &Core) -> Vec<String> {
    let dex = super::chain::dexes(core).into_iter().filter(|v| super::chain_play::in_play(core, v));
    dex.filter_map(|v| super::net_cash::of_venue(core, &v).ok()).collect()
}

/// Деньги биржи. Принимает: ядро, биржу. Возвращает: тикеры; основная не задана — пусто. Ошибок нет.
pub fn known(core: &Core, v: &VenueId) -> Vec<String> {
    let Some(q) = Quotes::of(core, v) else { return vec![] };
    let mut all = q.money;
    if venue_quotes::is_set(&core.inner.deps.settings, &v.0) && !all.iter().any(|t| t == venue_quotes::K_MEASURE) {
        all.push(venue_quotes::K_MEASURE.into());
    }
    all
}

/// Валюты биржи, которым нужен K: её цены и деньги переводятся в валюту сети — для этого нужен K обеих, если они разные. USDT — мера, её K
/// всегда 1. Список из одной валюты сети — пусто: переводить нечего. Списка нет — пусто; его убрали, а сделки и возвраты
/// в другой валюте не кончились — K держится до их конца: сделка, ждущая его, закроется сама (критики П1.2, М5; П8.1, М2). CoinEx — пусто:
/// валюта одна. Ошибок нет.
pub fn need_k(core: &Core, v: &VenueId) -> Vec<String> {
    if crate::gateway::pair_cash::one_cash(&v.0) {
        return vec![];
    }
    let Some(q) = Quotes::of(core, v) else { return vec![] };
    if q.held.is_empty() && !venue_quotes::is_set(&core.inner.deps.settings, &v.0) {
        return vec![];
    }
    let own: Vec<String> = q.pairs().map(|(_, t)| t.clone()).collect();
    // Площадки DEX в игре нет — валюта сети неизвестна: сравниваются валюты биржи между собой.
    let nets = Some(net_currencies(core)).filter(|n| !n.is_empty()).unwrap_or_else(|| own.clone());
    let mut out: Vec<String> = vec![];
    for (a, d) in own.iter().flat_map(|a| nets.iter().map(move |d| (a, d))).filter(|(a, d)| a != d) {
        for t in [a, d] {
            if t != venue_quotes::K_MEASURE && !out.contains(t) {
                out.push(t.clone());
            }
        }
    }
    out
}

/// Набор валют адаптера, кроме основной (её он знает сам): деньги биржи и валюты её незавершённых сделок и возвратов — пара валюты,
/// убранной из списка, нужна до их конца. Списка нет и другой валюты нигде нет — пусто, как раньше; CoinEx — всегда. Ошибок нет.
pub fn loaded(core: &Core, v: &VenueId) -> Vec<String> {
    if crate::gateway::pair_cash::one_cash(&v.0) {
        return vec![];
    }
    let at = At { venue: Some(&v.0), coin: None };
    let Ok(main) = venue_quotes::base(&core.inner.deps.settings, at) else { return vec![] };
    known(core, v).into_iter().filter(|t| *t != main).collect()
}

/// Деньги ли этот тикер на бирже. Зовётся на каждое событие баланса: основная валюта — одно чтение настройки, как раньше (критик П3.2,
/// О2). Ошибок нет.
pub fn is_money(core: &Core, v: &VenueId, ticker: &str) -> bool {
    let at = At { venue: Some(&v.0), coin: None };
    if venue_quotes::base(&core.inner.deps.settings, at).is_ok_and(|main| main == ticker) {
        return true;
    }
    known(core, v).iter().any(|t| t == ticker)
}

/// Деньги ли это с адресом: тикер — деньги биржи со списком валют (хоть одной из `at`), а адрес — известный адрес этой валюты в её сети. Монета с
/// тем же тикером и другим адресом — не деньги. Списков нет — false: одно сравнение в памяти. Ошибок нет.
pub(super) fn is_cash(core: &Core, a: &crate::core::types::Asset, at: &[&VenueId]) -> bool {
    core.inner.cash_rates.any()
        && a.contract.is_some()
        && at.iter().any(|v| venue_quotes::is_set(&core.inner.deps.settings, &v.0) && is_money(core, v, &a.ticker))
        && super::registry_chains::cash_of(core, a.chain.as_ref(), &a.ticker).ok() == a.contract
}

/// Что делает: по каждой бирже, чья venue.quote_asset не та, что в отметке venue.quote_base_fixed, — запись core.quote_base с обеими
/// валютами. Новые сделки такой биржи отказывает dirctx.rs с той же причиной. Принимает: ядро. Ошибок нет.
pub async fn report_drift(core: &Core) {
    let deps = &core.inner.deps;
    for (name, scope, _) in deps.settings.all() {
        if let (venue_quotes::FIXED, Scope::Venue(id)) = (name.as_str(), scope)
            && let Some(why) = venue_quotes::drift(&deps.settings, &id)
        {
            deps.log(Level::Error, "core.quote_base", Some(&id), why, None).await;
        }
    }
}

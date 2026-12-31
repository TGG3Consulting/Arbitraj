//! Файл: core/ticker_kept.rs
//! Что делает: тикер монеты незаконченной сделки на её бирже не теряется (решение судьи О5 по критику П3.2 решения 770; ошибка старая, у всех
//! ботов). Карты тикеров (ticker_index.rs) собираются по справочнику включённых бирж: выключили биржу посреди сделки или запустили бота, пока её
//! справочник не пришёл, — и вместо тикера биржи шло показное имя монеты: стакан, коридор цены, ордер и вывод — под чужим именем.
//! - fill — при сборке карт: справочник биржи всегда важнее; монеты сделки в нём нет — тикер остаётся из прежних карт. Тикер теперь занят
//!   другой монетой той же сети — не берётся;
//! - sync — после каждой пересборки: набор изменился — запись в учёт фоном (вид deal_tickers); сделок нет — записи нет. Не на пути ордера;
//! - load — запуск: сохранённые тикеры — в карты до первой пересборки.
//!
//! Держат тикер идущая сделка, остановленная с монетами или с невыясненным исходом (покупки или продажи), перевод и перегон в пути и монеты у человека («Беру на
//! себя» — до закрытия: их ещё могут вернуть боту). Остановленная без монет — нет: её тикер мог бы спутать события другой монеты.
//! Учёт при запуске не прочитан — до следующего запуска запись не меняется: неполный набор стёр бы сохранённое.
//!
//! Тикера нет нигде (сделка начата до этой сборки) — показное имя, как раньше, и одна запись Warn на биржу и монету; сети включённой биржи ещё не
//! пришли — ждём молча.
//! Кто вызывает: ticker_index.rs (fill), rebuild.rs (sync), engine.rs (load). От чего зависит: ticker_index.rs, unsettled.rs, persist.rs,
//! feed_hold.rs (holds), restart_resolve.rs (resolving), registry_sync.rs (enabled). Настройки: через registry_sync.rs — venue.enabled.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk, rd, wr};
use super::ticker_index::TickerIndex;

/// Вид записи в учёте ядра; запись одна.
const KIND: &str = "deal_tickers";
const LOG: &str = "core.deal_ticker";

/// Тикер монеты сделки на бирже.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    venue: VenueId,
    /// Монета ядра: по ней её и ищут.
    asset: Asset,
    ticker: String,
    network: Option<String>,
}

/// Память: что записано в учёт и о чём уже сказано.
#[derive(Default)]
pub struct State {
    saved: Vec<Kept>,
    told: HashSet<(VenueId, Asset)>,
    /// Учёт при запуске не прочитан: запись не трогать.
    frozen: bool,
}

/// Монета незаконченной сделки на бирже; `live` — монеты ещё не проданы.
pub(super) struct Held {
    venue: VenueId,
    asset: Asset,
    live: bool,
}

/// Биржи сделки с монетой, под которой её там знают: покупка, продажа, место монет, перевод и перегон. Ошибок нет.
fn places(d: &Deal) -> Vec<(&VenueId, &Asset)> {
    let mut out = vec![(&d.direction.buy_on, &d.direction.asset), (&d.direction.sell_on, &d.direction.asset), (&d.at, d.held_asset())];
    out.extend(d.transit_to.as_ref().map(|to| (to, d.asset_at(to))));
    if let Some(r) = &d.relay_route {
        out.extend([(&r.from, &r.asset), (&r.to, &r.asset)]);
    }
    out
}

/// Нужен ли сделке тикер монеты на её биржах (см. шапку). Ошибок нет.
fn needs(d: &Deal) -> bool {
    let coins = super::manual_own::claim::coins(d) > rust_decimal::Decimal::ZERO;
    // Покупка без ответа биржи: остановлена, монет и факта покупки нет, а монеты могли прийти (executor.rs `unknown`).
    let asked = d.sale_unsure || d.buy.is_none() || super::restart_resolve::resolving(&d.id);
    d.is_open() || d.transit_to.is_some() || d.relay_route.is_some() || (d.step == Step::Halted && (coins || asked))
}

/// Монеты незаконченных сделок на биржах. Монета без адреса не торгуется; у DEX монета — адрес: тикер ей не нужен. Ошибок нет. Замки: виды,
/// unsettled, deals, holdings — не вложенно.
pub(super) fn held(core: &Core) -> Vec<Held> {
    let ids = super::unsettled::ids(core);
    // Монеты у человека: такую сделку unsettled уже не держит.
    let taken: Vec<Deal> = lk(&core.inner.holdings).values().map(|(_, d)| d.clone()).collect();
    if ids.is_empty() && taken.is_empty() {
        return vec![];
    }
    let cex: Vec<VenueId> = rd(&core.inner.kinds).iter().filter(|(_, k)| *k == VenueKind::Cex).map(|(v, _)| v.clone()).collect();
    let deals = lk(&core.inner.deals);
    let mut out: Vec<Held> = vec![];
    let running = ids.iter().filter_map(|id| deals.get(id)).filter(|d| needs(d));
    for d in running.chain(&taken) {
        for (v, a) in places(d).into_iter().filter(|(v, a)| a.contract.is_some() && cex.contains(v)) {
            let live = super::feed_hold::holds(d, v);
            match out.iter_mut().find(|h| &h.venue == v && &h.asset == a) {
                Some(h) => h.live |= live,
                None => out.push(Held { venue: v.clone(), asset: a.clone(), live }),
            }
        }
    }
    drop(deals);
    // Порядок — для сравнения с записанным.
    out.sort_by(|a, b| (&a.venue.0, a.asset.contract, &a.asset.chain).cmp(&(&b.venue.0, b.asset.contract, &b.asset.chain)));
    out
}

/// Тикеры монет сделок, которых нет в новых картах, — из прежних. Возвращает: чей тикер теперь занят другой монетой (биржа, монета, тикер):
/// он не взят. Ошибок нет.
pub(super) fn fill(old: &TickerIndex, new: &mut TickerIndex, held: &[Held]) -> Vec<(VenueId, Asset, String)> {
    let mut taken = vec![];
    for h in held {
        let key = (h.venue.clone(), h.asset.clone());
        if new.venue_ticker.contains_key(&key) {
            continue;
        }
        let Some((ticker, network)) = old.venue_ticker.get(&key).cloned() else { continue };
        if !new.put(&h.venue, &h.asset, &ticker, network) {
            taken.push((h.venue.clone(), h.asset.clone(), ticker));
        }
    }
    taken
}

/// Запись «тикер занят другой монетой». Принимает: ядро, ответ fill. Ошибок нет.
pub(super) async fn report_taken(core: &Core, taken: Vec<(VenueId, Asset, String)>) {
    for (v, a, ticker) in taken {
        lk(&core.inner.deal_tickers).told.insert((v.clone(), a.clone()));
        let m = format!(
            "{}: тикер {ticker} монеты незаконченной сделки ({}) теперь у другой монеты — не берётся, действует имя {}",
            crate::notify::human::venue(&v.0),
            at(&a),
            a.ticker
        );
        core.inner.deps.log(Level::Warn, LOG, Some(&v.0), m, None).await;
    }
}

/// После пересборки: изменившийся набор тикеров — в учёт фоном; монета сделки без тикера — одна запись Warn. Принимает: ядро. Ошибок нет.
pub(super) async fn sync(core: &Core) {
    let held = held(core);
    // «Неизвестен» — когда спросить больше не у кого: биржа выключена или её справочник сетей уже здесь.
    let listed = |v: &VenueId| !super::registry_sync::enabled(core, v) || rd(&core.inner.networks).contains_key(v);
    let (mut now, mut unknown) = (vec![], vec![]);
    {
        let idx = rd(&core.inner.tickers);
        for h in held {
            match idx.venue_ticker.get(&(h.venue.clone(), h.asset.clone())) {
                Some((ticker, network)) => now.push(Kept { venue: h.venue, asset: h.asset, ticker: ticker.clone(), network: network.clone() }),
                None if h.live => unknown.push((h.venue, h.asset)),
                None => {}
            }
        }
    }
    unknown.retain(|(v, _)| listed(v));
    {
        let mut st = lk(&core.inner.deal_tickers);
        // Тикер снова известен — о новой пропаже сказать заново.
        st.told.retain(|(v, a)| !now.iter().any(|k| &k.venue == v && &k.asset == a));
        if !st.frozen && st.saved != now {
            let db = &core.inner.deps.db;
            if now.is_empty() {
                super::persist::remove_nowait(db, KIND, KIND);
            } else {
                super::persist::save_nowait(db, KIND, KIND, &now);
            }
            st.saved = now;
        }
        unknown.retain(|k| st.told.insert(k.clone()));
    }
    for (v, a) in unknown {
        let m = format!(
            "{}: тикер монеты незаконченной сделки ({}) неизвестен: в справочнике биржи монеты нет, и сохранённого тикера тоже. Действует имя {}",
            crate::notify::human::venue(&v.0),
            at(&a),
            a.ticker
        );
        core.inner.deps.log(Level::Warn, LOG, Some(&v.0), m, None).await;
    }
}

/// Учёт при запуске не прочитан (сделки — ledger_load.rs или сами тикеры): запись остаётся как есть до следующего запуска. Ошибок нет.
pub(super) fn freeze(core: &Core) {
    lk(&core.inner.deal_tickers).frozen = true;
}

/// Запуск: сохранённые тикеры монет незаконченных сделок — в карты. Звать после загрузки сделок и до пересборки. Ошибка базы — в журнал.
pub async fn load(core: &Core) {
    let saved: Vec<Kept> = match super::persist::load::<Vec<Kept>>(&core.inner.deps.db, KIND).await {
        Ok(all) => all.into_iter().flatten().collect(),
        Err(e) => {
            core.inner.deps.log(Level::Error, LOG, None, format!("Сохранённые тикеры монет сделок не загружены: {e}"), None).await;
            freeze(core);
            return;
        }
    };
    {
        let mut idx = wr(&core.inner.tickers);
        for k in &saved {
            idx.put(&k.venue, &k.asset, &k.ticker, k.network.clone());
        }
    }
    lk(&core.inner.deal_tickers).saved = saved;
}

/// Монета для журнала: адрес. Ошибок нет.
fn at(a: &Asset) -> String {
    a.contract.map_or_else(|| a.ticker.clone(), |c| format!("{c:#x}"))
}

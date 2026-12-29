//! Файл: core/ticker_index.rs
//! Что делает: карты для тика и перевода тикеров (решение 118, Я-9; решение 211 — монета = адрес): (площадка, тикер
//! площадки) → монета справочника — событие стакана находит монету своей площадки за O(1) без чужого токена с тем
//! же тикером на другой бирже; (площадка, адрес) → тикер площадки (core/venue_ticker.rs); адрес → монеты
//! (by_tokens, решение 129) для события пула. Журнал: у адреса на ОДНОЙ бирже несколько тикеров и выбрать нельзя
//! (registry_merge.rs) — одна запись на изменение; эти конфликты отдаются интерфейсу (ticker_splits).
//! Биржу выключили посреди сделки: справочник её больше не ведёт, а тикер монеты сделки здесь остаётся, пока сделка не закончена; тикер
//! взять неоткуда (запуск с выключенной биржей) — имя-отказ, а не показное имя: под ним на бирже может быть другая монета (left_out, keep).
//! Кто вызывает: core/rebuild.rs (после сборки справочника), core/engine.rs (guard — при запуске), core/transfers.rs (sure), core/tick.rs (поиск монеты по событию), api/coins.rs.
//! От чего зависит: registry.rs (CoinEntry), core/types, deps.rs (журнал), net_off.rs (live), unsettled.rs.
//! Настройки: venue.enabled — через net_off.rs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use alloy_primitives::Address;

use crate::core::types::{Asset, VenueId};
use crate::storage::journal::Level;

use super::engine::{Core, wr};
use super::registry::CoinEntry;

/// Карта тикеров и последние сообщённые расхождения тикеров по адресу.
#[derive(Default)]
pub struct TickerIndex {
    /// (площадка, ТИКЕР ПЛОЩАДКИ) → монета ядра (решение 211; у монеты есть адрес контракта; монеты без адреса не
    /// торгуются и не ищутся).
    pub map: HashMap<(VenueId, String), Asset>,
    /// Другие сети той же биржевой пары. Только для доставки тика стакана: один баланс
    /// или вывод площадки по-прежнему разрешается отдельно через get.
    book_networks: HashMap<(VenueId, String), Vec<Asset>>,
    /// Решение 211: (площадка, сеть и адрес) → тикер этой площадки (core/venue_ticker.rs).
    pub(super) venue_ticker: HashMap<(VenueId, Asset), (String, Option<String>)>,
    /// Адаптеры для проверки лота уже на первом сигнале. Публикуются вместе с тикерами и сетями.
    unit_venues: HashMap<VenueId, std::sync::Arc<dyn crate::gateway::contract::Venue>>,
    /// Адрес контракта → монеты справочника с этим адресом (решение 129: событие пула находит монеты своих токенов
    /// без прохода всего справочника — у MEXC тысячи монет на каждое событие пула).
    pub by_token: HashMap<Address, Vec<Asset>>,
    /// Монета → её место в справочнике (inner.coins) на момент сборки (решение 131: пересчёт монеты на тике находит
    /// запись без прохода справочника; место сверяется с монетой — справочник мог смениться).
    /// Ревью М3 (решение 211): монеты БЕЗ адреса разных бирж — разные записи справочника («тикер@биржа»), но Asset у
    /// них равен (по тикеру), и здесь они делят ключ (берётся первая). Это только показ: монета без адреса не торгуется
    /// (нет DEX-присутствия, вывод и сверка — по адресу), направлений и сделок по ней нет.
    pub pos: HashMap<Asset, usize>,
    /// Адрес → текст уже записанного конфликта тикеров (чтобы не повторять).
    told: HashMap<Address, String>,
    /// Решение 211: конфликты тикеров по адресу — (биржа, тикеры в конфликте) — для интерфейса.
    splits: BTreeMap<Address, BTreeSet<(String, String)>>,
}

/// Расхождение тикеров одного адреса для интерфейса (решение 200).
#[derive(Debug, Clone, serde::Serialize)]
pub struct TickerSplit {
    pub address: Address,
    /// (биржа, тикер) по порядку.
    pub venues: Vec<(String, String)>,
}

impl Core {
    /// Текущие расхождения тикеров одного адреса (решение 200). Ошибок нет.
    pub fn ticker_splits(&self) -> Vec<TickerSplit> {
        super::engine::rd(&self.inner.tickers)
            .splits
            .iter()
            .map(|(a, v)| TickerSplit {
                address: *a,
                venues: v.iter().cloned().collect(),
            })
            .collect()
    }
}

impl TickerIndex {
    /// Монета площадки по тикеру. None — нет в справочнике. Ошибок нет.
    pub fn get(&self, venue: &VenueId, ticker: &str) -> Option<Asset> {
        self.map.get(&(venue.clone(), ticker.to_string())).cloned()
    }

    /// Тикер и сеть монеты на площадке. None — присутствия нет или тикер неизвестен (no_ticker). Ошибок нет.
    pub(super) fn known(&self, venue: &VenueId, asset: &Asset) -> Option<&(String, Option<String>)> {
        self.venue_ticker.get(&(venue.clone(), asset.clone())).filter(|(t, _)| !t.contains(NO_TICKER))
    }

    pub(super) fn declared_unit(
        &self,
        id: &VenueId,
        asset: &Asset,
        withdraw: bool,
    ) -> Result<Option<rust_decimal::Decimal>, String> {
        let Some((ticker, Some(network))) = self.known(id, asset) else {
            return Ok(None);
        };
        let Some(venue) = self.unit_venues.get(id) else {
            return Ok(None);
        };
        let named = Asset {
            ticker: ticker.clone(),
            ..asset.clone()
        };
        venue.market_units_per_raw(&named, network, withdraw)
    }

    /// Получатели изменения одного стакана. Для односетевой пары Vec не выделяется.
    pub fn book_assets(
        &self,
        venue: &VenueId,
        ticker: &str,
    ) -> impl Iterator<Item = Asset> + use<> {
        let key = (venue.clone(), ticker.to_owned());
        let first = self.map.get(&key).cloned();
        let others = self.book_networks.get(&key).cloned().unwrap_or_default();
        first.into_iter().chain(others)
    }

    /// Монеты справочника, чей адрес контракта — один из двух токенов пула. Ошибок нет.
    pub fn by_tokens(&self, t: (Address, Address)) -> Vec<Asset> {
        let mut out: Vec<Asset> = self.by_token.get(&t.0).cloned().unwrap_or_default();
        if t.1 != t.0 {
            out.extend(self.by_token.get(&t.1).into_iter().flatten().cloned());
        }
        out
    }
}

/// Пересобирает карты по справочнику (решение 211: монета — адрес; тикер у каждой площадки свой — Presence::ticker) и
/// пишет в журнал новые конфликты тикеров (у адреса на одной бирже несколько тикеров, выбрать нельзя —
/// registry_merge.rs). Принимает: ядро, справочник. Ошибок нет.
pub async fn rebuild(core: &Core, coins: &[CoinEntry]) {
    let mut new = index_of(coins);
    let left = left_out(core);
    let mut unit_venues = HashMap::new();
    for id in core.inner.deps.gw.ids().await {
        if let Ok(venue) = core.inner.deps.gw.get(&id).await {
            unit_venues.insert(id, venue);
        }
    }
    let conflicts: HashMap<Address, String> = new
        .splits
        .iter()
        .map(|(a, v)| {
            let list: Vec<String> = v.iter().map(|(venue, t)| format!("{venue}: {t}")).collect();
            (*a, list.join("; "))
        })
        .collect();
    // Решение 507: старые карты вынимаются под замком (mem::replace — O(1)) и освобождаются ПОСЛЕ его отпускания:
    // освобождение карт на тысячи монет не держит wr(tickers), который читает поток тика (schedule_book).
    let (fresh, old): (Vec<(Address, String)>, _) = {
        use std::mem::replace;
        let mut idx = wr(&core.inner.tickers);
        keep(&idx, &mut new, &left);
        let old = (
            replace(&mut idx.map, new.map),
            replace(&mut idx.book_networks, new.book_networks),
            replace(&mut idx.venue_ticker, new.venue_ticker),
            replace(&mut idx.unit_venues, unit_venues),
            replace(&mut idx.by_token, new.by_token),
            replace(&mut idx.pos, new.pos),
            replace(&mut idx.splits, new.splits),
        );
        let fresh = conflicts
            .iter()
            .filter(|(a, t)| idx.told.get(*a) != Some(*t))
            .map(|(a, t)| (*a, t.clone()))
            .collect();
        let told = replace(&mut idx.told, conflicts);
        (fresh, (old, told))
    };
    drop(old);
    for (a, t) in fresh {
        let text = format!(
            "У адреса {a} на бирже несколько тикеров, выбрать нельзя ({t}) — монета на этой бирже не торгуется (решение 211)"
        );
        core.inner
            .deps
            .log(Level::Warn, "core.ticker_conflict", None, text, None)
            .await;
    }
}

/// Метка в имени монеты, чей тикер на выключенной бирже неизвестен.
const NO_TICKER: &str = "тикер биржи неизвестен";

/// Имя вместо тикера: ни у одной биржи такой пары и такой монеты нет, поэтому ордер и вывод адаптер отклоняет у себя, по своему справочнику, и
/// причина видна в самом имени. Показное имя сюда нельзя: на этой бирже им может называться другая монета. Ошибок нет.
fn no_ticker(venue: &VenueId, asset: &Asset) -> String {
    format!("{} ({NO_TICKER}: {} выключена — включите её)", asset.ticker, crate::notify::human::venue(&venue.0))
}

/// Можно ли звать площадку с этой монетой (после on_venue). Смотрит только имя, без карт. Ошибки: тикер неизвестен.
pub(super) fn sure(on: &Asset) -> Result<(), String> {
    if on.ticker.contains(NO_TICKER) { Err(on.ticker.clone()) } else { Ok(()) }
}

/// Монета незаконченной сделки на выключенной бирже и её тикер там, если он есть в записи сделки.
struct Left {
    key: (VenueId, Asset),
    written: Option<String>,
}

/// Монеты незаконченных сделок на выключенных биржах: справочник такие биржи не ведёт, а сделку надо довести. Тикер биржи запись сделки хранит
/// только у перегона (relay_route); в ордерах и котировках имена — ядра. Монета без адреса не торгуется — её здесь нет. Ошибок нет. Замки:
/// виды, затем unsettled, затем deals — не вложенно.
fn left_out(core: &Core) -> Vec<Left> {
    let kinds = super::engine::rd(&core.inner.kinds).clone();
    let off: Vec<VenueId> = kinds
        .into_iter()
        .filter(|(v, k)| *k == crate::gateway::contract::VenueKind::Cex && !super::net_off::live(core, v))
        .map(|(v, _)| v)
        .collect();
    if off.is_empty() {
        return vec![];
    }
    let ids = super::unsettled::ids(core);
    let deals = super::engine::lk(&core.inner.deals);
    let mut out: Vec<Left> = vec![];
    for d in ids.iter().filter_map(|id| deals.get(id)) {
        let route = d.relay_route.as_ref();
        let venues = [Some(&d.direction.buy_on), Some(&d.direction.sell_on), Some(&d.at), d.transit_to.as_ref(), route.map(|r| &r.to)];
        let coins = [Some(&d.direction.asset), Some(d.held_asset()), route.map(|r| &r.asset)];
        for v in venues.into_iter().flatten().filter(|v| off.contains(v)) {
            for a in coins.into_iter().flatten().filter(|a| a.contract.is_some()) {
                let route = route.filter(|r| &r.asset == a);
                let written = route.and_then(|r| if &r.from == v { Some(&r.source_ticker) } else { (&r.to == v).then_some(&r.target_ticker) }).cloned();
                match out.iter_mut().find(|l| &l.key.0 == v && &l.key.1 == a) {
                    Some(l) => l.written = l.written.take().or(written),
                    None => out.push(Left { key: (v.clone(), a.clone()), written }),
                }
            }
        }
    }
    out
}

/// Тикеры монет `left` — из прежних карт: биржу выключили посреди сделки, а стакан, ордер и вывод идут по её тикеру. В прежних нет (запуск с
/// выключенной биржей) — из записи перегона; нет и там — имя-отказ. Обратная карта — если тикер не занят другой монетой. Ошибок нет.
fn keep(old: &TickerIndex, new: &mut TickerIndex, left: &[Left]) {
    for Left { key, written } in left {
        if new.venue_ticker.contains_key(key) {
            continue;
        }
        let (v, a) = key;
        // Имя-отказ прежней сборки в запись не попадает: перегон с ним не начинается (transfers.rs).
        let written = written.clone().filter(|t| !t.contains(NO_TICKER)).map(|t| (t, None));
        let Some(had) = old.known(v, a).cloned().or(written) else {
            new.venue_ticker.insert(key.clone(), (no_ticker(v, a), None));
            continue;
        };
        let place = (v.clone(), had.0.clone());
        let first = new.map.entry(place.clone()).or_insert_with(|| a.clone());
        if first != a && first.chain != a.chain {
            let others = new.book_networks.entry(place).or_default();
            if !others.iter().any(|x| x.chain == a.chain) {
                others.push(a.clone());
            }
        }
        new.venue_ticker.insert(key.clone(), had);
    }
}

/// Запуск: сделки загружены, а справочника ещё нет — монетам на выключенных биржах сразу ставится имя-отказ. Принимает: ядро. Ошибок нет.
pub fn guard(core: &Core) {
    let left = left_out(core);
    if !left.is_empty() {
        keep(&TickerIndex::default(), &mut wr(&core.inner.tickers), &left);
    }
}

/// Карты по справочнику без журнала (решение 211) — чистая сборка: (площадка, тикер площадки) → монета, (площадка,
/// адрес) → тикер площадки, адрес → монеты, место монеты, конфликты тикеров. Принимает: справочник. Ошибок нет.
pub fn index_of(coins: &[CoinEntry]) -> TickerIndex {
    let mut idx = TickerIndex {
        pos: coins
            .iter()
            .enumerate()
            .map(|(i, c)| (c.asset.clone(), i))
            .collect(),
        ..TickerIndex::default()
    };
    for c in coins {
        let Some(addr) = c.asset.contract else {
            continue;
        };
        idx.by_token.entry(addr).or_default().push(c.asset.clone());
        for p in &c.presence {
            // Токен обёртки, исключённый в пользу нативной (registry_native.rs), — другой актив: в карты переводчика
            // не идёт, его события и стакан не переводятся в монету нативной (второе ревью 211, п.5).
            if p.excluded
                .iter()
                .any(|e| matches!(e, super::registry::Exclusion::NativeVsToken(_)))
            {
                continue;
            }
            // Тикер ЭТОЙ площадки → монета ядра (у DEX — показное имя, его и передаёт подписка).
            let first = idx
                .map
                .entry((p.venue.clone(), p.ticker.clone()))
                .or_insert_with(|| c.asset.clone());
            if first.chain != c.asset.chain && p.excluded.is_empty() {
                // Одно имя на двух адресах внутри одной сети не разрешаем по тикеру.
                let others = idx
                    .book_networks
                    .entry((p.venue.clone(), p.ticker.clone()))
                    .or_default();
                if !others.iter().any(|a| a.chain == c.asset.chain) {
                    others.push(c.asset.clone());
                }
            }
            idx.venue_ticker
                .entry((p.venue.clone(), c.asset.clone()))
                .or_insert_with(|| (p.ticker.clone(), p.network.clone()));
            for e in &p.excluded {
                if let super::registry::Exclusion::TickerConflict(t) = e {
                    idx.splits
                        .entry(addr)
                        .or_default()
                        .insert((p.venue.0.clone(), t.clone()));
                }
            }
        }
    }
    idx
}

/// Запись монеты среди рабочих монет справочника (решение 131): по карте места, без прохода справочника; карта от
/// прежнего справочника (между записью карты и справочника) — проходом, как раньше. Принимает: ядро, рабочие монеты
/// (под блокировкой вызывающего), монету. Возвращает: запись; None — монеты нет. Ошибок нет.
pub fn find<'a>(core: &Core, coins: &'a [CoinEntry], asset: &Asset) -> Option<&'a CoinEntry> {
    let at = super::engine::rd(&core.inner.tickers)
        .pos
        .get(asset)
        .copied();
    at.and_then(|i| coins.get(i))
        .filter(|c| &c.asset == asset)
        .or_else(|| coins.iter().find(|c| &c.asset == asset))
}

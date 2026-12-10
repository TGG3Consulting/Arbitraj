//! Файл: core/coins_view.rs
//! Что делает: данные экрана «Монеты и направления» в формате GET /api/coins (src/api/README.md):
//! монета, площадки, налоги и их проверка, чёрный список, пулы с крючками и проверками; плюс
//! причины отсева по площадкам (presence), проблема оценки (problem) и рабочие направления;
//! пулы с USDT и с промежуточными монетами (pair), через какую промежуточную монету допущена (via, решение 52).
//! Строка одной монеты (t84) — та же функция `row`, что у полного списка: строка ровно как в полном списке.
//! Решение 413: deposit_holds — замеры удержания бирж при зачислении монеты (deposit_hold.rs).
//! Кто вызывает: api/coins.rs — GET /api/coins (Core::coins_json) и GET /api/coins/{address} (Core::coin_json).
//! От чего зависит: engine.rs, registry.rs, market_state.rs, blacklist.rs, intermediate.rs, deposit_hold.rs.
//! Решение 432: пулы монеты с USDT — USDT её сети. К1 (арбитр 28.11.2026): с расчётной монетой площадки DEX
//! (settlement_pool::current — на Base USDC, как mid_wake.rs), подпись пары — venue.quote_asset площадки.
//! Решение 507: замок рынка — только на вырезке (coins_view_cut.rs); строки собираются без замков ядра.
//! Настройки: venue.quote_asset [DEX] (читается — подпись пары).

use alloy_primitives::Address;
use serde_json::{Value, json};

use std::collections::HashMap;

use crate::core::types::{ChainId, CheckState, VenueId};
use crate::settings::read::At;
use crate::settings::store::Store;

use super::blacklist;
use super::engine::{Core, rd};
use super::intermediate::{self, Intermediate};
use super::market_state::MarketState;
use super::registry::CoinEntry;
use super::registry_build::Networks;

/// Входы строк монет — берутся один раз на весь список (или на одну строку). Решение 507: `market` — вырезка рынка
/// (coins_view_cut.rs), взятая под одним чтением замка; сами строки собираются без замков ядра.
pub struct RowCtx<'a> {
    pub market: &'a MarketState,
    /// К1 (арбитр 28.11.2026): расчётная монета каждой площадки DEX (settlement_pool::current — на Base USDC, на BSC
    /// USDT её сети, как в mid_wake.rs) и подпись пары из venue.quote_asset площадки.
    pub settle: HashMap<VenueId, (Address, String)>,
    /// Решение 507: промежуточные монеты площадки DEX (intermediate::read; выключено/не задано — нет записи) —
    /// прочитаны один раз до замка, ими же строится вырезка рынка.
    pub mids: HashMap<VenueId, Vec<Address>>,
    pub s: &'a Store,
    pub nets: &'a Networks,
    /// Аудит Base/Ethereum: сеть каждой площадки DEX (канонический вид, chain::tag_of_dex) — тикер промежуточной монеты
    /// ищется в справочнике её сети (intermediate::label).
    pub chains: HashMap<VenueId, Option<ChainId>>,
}

/// Решение 507: вторые токены пар по площадке DEX — расчётная монета, затем промежуточные (порядок как в row).
/// Принимает: расчётные монеты и промежуточные площадок. Возвращает: карту площадка → адреса. Ошибок нет.
pub fn others(
    settle: &HashMap<VenueId, (Address, String)>,
    mids: &HashMap<VenueId, Vec<Address>>,
) -> HashMap<VenueId, Vec<Address>> {
    settle
        .iter()
        .map(|(v, (u, _))| {
            let mut l = vec![*u];
            l.extend(mids.get(v).into_iter().flatten().copied());
            (v.clone(), l)
        })
        .collect()
}

/// Сеть каждой площадки DEX в каноническом виде — до блокировок строк. Площадка, чью сеть не прочитать, — без записи
/// (подпись промежуточной монеты — один адрес). Ошибок нет.
fn chain_map(core: &Core) -> HashMap<VenueId, Option<ChainId>> {
    super::chain::dexes(core)
        .into_iter()
        .filter_map(|v| super::chain::tag_of_dex(core, &v).ok().map(|t| (v, t)))
        .collect()
}

/// Решение 507: промежуточные монеты каждой площадки DEX (только включённые) — до замков. Ошибок нет.
fn mids_map(core: &Core) -> HashMap<VenueId, Vec<Address>> {
    let s = &core.inner.deps.settings;
    super::chain::dexes(core)
        .into_iter()
        .filter_map(|v| match intermediate::read(s, &v) {
            Intermediate::On(l) => Some((v, l)),
            _ => None,
        })
        .collect()
}

/// К1: расчётная монета и подпись пары каждой площадки DEX — до блокировок строк (settlement_pool::current читает свои
/// снимки ядра). Подпись — venue.quote_asset площадки; не задана — адрес монеты. Площадка без расчётной монеты (биржи
/// не подтвердили адрес) — без пулов с ней на экране. Ошибок нет.
fn settle_map(core: &Core) -> HashMap<VenueId, (Address, String)> {
    let s = &core.inner.deps.settings;
    super::chain::dexes(core)
        .into_iter()
        .filter_map(|v| {
            let addr = super::settlement_pool::current(core, &v)?;
            let at = At {
                venue: Some(&v.0),
                coin: None,
            };
            let label = s
                .text("venue.quote_asset", at)
                .unwrap_or_else(|_| format!("{addr:#x}"));
            Some((v, (addr, label)))
        })
        .collect()
}

impl Core {
    /// Список монет для экрана. Возвращает: JSON-массив. Ошибок нет.
    /// Налоги — с первой DEX, где у монеты есть проверка (все проверки — в поле checks).
    /// Решение 507: замок рынка держится только на вырезке; настройки, pool_admission и json! — без замков.
    pub fn coins_json(&self) -> Value {
        self.rows(|_| true, false)
    }

    /// Строка одной монеты по адресу контракта (t84, GET /api/coins/{address}) — та же функция строки, что у
    /// coins_json. Вызов без сети выбирает прежнюю строку сети по умолчанию.
    /// Принимает: адрес. Возвращает: строку или None — монеты с таким адресом в справочнике нет. Ошибок нет.
    pub fn coin_json(&self, address: Address) -> Option<Value> {
        self.coin_json_in(address, None)
    }

    /// Строка по контракту и каноническому тегу сети (None для сети по умолчанию).
    pub fn coin_json_in(&self, address: Address, chain: Option<&ChainId>) -> Option<Value> {
        // Первая монета с адресом и сетью — как прежний find.
        let v = self.rows(
            |c| c.asset.chain.as_ref() == chain && c.asset.contract == Some(address),
            true,
        );
        v.as_array().and_then(|a| a.first().cloned())
    }

    /// Решение 507: строки выбранных монет над снимком. Справочник монет — клоны Arc (монеты не копируются), сети — карта
    /// Arc; рынок — вырезка под ОДНИМ rd(market) (coins_view_cut.rs); все замки отпущены до сборки строк.
    /// Принимает: выбор монет (рабочие, затем неподвижные), только первую ли. Возвращает: JSON-массив. Ошибок нет.
    fn rows(&self, pick: impl Fn(&CoinEntry) -> bool, first: bool) -> Value {
        let settle = settle_map(self);
        let mids = mids_map(self);
        let chains = chain_map(self);
        let s = &self.inner.deps.settings;
        let pairs = others(&settle, &mids);
        let (live, inert) = {
            let c = rd(&self.inner.coins);
            (c.live.clone(), c.inert.clone())
        };
        let nets = rd(&self.inner.networks).clone();
        let all = live.iter().chain(inert.iter()).filter(|c| pick(c));
        let coins: Vec<&CoinEntry> = if first {
            all.take(1).collect()
        } else {
            all.collect()
        };
        let cut = {
            let m = crate::market_rd!(self.inner.market);
            super::coins_view_cut::cut(&m, coins.iter().copied(), &pairs)
        };
        let x = RowCtx {
            market: &cut,
            settle,
            mids,
            s,
            nets: &nets,
            chains,
        };
        // Экран — все монеты: рабочие и неподвижные (решение 131, coin_book.rs).
        Value::Array(coins.into_iter().map(|c| row(c, &x)).collect())
    }
}

/// Строка монеты экрана (формат — src/api/README.md, «Экран Монеты»). Принимает: запись справочника, снимки ядра.
/// Возвращает: JSON-объект. Ошибок нет. Решение 507: pub — тест равенства строк над вырезкой и полным рынком.
pub fn row(c: &CoinEntry, x: &RowCtx) -> Value {
    let (market, s, nets) = (x.market, x.s, x.nets);
    let dex: Vec<_> = c.presence.iter().filter(|p| p.info.is_none()).collect();
    let checks: Vec<_> = match c.asset.contract {
        Some(t) => dex
            .iter()
            .filter_map(|p| market.coin_check(&p.venue, t))
            .collect(),
        None => vec![],
    };
    let first = checks.first();
    // Пулы монеты с USDT и (решение 52) с промежуточными монетами площадки; pair — второй токен.
    let mut pools: Vec<Value> = vec![];
    // К1 (арбитр 28.11.2026): расчётная монета площадки DEX (на Base — USDC), а не USDT сети монеты; подпись —
    // venue.quote_asset площадки.
    if let Some(t) = c.asset.contract {
        for p in &dex {
            let Some((u, label)) = x.settle.get(&p.venue) else {
                continue;
            };
            let mut others = vec![(*u, label.clone())];
            if let Some(list) = x.mids.get(&p.venue) {
                let chain = x.chains.get(&p.venue).cloned().flatten();
                others.extend(
                    list.iter()
                        .map(|m| (*m, intermediate::label(nets, chain.as_ref(), *m))),
                );
            }
            for (other, pair) in others {
                for pl in market.usdt_pools(&p.venue, t, other) {
                    let check = market.pool_check(&pl.venue, &pl.reference);
                    pools.push(json!({
                        "venue": pl.venue,
                        "pair": pair,
                        "family": pl.family,
                        "kind": pl.kind,
                        "pool": pl.reference,
                        "fee_pips": pl.fee_pips,
                        "hooks": pl.hooks,
                        "check": check,
                        "admission": blacklist::pool_admission(pl, check, s).err(),
                        // Ревью 4 лесенки (Н3): сторона «не прошла» — пул работает другой стороной.
                        "side_off": blacklist::pool_sides_off(check),
                        "block": pl.block,
                        "received_at": pl.received_at,
                    }));
                }
            }
        }
    }
    // Через какую промежуточную монету допущена монета на каждой DEX (решение 52).
    let via: Vec<Value> = dex
        .iter()
        .filter_map(|p| {
            let chain = x.chains.get(&p.venue).cloned().flatten();
            p.via.map(|m| {
                json!({ "venue": p.venue, "via": intermediate::label(nets, chain.as_ref(), m) })
            })
        })
        .collect();
    json!({
        "asset": c.asset,
        "venues": c.venues(),
        "taxes": first.map(|k| k.taxes.clone()).unwrap_or(CheckState::NotChecked),
        "tax_source": first.map(|k| k.source.clone()),
        "checked_at": first.and_then(|k| k.checked_at),
        "tax_wait": c.wait,
        // Решение 413: замеры удержания бирж при зачислении (deposit_hold.rs) — экран «Монеты», карточка монеты.
        "deposit_holds": super::deposit_hold::of_coin(&c.asset),
        "checks": checks,
        "block": c.block,
        "problem": c.problem,
        "cex_cex": c.cex_cex,
        "presence": c.presence,
        "directions": c.directions(),
        "pools": pools,
        "via": via,
    })
}

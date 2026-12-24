//! Файл: venues/bsc_dex/tokens_universe.rs
//! Что делает: решение 563/572 (этап 2 DEX ↔ DEX, 4.1.3 и 4.1.4а проекта) — токены вселенной пулов сети: свой
//! экземпляр Tokens (рыночный Tokens не меняется, tokens.rs не правится):
//! - universe — список = монеты рыночного Tokens (засев, только чтение: копия списка и известных decimals) плюс
//!   переданные токены вселенной (якорь USD-монеты сети, монеты найденных пулов); все decimals, известные рынку
//!   (копия его карты, tokens.rs поле decimals pub(super)); usdt() вселенной находит якорь по
//!   тому же правилу, что рынок (тикер venue.quote_asset и закреплённый контракт сети), — якорь передаёт вызывающий;
//! - sync — дозасев: новые монеты и decimals рыночного Tokens после его смены подписки (без запросов к узлу); тикеры
//!   рынка и якоря — главные: переименовывают и известные токены;
//! - learn — решение 638: токены, увиденные самой вселенной (подключённые пулы, ответы symbol()): новые добавляются,
//!   безымянный (тикер — полный адрес) получает имя, известный тикер не меняется. Раньше это делал sync(None, …) и
//!   затирал «USDT» адресом при подключении первого же пула с USDT — usdt() вселенной ломался навсегда;
//! - anchor — этап 2б: якорь вселенной в экземпляре без бирж (список рынка пуст — usdt() рынка не найдёт монету):
//!   закреплённый контракт расчётной монеты площадки (dex.settlement_contract, тикер venue.quote_asset — та же пара,
//!   что Tokens::usdt проверяет); не закреплён — якоря нет, usdt() вселенной отдаёт прежнюю причину «не задан»
//!   (циклы — сигналы с причиной, К15а). Курс через мост (dex_dex.bridged_usdt) — usd_anchor.rs этапа 5.
//!
//! - pin_anchor — решение 579, этап 3 (A9, Н7): якорь вселенной — только закреплённый контракт (без поиска по тикеру);
//! - anchored_now — решение 638: то же для долгоживущих задач (владелец графа, отбор мелких пулов): якорь по настройкам
//!   СЕЙЧАС на каждом круге; у рыночного окружения — просто копия.
//!
//! decimals токенов, которых нет у рынка, вселенная читает сама (Tokens::decimals — ERC-20 decimals(), EIP-20:
//! https://eips.ethereum.org/EIPS/eip-20) окружением служб — своей очередью.
//! Кто вызывает: parts_universe.rs (сборка вселенной), pools/universe.rs (sync и anchor при старте службы),
//! venue_scan.rs (sync до проверки готовности), pools/{universe_attach, universe_meta}.rs (learn), pools/graph_owner.rs и
//! quote/shallow_build.rs (anchored_now).
//! От чего зависит: tokens.rs (Tokens — методы, список и карта decimals), core/types (Asset).
//! Настройки: нет (venue.quote_asset читает Tokens::usdt).

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use crate::core::types::Asset;

use super::ctx::Ctx;

use super::tokens::{Token, Tokens};

impl Tokens {
    /// Токены вселенной: монеты рыночного `market` (если есть) и `extra`; известные рынку decimals — сразу.
    /// Ошибок нет.
    pub fn universe(market: Option<&Tokens>, extra: &[Asset]) -> Tokens {
        let t = Tokens::default();
        t.sync(market, extra);
        t
    }

    /// Дозасев из рыночного `market` и `extra`: прежние токены вселенной остаются, повторы не добавляются (одна запись на
    /// адрес — как Tokens::set). Решение 638: сборка и замена списка — под одним замком записи (раньше чтение и запись
    /// шли порознь, и одновременный learn терялся). Ошибок нет.
    pub fn sync(&self, market: Option<&Tokens>, extra: &[Asset]) {
        // Все decimals, известные рынку (не только монет его списка: и промежуточных, и пулов), — копия под замком
        // чтения рынка; запись — в свою карту.
        if let Some(m) = market {
            let known: Vec<(Address, u8)> = m
                .decimals
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .map(|(a, d)| (*a, *d))
                .collect();
            for (a, d) in known {
                self.remember_decimals(a, d);
            }
        }
        // Порядок: рыночные первыми — usdt() вселенной находит тот же контракт расчётной монеты, что рынок.
        let first = market.map(|m| m.all()).unwrap_or_default();
        let given = extra.iter().filter_map(|a| a.contract.map(|address| Token { ticker: a.ticker.clone(), address }));
        let mut seen = HashSet::new();
        let mut s = self.list.write().unwrap_or_else(|p| p.into_inner());
        let own = std::mem::take(&mut s.tokens);
        s.tokens = first.into_iter().chain(given).chain(own).filter(|t| seen.insert(t.address)).collect();
        s.quote = None;
    }

    /// Решение 638: токены, увиденные вселенной (см. шапку). Новые — в конец списка; безымянный получает имя; известный
    /// тикер (рынка, якоря, прочитанный symbol()) остаётся. Принимает: токены (тикер — symbol() или полный адрес).
    /// Ошибок нет.
    pub fn learn(&self, extra: &[Asset]) {
        let mut fresh: HashMap<Address, &str> = HashMap::new();
        for a in extra {
            if let Some(c) = a.contract {
                fresh.entry(c).or_insert(a.ticker.as_str());
            }
        }
        let mut s = self.list.write().unwrap_or_else(|p| p.into_inner());
        for t in &mut s.tokens {
            if let Some(name) = fresh.remove(&t.address)
                && t.ticker == format!("{:#x}", t.address)
            {
                t.ticker = name.to_string();
            }
        }
        for address in extra.iter().filter_map(|a| a.contract) {
            if let Some(name) = fresh.remove(&address) {
                s.tokens.push(Token { ticker: name.to_string(), address });
            }
        }
    }
}

impl Tokens {
    /// Что делает: решение 579, этап 3 (A9, Н7) — у Tokens вселенной якорь только закреплённый: задан
    /// dex.settlement_contract площадки — usdt() вселенной отдаёт его без поиска по тикеру среди symbol() монет пулов
    /// (монета пула с тикером «USDT» якорем не станет). Не закреплён — прежнее правило (рыночные монеты первыми).
    /// Копия с якорем делается там, где берутся токены вселенной (universe_link.rs quoting_of — каждая котировка,
    /// pools/universe_pools.rs — сборка сеанса, universe_waves.rs, universe_ready.rs, venue_lenders.rs): смена
    /// dex.settlement_contract действует на лету, без перезапуска. Рыночный Tokens не меняется (Т11). Ошибок нет.
    pub fn pin_anchor(&self, ctx: &Ctx) -> Tokens {
        let mut t = self.clone();
        if let Some(a) = anchor(ctx).first().and_then(|a| a.contract) {
            t.anchor = Some(a);
        }
        t
    }

    /// Решение 638: копия для круга долгоживущей задачи реестра. Окружение вселенной (Ctx.universe) — якорь закреплённый,
    /// по настройкам сейчас: владелец графа живёт дольше сеанса, и смена dex.settlement_contract не должна оставить его на
    /// прежнем якоре; не закреплён — поиск по тикеру, как у pin_anchor. Рыночное окружение — просто копия. Ошибок нет.
    pub fn anchored_now(&self, ctx: &Ctx) -> Tokens {
        let mut t = self.clone();
        if ctx.universe {
            t.anchor = anchor(ctx).first().and_then(|a| a.contract);
        }
        t
    }
}

/// Якорь вселенной (см. шапку): [расчётная монета с закреплённым контрактом] или пусто. Ошибок нет.
pub fn anchor(ctx: &Ctx) -> Vec<Asset> {
    let Ok(ticker) = ctx.text("venue.quote_asset") else {
        return Vec::new();
    };
    let chain = ctx.text("dex.chain").ok();
    let pinned = crate::settings::evm_profiles::settlement_contract(
        &ctx.settings,
        ctx.place.id,
        chain.as_deref().unwrap_or(""),
        &ticker,
    );
    match pinned {
        Ok(Some(addr)) => vec![Asset {
            ticker,
            chain: None,
            contract: Some(addr),
        }],
        _ => Vec::new(),
    }
}

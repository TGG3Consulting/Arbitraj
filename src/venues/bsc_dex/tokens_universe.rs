//! Файл: venues/bsc_dex/tokens_universe.rs
//! Что делает: решение 563/572 (этап 2 DEX ↔ DEX, 4.1.3 и 4.1.4а проекта) — токены вселенной пулов сети: свой
//! экземпляр Tokens (рыночный Tokens не меняется, tokens.rs не правится):
//! - universe — список = монеты рыночного Tokens (засев, только чтение: копия списка и известных decimals) плюс
//!   переданные токены вселенной (якорь USD-монеты сети, монеты найденных пулов); все decimals, известные рынку
//!   (копия его карты, tokens.rs поле decimals pub(super)); usdt() вселенной находит якорь по
//!   тому же правилу, что рынок (тикер venue.quote_asset и закреплённый контракт сети), — якорь передаёт вызывающий;
//! - sync — дозасев: новые монеты и decimals рыночного Tokens после его смены подписки (без запросов к узлу);
//! - anchor — этап 2б: якорь вселенной в экземпляре без бирж (список рынка пуст — usdt() рынка не найдёт монету):
//!   закреплённый контракт расчётной монеты площадки (dex.settlement_contract, тикер venue.quote_asset — та же пара,
//!   что Tokens::usdt проверяет); не закреплён — якоря нет, usdt() вселенной отдаёт прежнюю причину «не задан»
//!   (циклы — сигналы с причиной, К15а). Курс через мост (dex_dex.bridged_usdt) — usd_anchor.rs этапа 5.
//!
//! - pin_anchor — решение 579, этап 3 (A9, Н7): якорь вселенной — только закреплённый контракт (без поиска по тикеру).
//!
//! decimals токенов, которых нет у рынка, вселенная читает сама (Tokens::decimals — ERC-20 decimals(), EIP-20:
//! https://eips.ethereum.org/EIPS/eip-20) окружением служб — своей очередью.
//! Кто вызывает: parts_universe.rs (сборка вселенной), pools/universe.rs (sync и anchor при старте службы),
//! pools/universe_attach.rs (токены подключённых пулов).
//! От чего зависит: tokens.rs (Tokens — только публичные методы), core/types (Asset).
//! Настройки: нет (venue.quote_asset читает Tokens::usdt).

use std::collections::HashSet;

use crate::core::types::Asset;

use super::ctx::Ctx;

use super::tokens::Tokens;

impl Tokens {
    /// Токены вселенной: монеты рыночного `market` (если есть) и `extra`; известные рынку decimals — сразу.
    /// Ошибок нет.
    pub fn universe(market: Option<&Tokens>, extra: &[Asset]) -> Tokens {
        let t = Tokens::default();
        t.sync(market, extra);
        t
    }

    /// Дозасев из рыночного `market` и `extra`: прежние токены вселенной остаются, повторы не добавляются (одна запись на
    /// адрес — как Tokens::set). Ошибок нет.
    pub fn sync(&self, market: Option<&Tokens>, extra: &[Asset]) {
        let mut seen = HashSet::new();
        let mut list: Vec<Asset> = Vec::new();
        let mut push = |ticker: String, address: alloy_primitives::Address| {
            if seen.insert(address) {
                list.push(Asset {
                    ticker,
                    chain: None,
                    contract: Some(address),
                });
            }
        };
        // Порядок: рыночные первыми — usdt() вселенной находит тот же контракт расчётной монеты, что рынок.
        for t in market.map(|m| m.all()).unwrap_or_default() {
            push(t.ticker, t.address);
        }
        for a in extra {
            if let Some(addr) = a.contract {
                push(a.ticker.clone(), addr);
            }
        }
        for t in self.all() {
            push(t.ticker, t.address);
        }
        // Все decimals, известные рынку (не только монет его списка: и промежуточных, и пулов), — копия под замком
        // чтения рынка; запись — в свою карту.
        if let Some(m) = market {
            let known: Vec<(alloy_primitives::Address, u8)> = m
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
        self.set(&list);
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

//! Файл: venues/bsc_dex/directory/view.rs
//! Что делает: справочник пулов для интерфейса (контракт pool_directory, решение 58): источник и подпись из настроек,
//! DEX индексатора, монеты, пулы с USDT/промежуточными (и с нативным BNB — «не поддержан», и из событий создания) с
//! итогом адаптера по каждому; пулы, найденные фабриками на своём узле, и итог поиска по фабрикам (решение 121, C3).
//! Решение 584, дополнение И: нативная строка, взятая проверкой (DEX с dex.v4_native_exec — directory/native_rows.rs),
//! показывает свой итог; без включателя — прежний статус и текст побайтно (ИИ1; запись multi_pair_2026-11-15).
//! Кто вызывает: mod.rs адаптера (pool_directory), tests.
//! От чего зависит: directory/mod.rs (Directory, Snap, is_relevant, is_native), core/types (directory.rs), ctx.rs.
//! Решение 295: строки развёртки многомонетных пулов (Snap.multi), ключ строки — pools/multi_pair.rs dir_key.
//! Настройки: index.api_url, index.network, index.attribution_text, index.attribution_url [bsc_dex].

use crate::core::types::{
    DirectoryPool, DirectoryStatus, DirectoryToken, FactoryScan, PoolDirectory,
};

use super::super::ctx::Ctx;
use super::super::pools::multi_pair::dir_key;
use super::gt_parse::IndexedPool;
use super::{Directory, is_native, is_relevant};

impl Directory {
    /// Справочник для интерфейса: источник, DEX, монеты, пулы с итогом. Принимает: источник, сеть, подпись
    /// (из настроек, может не быть). Ошибок нет.
    pub fn view(
        &self,
        source: Option<String>,
        network: Option<String>,
        attr: (Option<String>, Option<String>),
    ) -> PoolDirectory {
        self.view_with_native(source, network, attr, None)
    }

    /// Принимает источник, сеть, подпись и тикер нативной монеты. Возвращает справочник с причинами статуса.
    /// При отсутствии тикера использует общее название валюты сети. Ошибок нет.
    pub fn view_with_native(
        &self,
        source: Option<String>,
        network: Option<String>,
        attr: (Option<String>, Option<String>),
        native: Option<&str>,
    ) -> PoolDirectory {
        let unit = native.map(str::trim).filter(|s| !s.is_empty());
        let why = match unit {
            Some(ticker) => format!(
                "валюта пула — нативный {ticker} (адрес 0x0): такие пулы пока не поддержаны"
            ),
            None => "валюта пула — нативная монета сети (адрес 0x0): такие пулы пока не поддержаны"
                .into(),
        };
        let s = self.snap.read().unwrap_or_else(|p| p.into_inner());
        let mut tokens = Vec::new();
        let mut pools = Vec::new();
        for (addr, t) in &s.tokens {
            tokens.push(DirectoryToken {
                token: *addr,
                ticker: t.ticker.clone(),
                tried_at: t.tried_at,
                fetched_at: t.fetched_at,
                pages: t.pages,
                total: t.pools.len(),
                error: t.error.clone(),
                note: t.note.clone(),
            });
            let shown = |p: &&IndexedPool| is_relevant(*addr, p, &s.quotes) || is_native(*addr, p);
            let from_events = s.events.get(addr).map(|v| v.as_slice()).unwrap_or_default();
            let from_factory = s
                .factory
                .get(addr)
                .map(|v| v.as_slice())
                .unwrap_or_default();
            // Решение 295: развёрнутые пары многомонетных пулов; ключ строки — с парой у DEX в режиме dex.multi_pair
            // (multi_pair::dir_key), у прочих — строка пула, как до решения.
            let from_multi = s.multi.get(addr).map(|v| v.as_slice()).unwrap_or_default();
            let mut seen = std::collections::HashSet::new();
            let internal = from_events.iter().chain(from_factory).chain(from_multi);
            let all = t
                .pools
                .iter()
                .map(|p| (p, true))
                .chain(internal.map(|p| (p, false)));
            for (p, external) in all.filter(|(p, _)| shown(p)) {
                let bound = if external {
                    s.indexer_ids.scope(&p.dex_id)
                } else {
                    Ok(p.dex_id.as_str())
                };
                let id = bound.as_ref().copied().unwrap_or(&p.dex_id);
                let key = dir_key(&s.multi_dex, id, &p.pool, p.base, p.quote);
                if !seen.insert((key.clone(), bound.is_err().then_some(id))) {
                    continue;
                }
                let status = if let Err(why) = bound {
                    DirectoryStatus::NotConnected(why)
                // Решение 584, дополнение И (Н-И2): нативная строка, взятая проверкой (DEX с dex.v4_native_exec,
                // directory/native_rows.rs), показывает свой итог; не взятая — «не берётся» с причиной.
                } else if is_native(*addr, p) && !s.status.contains_key(&key) {
                    DirectoryStatus::Unsupported(why.clone())
                } else {
                    s.status
                        .get(&key)
                        .cloned()
                        .unwrap_or(DirectoryStatus::Unchecked)
                };
                pools.push(DirectoryPool {
                    token: *addr,
                    dex_id: id.to_string(),
                    pool: p.pool.clone(),
                    base: p.base,
                    quote: p.quote,
                    base_symbol: p.base_symbol.clone(),
                    quote_symbol: p.quote_symbol.clone(),
                    reserve_usd: p.reserve_usd,
                    status,
                });
            }
        }
        tokens.sort_by(|a, b| a.ticker.cmp(&b.ticker));
        PoolDirectory {
            source,
            network,
            attribution_text: attr.0,
            attribution_url: attr.1,
            dexes: s.dexes.clone(),
            dexes_at: s.dexes_at,
            tokens,
            pools,
            error: s.error.clone(),
            factory: factory_view(&s),
        }
    }
}

/// Итог поиска по фабрикам для интерфейса: сколько найденных фабриками пулов взято после проверки на узле
/// (по итогу в status). Ошибок нет.
fn factory_view(s: &super::Snap) -> FactoryScan {
    let mut v = s.factory_scan.clone();
    v.taken = s
        .factory
        .values()
        .flatten()
        .filter(|p| {
            let k = dir_key(&s.multi_dex, &p.dex_id, &p.pool, p.base, p.quote);
            s.status.get(&k) == Some(&DirectoryStatus::Taken)
        })
        .count();
    v
}

/// Справочник для интерфейса (контракт pool_directory) с источником и подписью из настроек. Ошибок нет.
pub fn snapshot(ctx: &Ctx) -> PoolDirectory {
    let attr = (
        ctx.text("index.attribution_text").ok(),
        ctx.text("index.attribution_url").ok(),
    );
    let source = ctx.text("index.api_url").ok();
    ctx.index.view_with_native(
        source,
        ctx.text("index.network").ok(),
        attr,
        ctx.text("dex.native_ticker").ok().as_deref(),
    )
}

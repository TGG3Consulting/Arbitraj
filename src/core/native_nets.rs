//! Файл: core/native_nets.rs
//! Что делает: решение 532 (шаг 7 плана сетей) — нативная монета в справочнике сетей биржи по каждой сети. Старая база
//! (живая база BSC): как раньше — только сеть по умолчанию (native.rs map: записи без сети, имя venue.bsc_network).
//! Решение 761: старая база — ещё и сети не по умолчанию (map: записи с сетью), как в новой.
//! Новая база: сети по умолчанию нет — запись нативной монеты биржи своей сети (Asset.chain = Some(сеть), core/net_chain.rs
//! tag; тикер dex.native_ticker площадки DEX этой сети, имя сети биржи venue.<сеть>_network, адреса нет) получает адрес
//! обёртки этой сети (dex.native_wrapped) — то же правило решения 62, что у BNB в старой базе, без «сети по умолчанию».
//! Правило записи одно (apply_in): native.rs apply — тот же вызов для записей без сети.
//! Кто вызывает: core/net_chain.rs (prepare), core/native.rs (apply), core/subscribe.rs (tickers, решение 534).
//! От чего зависит: core/native.rs (Native, current_in), core/chain.rs (dexes, tag_of_dex), gateway/own_nets.rs (name_of).
//! Настройки: dex.native_ticker, dex.native_wrapped (по площадке DEX сети); venue.<сеть>_network (по бирже).

use crate::core::types::{ChainId, CoinNetworkInfo, VenueId};
use crate::settings::read::At;

use super::engine::Core;
use super::native::Native;

/// Что делает: сопоставляет запись нативной монеты биржи сети `tag` с обёрткой: у записи «тикер нативной, имя сети
/// `net`, сеть записи `tag`, адреса нет» ставится адрес обёртки. Список не меняется, если имя сети не задано или у
/// биржи в этой сети уже есть монета с адресом обёртки (две монеты на одном адресе не склеиваются).
/// Принимает: справочник сетей биржи, имя сети у биржи (None — не задано), нативную монету, сеть записи (None — записи
/// без сети, старая база). Возвращает: список. Ошибок нет.
pub fn apply_in(
    mut list: Vec<CoinNetworkInfo>,
    net: Option<&str>,
    n: &Native,
    tag: Option<&ChainId>,
) -> Vec<CoinNetworkInfo> {
    let Some(net) = net else { return list };
    if list
        .iter()
        .any(|i| i.asset.chain.as_ref() == tag && i.asset.contract == Some(n.wrapped))
    {
        return list;
    }
    for i in list.iter_mut().filter(|i| {
        i.asset.ticker == n.ticker
            && i.network == net
            && i.asset.chain.as_ref() == tag
            && i.asset.contract.is_none()
    }) {
        i.asset.contract = Some(n.wrapped);
    }
    list
}

/// Что делает: нативная монета каждой сети площадок DEX реестра, кроме сети по умолчанию старой базы (шапка). Сеть площадки не прочитать,
/// нативная не задана или расходится, имя сети у биржи не задано — эта сеть без сопоставления (монета без адреса,
/// причина видна на экране «Монеты»). Принимает: ядро, биржу, справочник (после net_chain::tag). Возвращает: список.
/// Ошибок нет.
pub fn map(core: &Core, venue: &VenueId, mut list: Vec<CoinNetworkInfo>) -> Vec<CoinNetworkInfo> {
    let s = &core.inner.deps.settings;
    let at = At {
        venue: Some(&venue.0),
        coin: None,
    };
    let mut seen: Vec<ChainId> = vec![];
    for v in super::chain::dexes(core) {
        let Ok(Some(c)) = super::chain::tag_of_dex(core, &v) else {
            continue;
        };
        if seen.contains(&c) {
            continue;
        }
        seen.push(c.clone());
        let Some(n) = super::native::current_in(core, Some(&c)) else {
            continue;
        };
        let net = crate::gateway::own_nets::name_of(s, at, Some(&c)).ok();
        list = apply_in(list, net.as_deref(), &n, Some(&c));
    }
    list
}

/// Что делает: решение 534 — тикеры нативных монет всех сетей процесса (новая база: у каждой сети своя — BNB у BSC, ETH
/// у Base; подписка биржи держит один стакан на тикер, core/subscribe.rs). Принимает: ядро. Возвращает: тикеры без
/// повторов (сеть без dex.native_ticker / dex.native_wrapped — не даёт). Ошибок нет.
pub fn tickers(core: &Core) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for v in super::chain::dexes(core) {
        let Ok(Some(c)) = super::chain::tag_of_dex(core, &v) else {
            continue;
        };
        if let Some(n) = super::native::current_in(core, Some(&c))
            && !out.contains(&n.ticker)
        {
            out.push(n.ticker);
        }
    }
    out
}

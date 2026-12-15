//! Файл: core/chain_rec.rs
//! Что делает: решение 532 (шаг 7 плана сетей) — явная сеть записи в новой базе (решение 516 п. 9, 517 п. 3).
//! Старая база (живая база BSC, без метки storage/base_mark.rs): запись без сети (Asset.chain = None) — сеть по
//! умолчанию (bsc), все правила core/chain.rs прежние байт в байт. Новая база: сети по умолчанию нет — монета, сделка,
//! остаток, перевод, адрес и ключ области «DEX» несут сеть явно (Some(dex.chain) площадки DEX своей сети, как монеты
//! Base в процессе BSC + Base); запись без сети — ошибка с причиной (no_net), а не молчаливая «сеть по умолчанию»;
//! dex.default_chain не читается. Выбор площадки DEX без сети там, где это не запись (интерфейс кошельков, отчёты), —
//! sole: в новой базе — единственная площадка DEX процесса. Виды площадок сети (kinds_in, перенесено из chain.rs).
//! Сеть котируемой монеты события биржи без сети — quote_net (данные справочника сетей биржи).
//! Кто вызывает: core/chain.rs, core/net_cash.rs, core/net_chain.rs, core/venue_ticker.rs, api/wallets_dex.rs,
//! report/snap_dex.rs, report/cap_send.rs.
//! От чего зависит: settings/store.rs (legacy_base), core/chain.rs (dex_of).
//! Настройки: нет (метка базы — не настройка).

use crate::core::types::{Asset, ChainId, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::store::Store;

use super::engine::{Core, rd};

/// Что делает: старая база — запись без сети принадлежит сети по умолчанию (правила до решения 532). Ошибок нет.
pub fn legacy(s: &Store) -> bool {
    s.legacy_base()
}

/// Что делает: причина отказа записи без сети в новой базе. Ошибок нет.
pub fn no_net() -> String {
    "новая база: у записи нет сети — сети по умолчанию нет, сеть записи указывается явно (решение 532; 516 п. 9)"
        .into()
}

/// Что делает: площадка DEX для выбора без сети (интерфейс, отчёты — не запись): в старой базе — площадка сети по
/// умолчанию (chain::dex_of с None, как раньше); в новой базе — единственная площадка DEX процесса, площадок несколько
/// или нет — None. Принимает: хранилище, площадки DEX. Ошибок нет.
pub fn sole(s: &Store, dex: &[VenueId]) -> Option<VenueId> {
    if legacy(s) {
        return super::chain::dex_of(s, dex, None).ok();
    }
    match dex {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// Что делает: сеть котируемой монеты события биржи без адреса (venue_ticker::asset_back, после проверки «сеть одна»):
/// старая база или событие с сетью — сеть события как есть (None — сеть по умолчанию, как раньше); новая база и событие
/// без сети — единственная сеть записей этой монеты с адресом в справочнике сетей биржи (данные биржи, не умолчание);
/// таких записей нет — None (монета остаётся как есть, сверка — по хешу). Принимает: ядро, биржу, монету события.
/// Ошибок нет.
pub fn quote_net(core: &Core, venue: &VenueId, a: &Asset) -> Option<Option<ChainId>> {
    if a.chain.is_some() || legacy(&core.inner.deps.settings) {
        return Some(a.chain.clone());
    }
    let nets = rd(&core.inner.networks);
    let rows = nets.get(venue)?;
    rows.iter()
        .find(|i| i.asset.ticker == a.ticker && i.asset.contract.is_some())
        .and_then(|i| i.asset.chain.clone())
        .map(Some)
}

/// Что делает: виды площадок реестра для сети `tag` (решение 430): все биржи и площадки DEX только этой сети (налог
/// перевода монеты — по проверкам DEX её сети). Одна площадка DEX и сеть по умолчанию — реестр как есть, без чтения
/// настроек (только старая база; в новой у монеты без сети DEX нет). Принимает: ядро, сеть (канонический вид).
/// Возвращает: (площадка, вид). Ошибок нет: DEX, чью сеть не прочитать, не входит.
pub fn kinds_in(core: &Core, tag: Option<&ChainId>) -> Vec<(VenueId, VenueKind)> {
    let kinds = rd(&core.inner.kinds).clone();
    let dex = kinds.iter().filter(|(_, k)| *k == VenueKind::Dex).count();
    if dex == 1 && tag.is_none() && legacy(&core.inner.deps.settings) {
        return kinds;
    }
    kinds
        .into_iter()
        .filter(|(v, k)| {
            *k != VenueKind::Dex
                || super::chain::tag_of_dex(core, v).is_ok_and(|t| t.as_ref() == tag)
        })
        .collect()
}

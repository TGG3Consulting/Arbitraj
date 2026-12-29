//! Файл: core/cex_net.rs
//! Что делает: решение 533 (шаг 8 плана сетей; решение 516 п. 6) — сеть денег биржа ↔ биржа: валюта сети переводится
//! по сети своего бота, а не всегда по BSC.
//! Направление биржа ↔ биржа — сеть монеты (Asset.chain; монета принадлежит боту той сети, чья запись справочника сетей
//! биржи её дала, решение 532). Решение 770 (С7): и на старой базе (без метки storage/base_mark.rs); у монеты BSC сети в
//! записи нет — сеть по умолчанию (None), как раньше. Новая база: монета без сети — отказ с причиной.
//! Перевод сделки (возврат выручки, куски, «Перегнать», расчёт возврата, поиск вывода) — of_deal: новая база — сеть
//! монеты; старая — Deal.cash_net, записанная при открытии (keep), поля нет — сделка прежней сборки: сеть по умолчанию.
//! Перевод без монеты на старой базе — сеть по умолчанию, на новой — сеть явная: перевод
//! (перегон «отдельно», ручной перевод «Перевести») — сеть процесса, чья валюта (dex.net_currency) = venue.quote_asset
//! обеих бирж; такая сеть одна — она; нет или несколько — отказ с причиной.
//! Имя сети у биржи — дальше по сети: transfers::network (запись справочника сетей биржи этой сети, иначе
//! venue.<сеть>_network, gateway/own_nets.rs). Ни одна сеть не особенная: списков сетей и валют нет.
//! Решение 534: перевод без монеты между биржами с аккаунтом одной сети (venue.account_chain, cex_account.rs) — по ней.
//! Кто вызывает: cash_chain.rs (route, of_dir), net_cash.rs (of_venue), cash_return*.rs, cash_transfer*.rs,
//! coin_group_flush.rs, manual_price.rs, ledger.rs и manual_return.rs (keep).
//! От чего зависит: chain_rec.rs (метка базы), chain.rs (площадки DEX, dex.chain), settings/net_currency.rs.
//! Настройки: venue.quote_asset (по бирже), dex.chain и dex.net_currency (по площадке DEX) — только чтение.

use crate::core::types::{ChainId, Direction, VenueId};
use crate::settings::net_currency;
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::settings::store::Store;

use super::deal::Deal;
use super::engine::Core;

/// Чей перевод биржа ↔ биржа: монеты (направление, сделка — её сеть) или без монеты.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own<'a> {
    /// Направление (сеть монеты, Asset.chain) или сделка (of_deal).
    Coin(Option<&'a ChainId>),
    /// Перевод без монеты: перегон «отдельно», ручной перевод.
    Free,
}

/// Что делает: сеть денег биржа ↔ биржа. Принимает: ядро, чей перевод, отправителя, получателя. Возвращает: тег сети
/// (None — сеть по умолчанию старой базы). Ошибки: новая база — монета без сети; сеть без монеты не определена (by_cash).
pub fn of(core: &Core, own: Own, from: &VenueId, to: &VenueId) -> Result<Option<ChainId>, String> {
    match own {
        Own::Coin(c) => of_coin(&core.inner.deps.settings, c),
        Own::Free => by_cash(core, &[from, to]),
    }
}

/// Что делает: сеть денег направления биржа ↔ биржа по сети монеты. Принимает: хранилище, сеть монеты.
/// Возвращает: сеть монеты; у монеты сети нет: старая база — None (сеть по умолчанию). Ошибки: новая база и у монеты нет
/// сети.
pub fn of_coin(s: &Store, coin: Option<&ChainId>) -> Result<Option<ChainId>, String> {
    match coin {
        Some(c) => Ok(Some(c.clone())),
        None if super::chain_rec::legacy(s) => Ok(None),
        None => Err(format!(
            "биржа ↔ биржа: у монеты нет сети — сеть перевода не определена ({})",
            super::chain_rec::no_net()
        )),
    }
}

/// Что делает: сеть денег сделки биржа ↔ биржа — от возврата до поиска вывода. Новая база — сеть монеты; старая —
/// Deal.cash_net; поля нет (сделка открыта прежней сборкой или у монеты сети нет) — None: сеть по умолчанию, по которой
/// прежняя сборка отправила вывод. Принимает: хранилище, сделку. Ошибок нет.
pub fn of_deal<'a>(s: &Store, d: &'a Deal) -> Option<&'a ChainId> {
    if super::chain_rec::legacy(s) { d.cash_net.as_ref() } else { d.direction.asset.chain.as_ref() }
}

/// Что делает: сеть денег для записи в новую сделку (Deal.cash_net). Пишется у каждой новой сделки старой базы, где у монеты
/// указана сеть: и у биржа → DEX — монету могут перегнать и продать на третьей бирже, и деньги поедут биржа → биржа.
/// Новая база и монета без сети (BSC) — None: запись прежняя. Круг DEX ↔ DEX (площадка одна) — None: перевода денег у него
/// нет. Только память. Принимает: хранилище, направление. Ошибок нет.
pub fn keep(s: &Store, d: &Direction) -> Option<ChainId> {
    let kept = d.buy_on != d.sell_on && super::chain_rec::legacy(s);
    d.asset.chain.clone().filter(|_| kept)
}

/// Что делает: сеть перевода без монеты — сеть процесса, чья валюта равна venue.quote_asset всех бирж `venues`.
/// Принимает: ядро, биржи. Возвращает: старая база — None (как раньше); новая — Some(сеть). Ошибки: валюта бирж не
/// задана или разная; сети с этой валютой нет; таких сетей несколько (сеть перевода без монеты не выбрать).
pub fn by_cash(core: &Core, venues: &[&VenueId]) -> Result<Option<ChainId>, String> {
    let s = &core.inner.deps.settings;
    if super::chain_rec::legacy(s) {
        return Ok(None);
    }
    let cash = quote_of(s, venues)?;
    // Решение 534 (517 п. 7): аккаунты бирж привязаны к сети (venue.account_chain) — перевод по сети аккаунтов.
    if let Some(r) = super::cex_account::free(core, venues, &cash) {
        return r;
    }
    let hit: Vec<ChainId> = nets(core)
        .into_iter()
        .filter(|(_, d)| net_currency::of(s, &d.0).is_ok_and(|n| n == cash))
        .map(|(c, _)| c)
        .collect();
    match hit.as_slice() {
        [one] => Ok(Some(one.clone())),
        [] => Err(format!(
            "перевод {cash} без сделки: ни у одной сети процесса валюта сети не {cash} (dex.net_currency) — сеть перевода не определена (решение 533)"
        )),
        many => Err(format!(
            "перевод {cash} без сделки: валюта {cash} у нескольких сетей процесса ({}) — сеть перевода не выбрать (решение 533)",
            many.iter()
                .map(|c| c.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Что делает: валюта сети биржи (net_cash::of_venue у биржи) в новой базе — её venue.quote_asset, если это валюта
/// хотя бы одной сети процесса (у биржи нет своей вкладки сети). Принимает: ядро, биржу. Возвращает: тикер.
/// Ошибки: venue.quote_asset не задана; ни у одной сети процесса такой валюты нет.
pub fn cash_of(core: &Core, v: &VenueId) -> Result<String, String> {
    let s = &core.inner.deps.settings;
    let cash = quote_of(s, &[v])?;
    if nets(core)
        .iter()
        .any(|(_, d)| net_currency::of(s, &d.0).is_ok_and(|n| n == cash))
    {
        return Ok(cash);
    }
    Err(format!(
        "{}: валюта площадки {cash} — не валюта ни одной сети процесса (dex.net_currency) — бот этой биржи не торгует",
        v.0
    ))
}

/// Что делает: общая котируемая монета бирж (venue.quote_asset). Принимает: хранилище, биржи. Ошибки: не задана или
/// у бирж разная (конвертаций нет, решение 516).
fn quote_of(s: &Store, venues: &[&VenueId]) -> Result<String, String> {
    let mut cash: Option<String> = None;
    for v in venues {
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        let q = crate::settings::venue_quotes::base(s, at).map_err(|e| e.message)?;
        match &cash {
            Some(c) if *c != q => {
                return Err(format!(
                    "разные валюты площадок ({c}, {q}) — конвертаций между валютами нет (решение 516)"
                ));
            }
            _ => cash = Some(q),
        }
    }
    cash.ok_or_else(|| "площадок перевода нет".to_string())
}

/// Что делает: сети процесса — (dex.chain, площадка DEX) по реестру шлюза (chain::dexes); реестр пуст (ядро на
/// записанных данных) — площадки DEX с заданной валютой сети (своя вкладка, как net_cash::dex_of_tag). Площадка, чью
/// сеть не прочитать, не входит. Принимает: ядро. Ошибок нет.
fn nets(core: &Core) -> Vec<(ChainId, VenueId)> {
    let s = &core.inner.deps.settings;
    let mut dex = super::chain::dexes(core);
    if dex.is_empty() {
        dex = s
            .all()
            .into_iter()
            .filter_map(|(n, sc, _)| match sc {
                Scope::Venue(v) if n == net_currency::KEY => Some(VenueId(v)),
                _ => None,
            })
            .collect();
        dex.sort_by(|a, b| a.0.cmp(&b.0));
        dex.dedup();
    }
    dex.into_iter()
        .filter_map(|v| super::chain::chain_at(s, &v).ok().map(|c| (c, v)))
        .collect()
}

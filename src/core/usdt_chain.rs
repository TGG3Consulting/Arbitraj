//! Файл: core/usdt_chain.rs
//! Что делает: одно правило сети USDT возврата (живой бот 29.11.2026, сборка 087153750: все направления биржа → биржа
//! по USDC сети Base отказаны «ни одна биржа не сообщила адрес котируемой монеты (USDT) в сети base» — расчёт брал
//! USDT в сети монеты, а возврат биржа → биржа идёт в сети по умолчанию). Сторона DEX задаёт сеть возврата (USDT —
//! токен пула и кошелька DEX этой сети); биржа ↔ биржа — сеть по умолчанию (None), какой бы ни была сеть монеты.
//! Кто вызывает: usdt_return.rs (route_asset — сеть самого перегона), dirctx.rs (USDT направления и сеть возврата
//! USDT у B для комиссии возврата), uncapped_recompute_ctx.rs (by_kinds — пересчёт без ядра).
//! От чего зависит: daily_venue.rs (is_dex), chain.rs (tag_of_dex), transfers.rs (network — имя сети вывода площадки).
//! Настройки: нет (через chain.rs — dex.chain, dex.default_chain; через transfers.rs — venue.bsc_network).

use crate::core::types::{Asset, ChainId, Direction, VenueId};

use super::engine::Core;

/// Что делает: сеть перегона USDT с `from` на `to`. Принимает: ядро, отправителя, получателя. Возвращает: (площадка,
/// по которой берётся адрес USDT и сеть — получатель-DEX, иначе отправитель; тег сети: у стороны DEX — её сеть, биржа ↔
/// биржа — None, сеть по умолчанию). Ошибки: сеть площадки DEX не определена (chain::tag_of_dex).
pub fn route(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
) -> Result<(VenueId, Option<ChainId>), String> {
    let from_dex = super::daily_venue::is_dex(core, &from.0);
    let to_dex = super::daily_venue::is_dex(core, &to.0);
    let network = if to_dex { to } else { from };
    let tag = if from_dex || to_dex {
        super::chain::tag_of_dex(core, network)?
    } else {
        CEX_CEX
    };
    Ok((network.clone(), tag))
}

/// Сеть денег биржа ↔ биржа — сеть по умолчанию, какой бы ни была сеть монеты (route; пересчёт без ядра —
/// uncapped_recompute_ctx.rs).
pub const CEX_CEX: Option<ChainId> = None;

/// Что делает: то же правило без ядра, по видам сторон (пересчёт «без потолка», где ядра нет). Принимает: есть ли сторона
/// DEX, сеть монеты. Возвращает: тег сети денег (сторона DEX — сеть монеты, иначе CEX_CEX). Ошибок нет.
pub fn by_kinds(any_dex: bool, coin: Option<&ChainId>) -> Option<ChainId> {
    if any_dex { coin.cloned() } else { CEX_CEX }
}

/// Что делает: сеть USDT направления (DirCtx.usdt). Есть сторона DEX — сеть монеты (USDT — токен пула DEX этой сети;
/// как раньше). Обе стороны — биржи — сеть возврата выручки B → A (route; сеть по умолчанию), а не сеть монеты: монета
/// идёт по Base, деньги возвращаются тем же путём, что и перегон. Принимает: ядро, направление. Возвращает: тег сети.
/// Ошибки: как у route.
pub fn of_dir(core: &Core, dir: &Direction) -> Result<Option<ChainId>, String> {
    let dex = super::daily_venue::is_dex(core, &dir.buy_on.0)
        || super::daily_venue::is_dex(core, &dir.sell_on.0);
    if dex {
        return Ok(dir.asset.chain.clone());
    }
    Ok(route(core, &dir.sell_on, &dir.buy_on)?.1)
}

/// Что делает: имя сети возврата USDT у B (запись справочника сетей для комиссии возврата, DirCtx.usdt_b). USDT в сети
/// монеты (BSC, направления с DEX) — имя сети монеты у B `net_b`, как раньше; USDT в другой сети (биржа ↔ биржа по
/// монете Base) — имя сети вывода USDT у B так же, как его берёт сам перегон (transfers::network). Принимает: ядро,
/// направление, USDT направления, имя сети монеты у B. Возвращает: имя сети. Ошибки: у B нет имени сети USDT.
pub fn return_net(
    core: &Core,
    dir: &Direction,
    usdt: &Asset,
    net_b: &str,
) -> Result<String, String> {
    if usdt.chain == dir.asset.chain {
        return Ok(net_b.to_owned());
    }
    super::transfers::network(core, usdt, &dir.sell_on)
}

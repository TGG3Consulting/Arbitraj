//! Файл: core/cash_chain.rs
//! Что делает: одно правило сети USDT возврата (живой бот 29.11.2026, сборка 087153750: все направления биржа → биржа
//! по USDC сети Base отказаны «ни одна биржа не сообщила адрес котируемой монеты (USDT) в сети base» — расчёт брал
//! USDT в сети монеты, а возврат биржа → биржа идёт в сети по умолчанию). Сторона DEX задаёт сеть возврата (USDT —
//! токен пула и кошелька DEX этой сети); биржа ↔ биржа — сеть монеты (решение 533, core/cex_net.rs; с решения 770 — и на
//! старой базе: у монеты BSC сети в записи нет — сеть по умолчанию, как раньше; у перевода без монеты на старой базе —
//! сеть по умолчанию, на новой — сеть по валюте бирж).
//! Кто вызывает: cash_return.rs (route_asset — сеть самого перегона), dirctx.rs (USDT направления и сеть возврата
//! USDT у B для комиссии возврата), uncapped_recompute_ctx.rs и replay/ctx.rs (by_coin — пересчёт без ядра).
//! От чего зависит: daily_venue.rs (is_dex), chain.rs (tag_of_dex), cex_net.rs (биржа ↔ биржа), transfers.rs (network —
//! имя сети вывода площадки).
//! Настройки: нет (через chain.rs — dex.chain, dex.default_chain; через cex_net.rs — venue.quote_asset,
//! dex.net_currency; через transfers.rs — venue.bsc_network и venue.<сеть>_network).

use crate::core::types::{Asset, ChainId, Direction, VenueId};

use super::cex_net::Own;
use super::deal::Deal;
use super::engine::Core;

/// Что делает: сеть перегона USDT с `from` на `to`. Принимает: ядро, отправителя, получателя, чей перевод (монета
/// направления или без монеты — для биржа ↔ биржа, решение 533). Возвращает: (площадка, по которой берётся адрес USDT и
/// сеть — получатель-DEX, иначе отправитель; тег сети: у стороны DEX — её сеть, биржа ↔ биржа — cex_net::of: сеть
/// монеты, у перевода без монеты на старой базе — None). Ошибки: сеть площадки DEX не определена (chain::tag_of_dex); биржа ↔ биржа
/// в новой базе — сеть не определена (cex_net.rs).
pub fn route(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    own: Own,
) -> Result<(VenueId, Option<ChainId>), String> {
    let from_dex = super::daily_venue::is_dex(core, &from.0);
    let to_dex = super::daily_venue::is_dex(core, &to.0);
    let network = if to_dex { to } else { from };
    let tag = if from_dex || to_dex {
        super::chain::tag_of_dex(core, network)?
    } else {
        super::cex_net::of(core, own, from, to)?
    };
    Ok((network.clone(), tag))
}

/// Что делает: то же правило без ядра (пересчёт «без потолка» и прогон): сеть денег — сеть монеты, и со стороной DEX, и
/// биржа ↔ биржа (решение 770, С7: и на старой базе). Принимает: сеть монеты. Возвращает: тег; None — монета без сети:
/// сеть по умолчанию. Ошибок нет.
pub fn by_coin(coin: Option<&ChainId>) -> Option<ChainId> {
    coin.cloned()
}

/// Что делает: сеть USDT направления (DirCtx.usdt). Есть сторона DEX — сеть монеты (USDT — токен пула DEX этой сети;
/// как раньше). Обе стороны — биржи — сеть возврата выручки B → A (route с монетой направления) — сеть монеты (решение 533;
/// с решения 770 — и на старой базе; монета без сети — сеть по умолчанию). Принимает: ядро, направление. Возвращает: тег сети. Ошибки: как у route.
pub fn of_dir(core: &Core, dir: &Direction) -> Result<Option<ChainId>, String> {
    let dex = super::daily_venue::is_dex(core, &dir.buy_on.0)
        || super::daily_venue::is_dex(core, &dir.sell_on.0);
    if dex {
        return Ok(dir.asset.chain.clone());
    }
    let own = Own::Coin(dir.asset.chain.as_ref());
    Ok(route(core, &dir.sell_on, &dir.buy_on, own)?.1)
}

/// Что делает: сеть денег сделки (решение 770): сторона DEX — сеть монеты; биржа ↔ биржа — cex_net::of_deal (у сделки прежней
/// сборки — сеть по умолчанию). Принимает: ядро, сделку. Возвращает: тег сети. Ошибки: как у of_dir.
pub fn of_deal(core: &Core, d: &Deal) -> Result<Option<ChainId>, String> {
    let dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
    if dex(&d.direction.buy_on) || dex(&d.direction.sell_on) {
        return of_dir(core, &d.direction);
    }
    Ok(super::cex_net::of_deal(&core.inner.deps.settings, d).cloned())
}

/// Что делает: имя сети возврата USDT у B (запись справочника сетей для комиссии возврата, DirCtx.usdt_b). USDT в сети
/// монеты — имя сети монеты у B `net_b`, как раньше; USDT в другой сети — имя сети вывода USDT у B так же, как его берёт сам перегон (transfers::network). Принимает: ядро,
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

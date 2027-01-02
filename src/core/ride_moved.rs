//! Файл: core/ride_moved.rs
//! Что делает: решение 712 — монеты своих сделок, которые «Перегон» везёт на площадку продажи новой сделки (или уже привёз),
//! тоже продадутся там раньше неё. Раньше расчёт продажи вычитал только сделки, у которых эта площадка — по плану (ride_quote.rs).
//! Живой случай 26.12.2026 (ARTX, BingX → DEX, 10:08:27): 8721 монета сделки BingX → Bitget ехала на тот же DEX полторы минуты и
//! через 6 с сбила цену: 0,1128 вместо 0,1156.
//! - moved — сделка не на своём обычном пути (его считает ride_ahead.rs), а монеты едут на площадку или уже там;
//! - hung — без движения дольше transfer.max_time_s площадки: не считается, как сосед перегона (682);
//! - ahead — их количество в единицах этой площадки: те же единицы, что у соседей перегона (return_depth.rs units, решение 682).
//!
//! Только память: новых запросов перед ордером нет. Единицы не подтверждены — отказ расчёта, как у обычных идущих сделок.
//! Кто вызывает: ride_quote.rs (sell_ahead), return_depth.rs (hung). От чего зависит: coin_ride.rs (Ride), return_depth.rs, coin_account.rs, engine.rs.
//! Настройки: transfer.max_time_s (по площадке продажи и монете); включатель докупки — coin_ride.rs.

use rust_decimal::Decimal;

use crate::core::types::{Asset, Direction, VenueId};
use crate::settings::read::At;

use super::coin_ride::Ride;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::return_depth::{Rider, units};

/// Продаст ли сделка на `to`, хотя это не её обычный путь. Ошибок нет.
pub fn moved(x: &Deal, to: &VenueId) -> bool {
    let plan = &x.direction;
    let ordinary = plan.sell_on == *to && (x.at == plan.buy_on || x.at == *to);
    if ordinary || x.qty <= Decimal::ZERO || !matches!(x.step, Step::Transfer | Step::Selling | Step::Stuck) {
        return false;
    }
    if x.at != *to {
        return x.transit_to.as_ref() == Some(to);
    }
    // На своей площадке покупки монеты продадутся, только если их привёз назад перегон: ещё не уехавшие здесь не продаются.
    x.transit_to.is_none() && (x.at != plan.buy_on || (x.relays > 0 && x.step != Step::Transfer))
}

/// Что делает: правило «зависла» для площадки — сделка без движения дольше transfer.max_time_s (по площадке и монете) цену другим не
/// занижает; одно для соседей перегона (682) и для новых сделок (712). Не задана — срока нет. Возвращает: проверку сделки. Ошибок нет.
pub(super) fn hung(core: &Core, to: &VenueId, a: &Asset) -> impl Fn(&Deal) -> bool + use<> {
    let coin = super::coin_key::scope_id(a);
    let at = At { venue: Some(&to.0), coin: Some(&coin) };
    let max = core.inner.deps.settings.integer("transfer.max_time_s", at).ok();
    let now = chrono::Utc::now();
    move |d| max.is_some_and(|m| (now - d.updated_at).num_seconds().max(0) as u64 > m)
}

/// Что делает: сколько монет привезённых и едущих сюда сделок (шапка) продастся раньше новой. Принимает: ядро, идущие сделки групп
/// монеты, направление. Возвращает: количество в единицах площадки продажи. Ошибки: единицы не подтверждены.
pub(super) fn ahead(core: &Core, rides: &[Ride], d: &Direction) -> Result<Decimal, String> {
    let to = &d.sell_on;
    let old = hung(core, to, &d.asset);
    let list: Vec<Rider> = {
        let deals = lk(&core.inner.deals);
        let all = rides.iter().filter_map(|r| deals.get(&r.deal_id));
        // Решение 770: у биржи впереди только те, что продадутся в той же паре.
        all.filter(|x| moved(x, to) && !old(x) && super::coin_ride::same_pair(&super::deal_cash::pair_at(x, to), &d.sell_cash))
            .map(|x| Rider { id: x.id.clone(), at: x.at.clone(), asset: x.asset_at(to).clone(), qty: x.qty, cash: d.sell_cash.clone() })
            .collect()
    };
    let key = super::coin_account::key(to, &d.asset);
    let same = |r: &&Rider| super::coin_account::key(to, &r.asset) == key;
    list.iter().filter(same).map(|r| units(core, r, to)).sum()
}

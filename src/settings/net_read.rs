//! Файл: settings/net_read.rs
//! Что делает: решение 534 (шаг 9 плана сетей; решение 516 п. 1, 517 п. 6) — чтение лимитов сети: у каждой сети свои
//! money.* и risk.* (NET_LIMITS), значение — на вкладке сети (область «площадка» площадки DEX сети), в валюте сети.
//! Новая база (метка storage/base_mark.rs): значение направления «площадка + тип» → площадки (как раньше) → **вкладки
//! сети** → всей системы. Значение «вся система» — одно число, которое каждая сеть применяет к себе отдельно, в своей
//! валюте; между сетями ничего не складывается. Старая база (живая база BSC): ровно прежнее чтение
//! (Store::decimal_dir / resolve_dir) — вкладка сети не читается, лишних операций нет (сеть не ищется).
//! Площадку DEX сети находит ядро (core/net_limits.rs) и передаёт её лениво — только когда до шага сети дошло.
//! Кто вызывает: core/limits_parts.rs, core/venue_dir.rs (thresholds_net), core/day_pair.rs, core/drawdown_cfg.rs,
//! core/cycle_plan.rs, core/risk_ready.rs, core/daily_net.rs, core/daily_limit.rs.
//! От чего зависит: settings/store.rs (get_exact, legacy_base), settings/venue_dir.rs (VenueDir, decimal_dir),
//! settings/read.rs (At).
//! Настройки: NET_LIMITS — только чтение.

use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::gateway::errors::{ErrorCode, GatewayError};

use super::read::At;
use super::scope::Scope;
use super::store::Store;
use super::venue_dir::VenueDir;

/// Лимиты сети: в новой базе у каждой сети свои (шаг «вкладка сети» в цепочке чтения). Это список настроек, не сетей.
pub const NET_LIMITS: &[&str] = &[
    "money.min_profit_usd",
    "money.min_profit_pct",
    "money.max_per_trade_usd",
    "money.max_per_coin_usd",
    "money.max_in_transit_usd",
    "risk.max_daily_loss_usd",
    "risk.drawdown_pct",
    "risk.drawdown_max_usd",
    "risk.max_daily_loss_total_usd",
];

/// Что делает: лимит ли это сети (NET_LIMITS). Ошибок нет.
pub fn is_net_limit(name: &str) -> bool {
    NET_LIMITS.contains(&name)
}

impl Store {
    /// Что делает: действующее значение лимита сети. Старая база — ровно resolve_dir(name, vd, venue, None); новая —
    /// направление → площадка → вкладка сети (`net` — площадка DEX сети, вызывается лениво) → вся система.
    /// Принимает: имя, пару (None — нет), площадку (None — шаг площадки пропускается), площадку DEX сети.
    /// Возвращает: значение или None — не задано нигде.
    pub fn resolve_net(
        &self,
        name: &str,
        vd: Option<VenueDir>,
        venue: Option<&str>,
        net: impl FnOnce() -> Option<String>,
    ) -> Option<Value> {
        if self.legacy_base() {
            return self.resolve_dir(name, vd, venue, None);
        }
        vd.and_then(|p| self.get_exact(name, &p.scope()))
            .or_else(|| venue.and_then(|v| self.get_exact(name, &Scope::Venue(v.into()))))
            .or_else(|| net().and_then(|n| self.get_exact(name, &Scope::Venue(n))))
            .or_else(|| self.get_exact(name, &Scope::Global))
    }

    /// Что делает: десятичный лимит сети. Старая база — ровно decimal_dir(name, vd, at) (те же значение и ошибки);
    /// новая — цепочка resolve_net (монета в лимитах сети не участвует). Принимает: имя, пару, прежнюю область
    /// (площадка), площадку DEX сети (лениво). Ошибки: NotConfigured — не задано нигде; Internal — неверный вид.
    pub fn decimal_net(
        &self,
        name: &str,
        vd: Option<VenueDir>,
        at: At,
        net: impl FnOnce() -> Option<String>,
    ) -> Result<Decimal, GatewayError> {
        if self.legacy_base() {
            return self.decimal_dir(name, vd, at);
        }
        let v = self.resolve_net(name, vd, at.venue, net).ok_or_else(|| {
            GatewayError::not_set(
                None,
                name,
                format!(
                    "Не задана настройка {name} — ни у направления, ни у площадки, ни на вкладке сети, ни у всей \
                     системы — задайте её в интерфейсе"
                ),
            )
        })?;
        v.as_str()
            .and_then(|s| Decimal::from_str(s).ok())
            .ok_or_else(|| {
                GatewayError::new(
                    ErrorCode::Internal,
                    None,
                    format!("Настройка {name} хранится в неверном виде"),
                )
            })
    }
}

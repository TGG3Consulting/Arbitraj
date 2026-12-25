//! Файл: core/proceeds_cfg.rs
//! Что делает: решение 571 — настройки обмена выручки площадки (вынесено из proceeds_convert.rs): dex_dex.proceeds_token
//! «ТИКЕР адрес» (тикер USDT или USDC, адрес токена сети), dex_dex.convert_gas_max_pct, exec.dex_slippage_pct; и слежение
//! за их сменой — флаг «новое» обмена (proceeds_convert::touch).
//! Кто вызывает: core/proceeds_convert.rs (after), core/proceeds_deal.rs (проверка «валюта та же» до подачи),
//! core/cycle_watch.rs (watch).
//! От чего зависит: settings, deps.rs (поток изменений настроек), proceeds_convert.rs (touch).
//! Настройки: dex_dex.proceeds_token, dex_dex.convert_gas_max_pct, exec.dex_slippage_pct [площадка DEX].

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::settings::read::At;

use super::engine::Core;

/// Настройки, смена которых ставит флаг «новое».
const WATCHED: [&str; 3] = ["dex_dex.proceeds_token", "dex_dex.convert_gas_max_pct", "exec.dex_slippage_pct"];

/// Настройки обмена площадки.
#[derive(Debug, Clone)]
pub struct Cfg {
    pub ticker: String,
    pub token: Address,
    pub gas_max_pct: Decimal,
    pub slip_pct: Decimal,
}

/// Что делает: читает настройки обмена. Принимает: ядро, площадку. Ошибки: причина (не задана валюта выручки / доля /
/// допуск / неверный формат «ТИКЕР адрес»).
pub fn cfg(core: &Core, v: &VenueId) -> Result<Cfg, String> {
    let s = &core.inner.deps.settings.circle(); // решение 667: допуск — сначала пара «DEX ↔ DEX»
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let t = s
        .text("dex_dex.proceeds_token", at)
        .map_err(|_| "не задана валюта выручки (dex_dex.proceeds_token)")?;
    let mut it = t.split_whitespace();
    let (Some(ticker), Some(addr), None) = (it.next(), it.next(), it.next()) else {
        return Err(format!("dex_dex.proceeds_token «{t}»: нужно «ТИКЕР адрес»"));
    };
    if ticker != "USDT" && ticker != "USDC" {
        return Err(format!(
            "dex_dex.proceeds_token: тикер {ticker} — только USDT или USDC"
        ));
    }
    let token = addr
        .parse()
        .map_err(|e| format!("dex_dex.proceeds_token: адрес {addr}: {e}"))?;
    let gas_max_pct = s
        .decimal("dex_dex.convert_gas_max_pct", at)
        .map_err(|e| e.message)?;
    let slip_pct = s
        .decimal("exec.dex_slippage_pct", at)
        .map_err(|e| e.message)?;
    Ok(Cfg {
        ticker: ticker.to_string(),
        token,
        gas_max_pct,
        slip_pct,
    })
}

/// Что делает: следит за сменой настроек обмена площадки — флаг «новое». Принимает: ядро, площадку. Ошибок нет.
pub async fn watch(core: Core, v: VenueId) {
    let mut rx = core.inner.deps.changes.subscribe();
    loop {
        match rx.recv().await {
            Ok(c) if WATCHED.contains(&c.name.as_str()) => super::proceeds_convert::touch(&core, &v),
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => super::proceeds_convert::touch(&core, &v),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
    }
}

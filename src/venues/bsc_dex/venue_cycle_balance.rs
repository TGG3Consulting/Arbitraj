//! Файл: venues/bsc_dex/venue_cycle_balance.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §3, Р6, Б5; таблица cc 9, 10, Р3-Б3) — метод шлюза
//! Venue::cycle_balance для DEX ↔ DEX: баланс кошелька окружения площадки по ключу монеты:
//! - адрес контракта «0x…» (ключ ядра core/venue_ticker.rs balance_key) — ERC-20 balanceOf; decimals — Tokens вселенной
//!   (монета не обязана быть в списке рынка: база круга — любая монета вселенной; рыночный balance() её не знает);
//! - тикер газа dex.gas_ticker — eth_getBalance.
//!
//! Прочитанный остаток токена — в кассу (place_cash.rs note): касса знает свежий остаток после обмена выручки.
//! balance() / balances() CEX ↔ DEX не меняются (под сторожем Т8).
//! Кто вызывает: venue.rs (impl Venue — cycle_balance); ядро — core/proceeds_quote.rs (обмен выручки).
//! От чего зависит: parts_universe.rs (Tokens вселенной), wallet/{balances, signer}.rs, gas_ticker.rs, num.rs,
//! place_cash.rs.
//! Настройки: dex.gas_ticker [площадка DEX]; узел — bsc.node_http_url.
//!
//! balanceOf — https://eips.ethereum.org/EIPS/eip-20 ; eth_getBalance —
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/state.yaml .

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::Balance;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::BscDex;
use super::{gas_ticker, num, place_cash, wallet};

impl BscDex {
    /// Что делает: баланс DEX ↔ DEX (см. шапку). Принимает: ключ монеты (адрес «0x…» или тикер газа). Возвращает:
    /// строку баланса (asset = ключ); None — ключ не адрес и не тикер газа. Ошибки: ключ кошелька, узел, decimals,
    /// NotApplicable — вселенной нет (не создаётся здесь), BadResponse — сумма не помещается в Decimal.
    pub(super) async fn cycle_balance_of(&self, key: &str) -> GatewayResult<Option<Balance>> {
        let ctx = &self.p.ctx;
        ctx.bound()?;
        let owner = wallet::signer::address(ctx)?;
        let row = |free: Decimal| Balance { venue: ctx.venue(), asset: key.to_string(), free, locked: Decimal::ZERO };
        if gas_ticker::read(ctx).ok().as_deref() == Some(key) {
            return Ok(Some(row(wallet::balances::bnb(ctx, owner).await?)));
        }
        let Ok(token) = key.parse::<Address>() else {
            return Ok(None);
        };
        // Суд по critique-impl3 М6: вселенную не создаём — её нет (служба не стартовала) — NotApplicable.
        let Some(u) = self.p.universe.get() else {
            return Err(ctx.err(ErrorCode::NotApplicable, "вселенной DEX ↔ DEX нет — баланс DEX ↔ DEX по адресу не читается"));
        };
        let units = wallet::balances::token_units(ctx, token, owner).await?;
        place_cash::note(&u.cash, owner, token, units);
        let dec = u.tokens.decimals(ctx, token).await?;
        let free = num::to_decimal(units, dec)
            .ok_or_else(|| ctx.err(ErrorCode::BadResponse, format!("Баланс {key} ({units}) не помещается в Decimal")))?;
        Ok(Some(row(free)))
    }
}

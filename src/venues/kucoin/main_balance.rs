//! Файл: venues/kucoin/main_balance.rs
//! Что делает: свободно на основном счёте KuCoin (main) по монете — для защиты чужих денег перед выводом (решение 518:
//! на main − своё других записей книги − резерв других сделок ≥ своё этой записи).
//! Кто вызывает: transfers.rs (перед выводом).
//! От чего зависит: rest.rs, num.rs, ctx.rs, fund_move.rs (MAIN).
//! Настройки: нет.

use reqwest::Method;
use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::errors::Op;
use super::fund_move::MAIN;
use super::reply::Pool;
use super::{num, rest};

/// Доступно на main по монете — Get Account List - Spot GET /api/v1/accounts?currency=&type=main
/// (https://www.kucoin.com/docs-new/api-3470125, поле available). Нет записи — 0. Ошибки: ключи, связь, ответ KuCoin.
pub async fn main_available(ctx: &Ctx, ticker: &str) -> GatewayResult<Decimal> {
    let q = vec![
        ("currency", ticker.to_string()),
        ("type", MAIN.to_lowercase()),
    ];
    let data = rest::signed(
        ctx,
        Method::GET,
        "/api/v1/accounts",
        q,
        None,
        Op::Other,
        Pool::Management,
    )
    .await?;
    let mut sum = Decimal::ZERO;
    for b in data.as_array().into_iter().flatten() {
        if num::text_opt(b, "currency").as_deref() == Some(ticker) {
            sum += num::dec(b, "available")?;
        }
    }
    Ok(sum)
}

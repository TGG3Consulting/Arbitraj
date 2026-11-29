//! Файл: venues/bsc_dex/pools/bin_rate.rs
//! Что делает: курс встречного токена пула из бинов к расчётной монете площадки для порога dex.bin_depth_usd. Стоимость
//! бина считается во встречном токене пары (load_bin.rs usdt_value); у пары «монета — промежуточная» (WETH, WBNB)
//! это не доллары — без перевода порог в долларах сравнивался со стоимостью в WETH, и пул перечитывался на каждом
//! событии (off_map_bins.rs). Перевод — тем же механизмом, что лесенка цен пула (ladder_counter.rs): quote/rate.rs
//! to_usdt — лучший достоверный пул «встречный — расчётная монета» реестра. Курса нет — сторона читается до конца пула
//! (как без встречного токена), проверка off_map не считается (с причиной).
//! Кто вызывает: load.rs (Infinity Bin, LB 2.0/2.1/2.2), off_map_bins.rs (after).
//! От чего зависит: tokens.rs (расчётная монета, decimals), registry.rs, quote/rate.rs, num.rs, math/ten.rs.
//! Настройки: нет своих (dex.bin_depth_usd — у загрузчика).

use alloy_primitives::Address;
use rust_decimal::Decimal;

use super::super::ctx::Ctx;
use super::super::math::ten;
use super::super::num;
use super::super::quote::rate;
use super::super::tokens::Tokens;
use super::registry::Registry;

/// Курс встречного токена к расчётной монете.
#[derive(Debug, Clone, PartialEq)]
pub enum Rate {
    /// Встречный — сама расчётная монета: стоимость без перевода.
    Same,
    /// Расчётной монеты за 1 целый встречный токен.
    Known(Decimal),
    /// Курса нет (причина): сторона читается до конца пула.
    Unknown(String),
}

/// Курс по реестру с decimals (узел при первом обращении). Принимает: окружение, токены, реестр, встречный токен.
/// Возвращает: Rate. Ошибок нет (сбой — Unknown с причиной).
pub async fn of(ctx: &Ctx, tokens: &Tokens, reg: &Registry, counter: Address) -> Rate {
    let cash = match tokens.usdt(ctx) {
        Ok(c) => c,
        Err(e) => {
            return Rate::Unknown(format!(
                "расчётная монета площадки не известна: {}",
                e.message
            ));
        }
    };
    if cash == counter {
        return Rate::Same;
    }
    let (dc, ds) = match (
        tokens.decimals(ctx, counter).await,
        tokens.decimals(ctx, cash).await,
    ) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Rate::Unknown(format!("decimals: {}", e.message)),
    };
    convert(ctx, reg, cash, counter, dc, ds)
}

/// То же без узла: decimals только известные (tokens.decimals_known). Принимает и возвращает как of. Ошибок нет.
pub fn now(ctx: &Ctx, tokens: &Tokens, reg: &Registry, counter: Address) -> Rate {
    let cash = match tokens.usdt(ctx) {
        Ok(c) => c,
        Err(e) => {
            return Rate::Unknown(format!(
                "расчётная монета площадки не известна: {}",
                e.message
            ));
        }
    };
    if cash == counter {
        return Rate::Same;
    }
    match (tokens.decimals_known(counter), tokens.decimals_known(cash)) {
        (Some(dc), Some(ds)) => convert(ctx, reg, cash, counter, dc, ds),
        _ => Rate::Unknown(format!(
            "decimals {counter:#x} или расчётной монеты ещё не известны"
        )),
    }
}

/// 1 целый встречный → расчётная монета по лучшему пулу реестра. Ошибок нет (нет пула — Unknown).
fn convert(ctx: &Ctx, reg: &Registry, cash: Address, counter: Address, dc: u8, ds: u8) -> Rate {
    match rate::to_usdt(ctx, reg, cash, counter, ten::pow(u64::from(dc))) {
        Ok(units) => match num::to_decimal(units, ds) {
            Some(v) if v > Decimal::ZERO => Rate::Known(v),
            _ => Rate::Unknown(format!("курс {counter:#x} к расчётной монете — 0")),
        },
        Err(e) => Rate::Unknown(format!(
            "нет курса {counter:#x} к расчётной монете: {}",
            e.message
        )),
    }
}

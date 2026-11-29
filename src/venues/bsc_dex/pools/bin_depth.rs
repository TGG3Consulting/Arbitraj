//! Файл: venues/bsc_dex/pools/bin_depth.rs
//! Что делает: порог глубины полосы бинов dex.bin_depth_usd (в USD = расчётная монета площадки, venue.quote_asset) в
//! единицах встречного токена записи пула из бинов (Infinity Bin, Liquidity Book V2.0 / V2.1). Стоимость бина
//! (load_bin.rs usdt_value) считается во встречном токене пары; раньше её сравнивали с порогом в USD напрямую — у пары
//! с промежуточной монетой (WBNB, WETH, …; решение 52) порог выходил в штуках этой монеты. Теперь порог переводится тем
//! же механизмом, что суммы лесенки (ladder_counter.rs convert, решение 306): точный вход «порог в расчётной монете» в
//! лучший достоверный неспящий пул «X — расчётная монета» реестра (quote/rate.rs best_in) — сколько X стоит порог.
//! Встречный токен — сама расчётная монета — порог 1 в 1, как раньше. Нет курса — ошибка с причиной (пул не читается
//! «вслепую»: загрузчик — ошибка чтения; проверка после события, off_map_bins.rs, — Unknown с причиной).
//! Кто вызывает: pools/load.rs (Infinity Bin), pools/load_lb.rs, pools/load_lb20.rs, pools/lb_hooks.rs (через load_lb),
//! pools/off_map_bins.rs (after).
//! От чего зависит: ctx.rs, tokens.rs (расчётная монета, decimals), registry.rs (пулы курса), quote/rate.rs (best_in),
//! ladder_counter.rs (scaled), num.rs.
//! Настройки: dex.bin_depth_usd [площадка DEX], venue.quote_asset [площадка DEX].

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::super::quote::rate;
use super::super::tokens::Tokens;
use super::ladder_counter::scaled;
use super::registry::{Entry, Registry};

/// Имя настройки порога.
pub const SETTING: &str = "dex.bin_depth_usd";

/// Порог во встречном токене (без сети; её же зовут тесты). Принимает: окружение (комиссия V2 у pool_quote), порог в
/// расчётной монете, расчётную монету и её decimals, встречный токен и его decimals, пулы «встречный — расчётная».
/// Возвращает: порог во встречном токене. Ошибки (текст): нет достоверного пула курса или глубины не хватает, ответ
/// не помещается в Decimal.
pub fn convert<E: std::borrow::Borrow<Entry>>(
    ctx: &Ctx,
    usd: Decimal,
    settle: (Address, u8),
    counter: (Address, u8),
    pools: &[E],
) -> Result<Decimal, String> {
    if counter.0 == settle.0 {
        return Ok(usd);
    }
    let amount = scaled(&[usd], settle.1)
        .into_iter()
        .next()
        .ok_or_else(|| format!("{SETTING} = {usd} не переводится в единицы расчётной монеты"))?;
    let got = rate::best_in(ctx, pools, counter.0, settle.0, amount).map_err(|e| {
        format!(
            "нет курса {:#x} — расчётная монета {:#x} для перевода {SETTING}: {}",
            counter.0, settle.0, e.message
        )
    })?;
    num::to_decimal(got, counter.1)
        .ok_or_else(|| format!("порог {SETTING} во встречном токене не помещается в Decimal"))
}

/// Пулы курса «встречный — расчётная» реестра: только неспящие (как ladder_counter.rs amounts). Ошибок нет.
fn pools(reg: &Registry, counter: Address, settle: Address) -> Vec<std::sync::Arc<Entry>> {
    reg.pair_arcs(counter, settle)
        .into_iter()
        .filter(|e| !e.asleep)
        .collect()
}

/// Порог для загрузчика (decimals — с узла при необходимости). Принимает: окружение, токены, реестр, встречный токен.
/// Возвращает: порог во встречном токене. Ошибки: NotConfigured — dex.bin_depth_usd / venue.quote_asset; узел
/// (decimals); NoRoute — нет курса (текст причины).
pub async fn limit(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    counter: Address,
) -> GatewayResult<Decimal> {
    let usd = ctx.dec(SETTING)?;
    let settle = tokens.usdt(ctx)?;
    if settle == counter {
        return Ok(usd);
    }
    let sd = tokens.decimals(ctx, settle).await?;
    let cd = tokens.decimals(ctx, counter).await?;
    convert(
        ctx,
        usd,
        (settle, sd),
        (counter, cd),
        &pools(reg, counter, settle),
    )
    .map_err(|w| ctx.err(ErrorCode::NoRoute, w))
}

/// Порог для проверки после события (без сети: decimals только из памяти). Принимает: как limit. Возвращает: None —
/// dex.bin_depth_usd не задана (проверка не применяется, как раньше); Some(Err(причина)) — не считается (расчётная
/// монета не задана, decimals не известны, нет курса); Some(Ok(порог)). Ошибок нет.
pub fn known(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    counter: Address,
) -> Option<Result<Decimal, String>> {
    let usd = ctx.dec(SETTING).ok()?;
    let settle = match tokens.usdt(ctx) {
        Ok(s) => s,
        Err(e) => return Some(Err(format!("расчётная монета не задана: {}", e.message))),
    };
    if settle == counter {
        return Some(Ok(usd));
    }
    let dec = |t: Address| {
        tokens
            .decimals_known(t)
            .ok_or_else(|| format!("decimals токена {t:#x} ещё не известны"))
    };
    let (sd, cd) = match (dec(settle), dec(counter)) {
        (Ok(sd), Ok(cd)) => (sd, cd),
        (Err(w), _) | (_, Err(w)) => return Some(Err(w)),
    };
    let pools = pools(reg, counter, settle);
    Some(convert(ctx, usd, (settle, sd), (counter, cd), &pools))
}

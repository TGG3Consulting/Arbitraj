//! Файл: venues/bsc_dex/check/quoter_verdict.rs
//! Что делает: итог сверки стороны пула с квотером (Verdict) и перевод итога сравнения на блоке в него (verdict);
//! знаки USDT и перевод суммы сверки во встречный токен пула (counter). Вынесено чистым переносом из
//! check/quoter_verify.rs (решение 581, Б5 — файл был больше 200 строк); там же `pub use` для прежних импортёров.
//! Решение 581 (Б): итог Favour — квотер выше нашего расчёта не больше dex.quoter_favour_max_pct, вид не запрещён,
//! знак подтверждён второй суммой на том же блоке (check/quoter_favour.rs) — сторона «прошла» с заметкой.
//! Кто вызывает: check/quoter_verify.rs, check/quoter_one.rs, check/quoter_pause.rs, check/quoter_fee_sums.rs,
//! check/quoter_favour.rs.
//! От чего зависит: check/quoter_compare.rs (Cmp, Nums), quote/emptiness.rs, quote/rate_uni.rs, tokens.rs, num.rs.
//! Настройки: нет (через вызываемые — venue.quote_asset, курс промежуточной монеты).

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::gateway::errors::ErrorCode;
use crate::storage::journal::Level;

use super::super::num;
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::quote::{emptiness, rate_uni};
use super::quoter_compare::{Cmp, Nums};
use super::quoter_verify::{Fail, from_err, plain};

/// Итог сверки стороны (решение 261).
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Сверка на одном блоке прошла (блок).
    Ok { block: u64 },
    /// Расхождение с квотером на одном блоке больше допуска — пауза стороны: причина с цифрами, блок, сумма USDT, цифры.
    Pause {
        why: String,
        block: u64,
        usd: Decimal,
        nums: Option<Nums>,
    },
    /// Решение 581 (Б): «в нашу сторону» — квотер выше нашего не больше потолка, знак подтверждён второй суммой
    /// (вход `second`) на том же блоке; сторона прошла: блок, сумма сверки, цифры первой суммы, вход второй суммы.
    Favour {
        block: u64,
        usd: Decimal,
        nums: Nums,
        second: U256,
    },
    /// Иная причина — сторона исключена (как раньше), без паузы.
    Fail(Fail),
    /// «Не сверено (блок)» — итог стороны прежний, причина видна на экране.
    NoBlock(String),
}

/// Итог сравнения → итог стороны. Принимает: пулы, запись, итог compare, строку суммы, сумму USDT. Ошибок нет.
pub(super) async fn verdict(
    p: &Pools,
    e: &Entry,
    got: crate::gateway::errors::GatewayResult<Cmp>,
    sum: String,
    usd: Decimal,
) -> Verdict {
    match got {
        Ok(Cmp::Ok { block }) => Verdict::Ok { block },
        Ok(Cmp::Pause { block, why, nums }) => Verdict::Pause {
            why: format!("{why}; {sum}"),
            block,
            usd,
            nums,
        },
        Ok(Cmp::Favour {
            block,
            nums,
            second,
        }) => Verdict::Favour {
            block,
            usd,
            nums,
            second,
        },
        Ok(Cmp::Fail(why)) if why.starts_with(emptiness::SHORT) => {
            Verdict::Fail(plain(format!("{why}, {sum}")))
        }
        Ok(Cmp::Fail(why)) => Verdict::Fail(plain(why)),
        Ok(Cmp::NoBlock(why)) => Verdict::NoBlock(why),
        // Не задана настройка (например dex.quoter вида пула) — одна запись на причину, не на пул.
        Err(err) if err.code == ErrorCode::NotConfigured => {
            let msg = format!(
                "{}: сверка с квотером невозможна — {}",
                e.family.title, err.message
            );
            p.signals
                .once(&p.ctx, Level::Error, "dex.quoter", msg)
                .await;
            Verdict::Fail(from_err(err))
        }
        Err(err) => Verdict::Fail(from_err(err)),
    }
}

/// Знаки USDT. Err — причина (не задан тикер, узел). Ошибок нет.
pub async fn usdt_decimals(p: &Pools) -> Result<u8, String> {
    let usdt = p.tokens.usdt(&p.ctx).map_err(|e| e.message)?;
    p.tokens.decimals(&p.ctx, usdt).await.map_err(|e| e.message)
}

/// Сумма сверки USDT → встречный токен пула (минимальные единицы): для пула с промежуточной монетой (решение 52) —
/// пересчёт по живому пулу «промежуточная — USDT» (quote/rate_uni.rs). Ошибки: причина и имя незаданной настройки.
/// Решение 560: тем же переводом считаются входы доказательства комиссии пары (check/quoter_fee_sums.rs); решение 581 —
/// вторая сумма правила «в нашу сторону» (check/quoter_favour.rs).
pub(super) fn counter(p: &Pools, e: &Entry, usdt_dec: u8, usd: Decimal) -> Result<U256, Fail> {
    let usdt = p.tokens.usdt(&p.ctx).map_err(from_err)?;
    let amount = num::to_units(usd, usdt_dec).ok_or_else(|| {
        plain(format!(
            "сумма сверки {usd} {q} не переводится в единицы {q}",
            q = super::quote_label::of(&p.ctx)
        ))
    })?;
    rate_uni::probe(&p.ctx, &p.reg, usdt, e.usdt, amount).map_err(from_err)
}

//! Файл: venues/bsc_dex/check/quoter_fee_pair.rs
//! Что делает: решение 560, условие (г) правила — «пара принимает прямой обмен» с найденной комиссией, обе стороны.
//! Ответы роутера и комиссия, вычисленная из них, — одни и те же числа; пара — независимый свидетель: шаг V2
//! исполнителя меняет прямо в паре, и проверку K делает она своим кодом. Механизм решения 280 без его текстов (тексты
//! quote/v2_pair_quote.rs out_at говорят про dex.v2_fee_pct, а здесь комиссия шага — кандидат): calls (семь вызовов и
//! подмена кода исполнителя по выдуманному адресу; комиссия шага — из копии записи с fee_pips = кандидат) →
//! eth_simulateV1 на блоке H (check/simulate.rs run_with) → разбор quote/v2_pair_sim.rs judge с допуском
//! dex.quoter_max_diff_pct. Вход стороны — первый по порядку набора вход меньше резерва входа (источник входа в
//! симуляции — сама пара, v2_pair_sim over_reserve); обычно это вход от суммы сверки стороны. Кошелёк,
//! exec.executor_address и развёрнутый исполнитель не нужны. Исход — своими словами (words); текст узла отдаётся
//! вызывающему для одной строки журнала.
//! Успех доказывает: при резервах после изъятия входа пара своим кодом приняла swap с выходом по формуле с этой
//! комиссией, то есть её K не строже комиссии — для отправителя симуляции. Не доказывает: равенства (K пары может
//! быть мягче); поведения для настоящего исполнителя и кошелька; «отдала не меньше формулы» — только в пределах
//! допуска (точна только проверка K).
//! Решение 625 (К31): пара, пускающая только свой роутер, прямой обмен откатывает при любой комиссии. Тогда свидетель — тот же
//! вход через dex.router на том же блоке (check/quoter_fee_router.rs): пара должна отдать не меньше формулы с кандидатом.
//! Кто вызывает: check/quoter_fee.rs (accepts), check/quoter_fee_router.rs (direct); тесты (tests/v2_fee_router_560/rule.rs,
//! tests/router_only_625.rs — words на записанных симуляциях).
//! От чего зависит: quote/v2_pair_quote.rs (calls), quote/v2_pair_sim.rs (judge, Sim, over_reserve),
//! check/simulate.rs (run_with), check/{quoter_fee_batch, quoter_fee_router}.rs (Inputs, tried), check/quoter_pause.rs (side_name).
//! Настройки: dex.quoter_max_diff_pct [bsc_dex] (допуск «отдала не меньше формулы»).
//!
//! eth_simulateV1 — execution-apis (ссылка — шапка check/simulate.rs).

use alloy_primitives::{Address, U256};

use crate::core::types::Side;

use super::super::ctx::Ctx;
use super::super::pools::registry::Entry;
use super::super::quote::v2_pair_quote;
use super::super::quote::v2_pair_sim::{self, Sim};
use super::quoter_fee_batch::Inputs;
use super::quoter_fee_router::{self, Way};
use super::{quoter_pause, simulate};

/// Слова исхода: пара откатила обмен проверкой K.
pub const REJECTED: &str = "пара отклонила обмен (K)";
/// Слова исхода: шаг обмена откатился не проверкой K.
pub const FAILED: &str = "обмен откатился иначе";
/// Слова исхода: симуляция не собрана (подготовка, сборка вызовов, нет входа меньше резерва).
pub const UNBUILT: &str = "симуляция не собрана";
/// Слова исхода: обмен принят, но пара отдала меньше расчёта больше допуска.
pub const UNDERPAID: &str = "пара приняла обмен, но отдала меньше расчёта больше допуска";
/// Слова исхода: узел не выполнил eth_simulateV1.
pub const NO_NODE: &str = "узел не выполнил симуляцию";

/// Отказ стороны: сторона, слова исхода (в причину паузы) и полный текст узла или разбора (в журнал).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub side: Side,
    pub words: &'static str,
    pub node: String,
}

/// Исход разбора симуляции своими словами (чистая; тест — на записанных симуляциях). Принимает: итог judge.
/// Возвращает: None — пара приняла обмен; иначе (слова исхода, текст разбора). Ошибок нет.
pub fn words(sim: &Sim) -> Option<(&'static str, &str)> {
    match sim {
        Sim::Ok { .. } => None,
        Sim::Rejected(w) => Some((REJECTED, w.as_str())),
        Sim::Failed(w) => Some((FAILED, w.as_str())),
        Sim::Prep(w) => Some((UNBUILT, w.as_str())),
        Sim::Underpaid(w) => Some((UNDERPAID, w.as_str())),
    }
}

/// Причина отказа для приписки к паузе (чистая): комиссия, слова исхода, сторона — без текста узла. Ошибок нет.
pub fn refusal(pips: u32, words: &str, side: Side) -> String {
    format!(
        "комиссия {pips} из 1e6 — {words} ({})",
        quoter_pause::side_name(side)
    )
}

/// Прямой обмен входа `amount` в паре с комиссией записи. Возвращает: итог judge и запрещён ли перевод самой монеты
/// (v2_pair_sim coin_transfer). Ошибки: слова исхода и текст (не собрано, узел).
pub(super) async fn direct(
    ctx: &Ctx,
    cand: &Entry,
    block: u64,
    token_in: Address,
    amount: U256,
) -> Result<(Sim, bool), (&'static str, String)> {
    let limit = ctx
        .dec("dex.quoter_max_diff_pct")
        .map_err(|e| (UNBUILT, e.message))?;
    let (calls, over, ratio) =
        v2_pair_quote::calls(ctx, cand, token_in, amount).map_err(|e| (UNBUILT, e.message))?;
    let r = simulate::run_with(ctx, &calls, &[], &[over], block)
        .await
        .map_err(|e| (NO_NODE, e.message))?;
    let zero_in = token_in == cand.pool.token0;
    let coin = r.iter().any(v2_pair_sim::coin_transfer);
    Ok((v2_pair_sim::judge(&r, zero_in, amount, ratio, limit), coin))
}

/// Одна сторона: обмен входа с комиссией записи `cand`. Принимает: окружение, копию записи с кандидатом, блок, токен входа,
/// входы стороны по порядку набора. Возвращает: как пара приняла обмен. Ошибки: слова исхода и текст узла / разбора.
async fn one(
    ctx: &Ctx,
    cand: &Entry,
    block: u64,
    token_in: Address,
    list: &[U256],
) -> Result<Way, (&'static str, String)> {
    let zero_in = token_in == cand.pool.token0;
    let fits = |x: &U256| v2_pair_sim::over_reserve(&cand.pool.state, zero_in, *x).is_none();
    let Some(amount) = list.iter().copied().find(fits) else {
        return Err((UNBUILT, "нет входа меньше резерва входа пары".into()));
    };
    let (sim, way) = quoter_fee_router::tried(ctx, cand, block, token_in, amount).await?;
    match words(&sim) {
        None => Ok(way),
        Some((w, text)) => Err((w, text.to_string())),
    }
}

/// Пара принимает обмен с комиссией записи `cand` в обе стороны (см. шапку): покупка, затем продажа; первая не принятая
/// сторона — отказ. Принимает: окружение, копию свежей записи с fee_pips = кандидат, блок, входы по сторонам. Возвращает:
/// Router — хотя бы одну сторону пара приняла только от своего роутера, иначе Direct. Ошибки: Refused — сторона, слова
/// исхода, текст узла.
pub async fn accepts(ctx: &Ctx, cand: &Entry, block: u64, inputs: &Inputs) -> Result<Way, Refused> {
    let mut all = Way::Direct;
    for (side, token_in, list) in [
        (Side::Buy, cand.usdt, &inputs.buy),
        (Side::Sell, cand.coin, &inputs.sell),
    ] {
        match one(ctx, cand, block, token_in, list).await {
            Ok(Way::Router) => all = Way::Router,
            Ok(_) => {}
            Err((words, node)) => return Err(Refused { side, words, node }),
        }
    }
    Ok(all)
}

//! Файл: venues/bsc_dex/check/quoter_favour.rs
//! Что делает: цепочка сверки стороны на блоке H после выбора суммы (вынесено из check/quoter_verify.rs, решение 581,
//! Б5): первая сверка (check/quoter_compare.rs) → перемер крючка (решение 335, quoter_reprobe.rs) → комиссия пары V2
//! по роутеру (решение 560, quoter_fee.rs) → правило 261 «в нашу сторону» в периодической сверке (решение 581, Б).
//! Правило Б: пауза с цифрами, где квотер ВЫШЕ нашего расчёта, снимается («прошла», Cmp::Favour), только если всё:
//! (п. 1) квотер выше нашего не больше потолка dex.quoter_favour_max_pct — процент от НАШЕГО расчёта (over_ours: «наш 100,
//! квотер 108 — это 8 %»; допуск 261 |расчёт − квотер| / квотер не трогается); наш 0 — процента нет, пауза;
//! (п. 2) вид не запрещён (deny): крючок любой группы, комиссия от отправителя (TopazCl), LLAMMA, DODO (FEE_TRADER),
//! V2-форк без роутера (квотер — симуляция исполнителя), виртуальный квотер, выплата не из пула (PoolState::Ledger
//! решения 580, PoolState::Temple), налоги не измерены или налог стороны / перевода выше dex.quoter_max_diff_pct;
//! (п. 3) знак подтверждён второй суммой своей стороны на том же H и той же свежей записи: наибольший вход ≤ ½ первого из
//! сумм решения 560 (check/quoter_fee_sums.rs inputs, без сумм другой стороны) — Ok или «квотер выше» в потолке.
//! Любое «нет» (в том числе «не сверено» второй суммы) — прежняя пауза с припиской причины. Потолок читается один раз
//! в начале шага; не задан — итог как есть (правило выключено, поведение прежнее побайтно).
//! Вторая сумма НЕ защищает от квотера больше фактической выплаты (защита — deny и проба налогов). Путь сделки не менялся.
//! Кто вызывает: check/quoter_verify.rs (chain).
//! От чего зависит: check/quoter_compare.rs, quoter_reprobe.rs, quoter_fee.rs, quoter_fee_sums.rs, quoter_verdict.rs
//! (counter), quoter_block.rs (Head), check/state.rs (PoolTaxes), quote/spot.rs, quote/v2_pair_quote.rs,
//! quote/virtual_quoter.rs, num.rs.
//! Настройки: dex.quoter_favour_max_pct, dex.quoter_max_diff_pct [bsc_dex]; через вызываемые — суммы решения 560.

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::{HookImpact, PoolState, Side};
use crate::gateway::errors::GatewayResult;

use super::super::num;
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::super::quote::{spot, v2_pair_quote, virtual_quoter};
use super::quoter_block::Head;
use super::quoter_compare::{self, Cmp, Nums};
use super::quoter_fee::{self, Asked};
use super::quoter_reprobe::{self, Try};
use super::state::PoolTaxes;
use super::{quoter_fee_sums, quoter_verdict};

/// Потолок правила «в нашу сторону», % от нашего расчёта.
pub const CAP: &str = "dex.quoter_favour_max_pct";
/// Начало заметки стороны «в нашу сторону» (по нему — вход в F, check/quoter_pause.rs).
pub const FAVOUR: &str = "в нашу сторону";

/// На сколько % квотер выше НАШЕГО расчёта: (квотер − наш) / наш × 100 (чистая). None — наш 0 или числа не
/// помещаются (Р2-Н1: без деления на ноль — пауза). Отрицательное — квотер ниже. Ошибок нет.
pub fn over_ours(local: U256, remote: U256) -> Option<Decimal> {
    let (l, r) = (num::to_decimal(local, 0)?, num::to_decimal(remote, 0)?);
    (!l.is_zero()).then(|| (r - l) / l * Decimal::ONE_HUNDRED)
}

/// Запрещённый вид или налоги (чистая, см. шапку п. 2). Принимает: запись, налоги пула, сторону, допуск 261 %,
/// включён ли виртуальный квотер у DEX. Возвращает: причину запрета или None. Ошибок нет.
pub fn deny(
    e: &Entry,
    taxes: Option<&PoolTaxes>,
    side: Side,
    limit: Decimal,
    virtual_q: bool,
) -> Option<String> {
    let f = e.family;
    let kind = if e.pool.hooks.is_some() {
        "пул с крючком"
    } else if f.variant.origin_fee() {
        "комиссия от отправителя (TopazCl)"
    } else if f.variant.llamma() {
        "LLAMMA"
    } else if f.proto.is_dodo() {
        "DODO (FEE_TRADER квотера)"
    } else if v2_pair_quote::on(e) {
        "V2-форк без роутера (квотер — симуляция исполнителя)"
    } else if virtual_q {
        "виртуальный квотер (код самого пула)"
    } else if matches!(e.pool.state, PoolState::Ledger(_)) {
        "выплата из кассы роутера (решение 580)"
    } else if matches!(e.pool.state, PoolState::Temple(_)) {
        "выплата из кассы роутера Temple"
    } else {
        let Some(t) = taxes else {
            return Some("налоги пула не измерены".into());
        };
        return match t.side(side) {
            None => Some("налог стороны не измерен".into()),
            Some(x) if x > limit || t.transfer_pct > limit => Some(format!(
                "налог стороны {x}% или перевода {}% выше допуска dex.quoter_max_diff_pct {limit}%",
                t.transfer_pct
            )),
            Some(_) => None,
        };
    };
    Some(format!("запрещённый вид: {kind}"))
}

/// Вход второй суммы (чистая): наибольший ненулевой вход не больше ½ первого. None — такого нет. Ошибок нет.
pub fn second_input(first: U256, inputs: &[U256]) -> Option<U256> {
    let half = first / U256::from(2u8);
    inputs.iter().copied().filter(|x| !x.is_zero() && *x <= half).max()
}

/// Цепочка сверки стороны на H (см. шапку). Принимает: пулы, запись из памяти, (голову пула, перемер крючка),
/// (влияние крючка, с которым шла сверка, и его % на стороне), что сверялось. Возвращает: итог сравнения. Ошибки: от
/// первой сверки (настройки, откат квотера).
pub async fn chain(
    p: &Pools,
    e: &Entry,
    (head, cache): (&mut Option<Head>, &mut Option<(u64, HookImpact)>),
    (old, pct): (Option<HookImpact>, Decimal),
    asked: Asked,
) -> GatewayResult<Cmp> {
    let (side, token_in, amount, _, _) = asked;
    let Some(Head::Ready { block, entry }) = head.as_ref() else {
        return Ok(quoter_compare::no_block("голова не прочитана"));
    };
    let (block, fresh) = (*block, &**entry);
    let got = quoter_compare::compare(&p.ctx, fresh, token_in, amount, pct, block).await;
    let t = Try { fresh, block, side, token_in, amount, old, cache };
    let got = quoter_reprobe::again(p, e, t, got).await;
    let got = quoter_fee::again(p, e, head, asked, got).await;
    favour(p, e, head, asked, got).await
}

/// Прежняя пауза с припиской, почему правило 581 не применено. Ошибок нет.
fn keep(block: u64, why: String, n: Nums, extra: &str) -> GatewayResult<Cmp> {
    let why = format!("{why}; правило «{FAVOUR}» (решение 581) не применено: {extra}");
    Ok(Cmp::Pause { block, why, nums: Some(n) })
}

/// Шаг правила «в нашу сторону» (см. шапку, п. 1–3). Ошибок нет, кроме переданной первой сверкой.
async fn favour(
    p: &Pools,
    e: &Entry,
    head: &Option<Head>,
    (side, token_in, amount, usd, usdt_dec): Asked,
    got: GatewayResult<Cmp>,
) -> GatewayResult<Cmp> {
    let (block, why, n) = match got {
        Ok(Cmp::Pause {
            block,
            why,
            nums: Some(n),
        }) if n.remote > n.local => (block, why, n),
        other => return other,
    };
    // Потолок — один раз в начале шага, дальше значением (гонка с настройками не меняет его посреди шага).
    let Ok(cap) = p.ctx.dec(CAP) else {
        return Ok(Cmp::Pause { block, why, nums: Some(n) });
    };
    let Some(over) = over_ours(n.local, n.remote) else {
        return keep(block, why, n, "наш расчёт 0 или числа не помещаются в Decimal — процент не считается");
    };
    if over > cap {
        let t = format!("квотер выше нашего на {}% > потолка {CAP} {cap}% — математика сломана", over.round_dp(4));
        return keep(block, why, n, &t);
    }
    let limit = match p.ctx.dec("dex.quoter_max_diff_pct") {
        Ok(v) => v,
        Err(err) => return keep(block, why, n, &err.message),
    };
    let facts = p.checks.pool(&e.pool.reference);
    let virtual_q = virtual_quoter::on(&p.ctx, e.family.id, e.family.proto);
    // Решение 583 (Н9): Disk-налоги — как не измеренные (check/facts_use.rs probed): пауза снимается по свежей пробе.
    if let Some(w) = deny(e, super::facts_use::probed(&facts), side, limit, virtual_q) {
        return keep(block, why, n, &w);
    }
    let Some(Head::Ready { entry, .. }) = head.as_ref() else {
        return keep(block, why, n, "знак не подтверждён: голова не прочитана");
    };
    let fresh = &**entry;
    // Вторая сумма — своей стороны: покупка — встречный токен, продажа — монеты по цене пула на H.
    let convert = |v: Decimal| {
        let c = quoter_verdict::counter(p, e, usdt_dec, v).ok()?;
        if side == Side::Buy { Some(c) } else { spot::coins_for(fresh, c) }
    };
    let inputs = quoter_fee_sums::inputs((Some(usd), Some(amount)), &quoter_fee_sums::sums(p), convert);
    let Some(x2) = second_input(amount, &inputs) else {
        return keep(block, why, n, "знак не подтверждён: нет второй суммы не больше ½ первой");
    };
    // Крючки запрещены выше (deny) — влияние крючка второй суммы 0.
    let second = quoter_compare::compare(&p.ctx, fresh, token_in, x2, Decimal::ZERO, block).await;
    let fits = |m: &Nums| m.remote > m.local && over_ours(m.local, m.remote).is_some_and(|o| o <= cap);
    match second {
        Ok(Cmp::Ok { .. }) => {}
        Ok(Cmp::Pause { nums: Some(m), .. }) if fits(&m) => {}
        Ok(c) => return keep(block, why, n, &format!("знак не подтверждён второй суммой {x2}: {c:?}")),
        Err(err) => return keep(block, why, n, &format!("вторая сумма {x2}: {}", err.message)),
    }
    Ok(Cmp::Favour { block, nums: n, second: x2 })
}

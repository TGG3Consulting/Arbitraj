//! Файл: venues/bsc_dex/send/ladder.rs
//! Что делает: решение 496 — лестница цены газа к потолку send.exit_gas_cap_gwei (только модель газа legacy, BSC).
//! Чистые функции без сети и без настроек: цена ступени, что делать на очередной отмене (новая цена / повторная подача
//! той же подписанной отмены / остановка) и цена повторной продажи выхода. Одна формула для отмены (send/track_step.rs),
//! для отправки продажи (exec/tx_fee.rs) и для котировки (quote/mod.rs).
//! Ступени считаются СВЕРХУ ВНИЗ с округлением ВНИЗ (аудит F-5, К1): ступень k = потолок, ступень i =
//! floor(ступень i+1 × 100 ÷ (100 + надбавка)), k = send.cancel_max_attempts. Тогда «ступень i × (1 + надбавка)» вверх
//! до wei никогда не выше ступени i+1 — соседние ступени всегда проходят правило замены узла, а потолок достигается.
//! Кто вызывает: send/tx.rs (SendCfg.ladder, ladder_cfg), send/track_step.rs, exec/tx_fee.rs, quote/mod.rs,
//! connection_gas.rs.
//! От чего зависит: alloy_primitives (U256), rust_decimal.
//! Настройки: нет (параметры читает send/tx.rs до отправки — решение 398).
//!
//! Правило замены транзакции с тем же nonce (новая цена ≥ старая × (100 + PriceBump) / 100) — узел BSC
//! core/txpool/legacypool/list.go#L329-L351 (коммит 947ba1cb; research/flow/bsc_send.md, раздел 1.3).

use alloy_primitives::U256;
use rust_decimal::Decimal;

/// Параметры лестницы: читаются один раз до отправки (send/tx.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ladder {
    /// send.exit_gas_cap_gwei в wei — потолок цены газа отмены.
    pub cap_wei: U256,
    /// send.cancel_gas_bump_pct — шаг лестницы, %.
    pub bump_pct: Decimal,
    /// send.cancel_max_attempts — число ступеней.
    pub steps: u64,
}

/// Что делать на очередной отмене.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelStep {
    /// Подписать и отправить новую отмену по этой цене, wei.
    New(U256),
    /// Подать ещё раз последнюю подписанную отмену (тот же хеш, цена не растёт).
    Resend,
    /// Потолок не задан, а цена следующей отмены выше send.cancel_max_gas_gwei — остановка очереди, как до релиза.
    Stop,
    /// Решение 497 (R1, Р13.11 С2, Р14 Б3): финальный срок — одна пустая отмена по need (даже выше потолка) во все
    /// частные каналы и public; дальше — повтор этой отмены.
    Final(U256),
}

/// (100 + надбавка) как целое и его масштаб: множитель «× (1 + надбавка/100)» = mantissa ÷ (100 × 10^scale).
/// Принимает: надбавку, %. Возвращает: None — надбавка отрицательная или число не помещается. Ошибок нет.
fn ratio(bump_pct: Decimal) -> Option<(U256, U256)> {
    let d = Decimal::ONE_HUNDRED.checked_add(bump_pct)?;
    let m = u128::try_from(d.mantissa()).ok().filter(|m| *m > 0)?;
    let den =
        U256::from(100u8).checked_mul(U256::from(10u8).checked_pow(U256::from(d.scale()))?)?;
    Some((U256::from(m), den))
}

/// Что делает: наименьшая цена замены — прошлая × (1 + надбавка/100) вверх до wei, не ниже минимума каналов (то же
/// число, что TxPrice::bumped у legacy). Принимает: наибольшую цену, уже подписанную с этим nonce, wei; надбавку, %;
/// минимум каналов, wei. Возвращает: None — число не считается (переполнение). Ошибок нет.
pub fn need_of(prev: U256, bump_pct: Decimal, floor: U256) -> Option<U256> {
    let (m, den) = ratio(bump_pct)?;
    let up = prev.checked_mul(m)?.checked_add(den - U256::from(1u8))? / den;
    Some(up.max(floor))
}

/// Что делает: цена ступени лестницы, wei: потолок, делённый на (1 + надбавка/100) столько раз, на сколько ступень
/// ниже верхней, каждый раз вниз до wei. Принимает: ступень 0…; ступень ≥ steps — ровно потолок; ступень 0 — на шаг
/// ниже первой. Возвращает: None — число не считается. Ошибок нет.
pub fn ladder_step(l: &Ladder, step: u64) -> Option<U256> {
    let (m, den) = ratio(l.bump_pct)?;
    let mut price = l.cap_wei;
    for _ in step.min(l.steps)..l.steps {
        price = price.checked_mul(den)? / m;
    }
    Some(price)
}

/// Что делает: цена повторной продажи выхода — не ниже обычной цены и минимума каналов, по ступени
/// min(rung, steps − 1): верхняя ступень продаже не даётся — она оставлена отмене этой продажи. Принимает: лестницу,
/// номер ступени (0 — первая попытка: обычная цена), обычную цену сейчас, минимум каналов (wei). Возвращает: цену, wei;
/// ступень не считается — обычная цена (как до релиза). Ошибок нет.
pub fn exit_price(l: &Ladder, rung: u32, now: U256, floor: U256) -> U256 {
    let usual = now.max(floor);
    if rung == 0 {
        return usual;
    }
    let step = u64::from(rung).min(l.steps.saturating_sub(1));
    ladder_step(l, step).map_or(usual, |p| p.max(usual))
}

/// Что делает: решение по отмене № i (правило решения 496, аудит F-5 К1 и К2). Принимает: лестницу (None — потолок не
/// задан), send.cancel_max_gas_gwei в wei, число ступеней send.cancel_max_attempts, номер попытки отмены (с 1; растёт
/// и на неушедших), need — наименьшую цену замены (need_of от наибольшей подписанной цены этого nonce), есть ли уже
/// подписанная отмена. Возвращает: что делать. Ошибок нет.
/// Потолок задан: ступень min(i, k) годится (не ниже need), пока идут ступени или подписанной отмены ещё нет — новая
/// по ступени; подписанной отмены нет — новая по need (один раз, может быть выше потолка); иначе повтор.
/// Потолок не задан: пока идут ступени или подписанной отмены нет — новая по need, если она не выше
/// send.cancel_max_gas_gwei, иначе остановка (как до релиза); иначе повтор.
/// Решение 497 (R1): `last` — срок финальный (final_term), `final_done` — финальная отмена уже подписана. Финальный
/// срок проверяется ПЕРВЫМ (даже при i ≤ k): потолок задан — Final(need) один раз; не задан — Final(need), только
/// если need ≤ send.cancel_max_gas_gwei (Р11.1), иначе повтор (подписанной нет — остановка, как раньше).
#[allow(clippy::too_many_arguments)]
pub fn cancel_step(
    l: Option<&Ladder>,
    old_cap: U256,
    steps: u64,
    i: u64,
    need: U256,
    signed: bool,
    last: bool,
    final_done: bool,
) -> CancelStep {
    if last && !final_done {
        return match l {
            Some(_) => CancelStep::Final(need),
            None if need <= old_cap => CancelStep::Final(need),
            None if signed => CancelStep::Resend,
            None => CancelStep::Stop,
        };
    }
    if final_done {
        return CancelStep::Resend;
    }
    let fresh = i <= steps || !signed;
    match l {
        Some(l) => match ladder_step(l, i) {
            Some(s) if fresh && s >= need => CancelStep::New(s),
            _ if !signed => CancelStep::New(need),
            _ => CancelStep::Resend,
        },
        None if fresh && need <= old_cap => CancelStep::New(need),
        None if fresh => CancelStep::Stop,
        None => CancelStep::Resend,
    }
}

/// Решение 497 (R1, spec-Q §2.1.3): финальный ли срок — следующий шаг уже за пределом: `now + d ≥ started + max`,
/// где d — длительность прошлого срока (между двумя последними шагами; на первом шаге — now − started). Принимает:
/// момент начала слежения, прошлого шага (None — шагов ещё не было), сейчас (секунды как f64 от общего начала), предел
/// send.queue_max_wait_s в секундах. Возвращает: true — финальный. Ошибок нет.
pub fn final_term(started: f64, prev: Option<f64>, now: f64, max_s: f64) -> bool {
    let d = now - prev.unwrap_or(started);
    now + d >= started + max_s
}

#[cfg(test)]
#[path = "ladder_v8_tests.rs"]
mod v8_tests;

#[cfg(test)]
#[path = "ladder_tests.rs"]
mod tests;

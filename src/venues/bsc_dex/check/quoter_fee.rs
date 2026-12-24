//! Файл: venues/bsc_dex/check/quoter_fee.rs
//! Что делает: решение 560 — комиссия простой пары V2 по ответу роутера своей DEX. Сторона пары получила расхождение
//! с квотером на блоке H (пауза с цифрами первой сверки, в любую сторону): прежде чем ставить паузу, бот доказывает
//! настоящую комиссию пары на том же H и, если доказал, записывает её паре — сторона «прошла». Причина: у DEX с одной
//! комиссией в настройке (dex.v2_fee_source = fixed, dex.v2_fee_pct) комиссия бывает своя у пары (алерт 15.12.2026,
//! пара BabyDogeSwap: расчёт 16308038351775894975 против квотера 16348149623245774022 — 0,2454 % при допуске 0,11 %).
//! Комиссия принимается, только если на одном блоке доказано всё сразу: (а) ответы Router.getAmountsOut на нескольких
//! суммах в обе стороны равны формуле пары V2 до единицы, с резервами из того же запроса; (б) подходит ровно одна
//! комиссия в долях 1e-6; (в) расчёт горячего пути pool_quote::swap с ней равен ответу роутера на каждой сумме;
//! (г) сама пара приняла прямой обмен с ней в обе стороны (её проверка K).
//! Шаги (все обращения к узлу — на блоке H первой сверки): поколение настроек → подходит ли пул
//! (pools/v2_router_fee.rs allowed; нет — первая пауза как есть) → суммы (quoter_fee_sums.rs) → пакет и доказательство
//! (quoter_fee_batch.rs) → пара принимает обмен (quoter_fee_pair.rs) → поколение настроек прежнее → запись в книгу и
//! реестр (pools/v2_router_fee_reg.rs set_router_fee) → итог (quoter_fee_rule.rs verdict).
//! Не доказано — ПРЕЖНЯЯ пауза, к причине дописано, что именно не сошлось; реестр и книга не тронуты. При любом итоге
//! «прошла» комиссия вписывается в свежую запись головы пула: вторая сторона того же пула сверяется уже с ней (экономия
//! второго доказательства, не условие верности). Без расхождения — ни одного нового обращения к узлу. На пути сделки
//! нет ни одного нового вызова: меняется только значение Pool.fee_pips, которое эти пути уже читают.
//! Журнал: найдена или сменилась — Info dex.pool; отказ с текстом узла — одна строка Warn dex.quoter на вид причины
//! (pools/progress.rs once). Telegram: новых событий нет. Действует во всех сетях.
//! Кто вызывает: check/quoter_verify.rs (verify — после перемера решения 335, перед итогом стороны).
//! От чего зависит: check/quoter_fee_sums.rs (суммы), quoter_fee_batch.rs (условия а–в), quoter_fee_pair.rs
//! (условие г), quoter_fee_rule.rs (итог), check/quoter_block.rs (Head), check/quoter_compare.rs (Cmp),
//! settings_epoch.rs, pools/listen.rs (Pools), pools/listen_log.rs (emit — пул ядру), pools/v2_router_fee.rs (тексты
//! журнала).
//! Настройки: новых нет; через вызываемые читаются dex.v2_fee_source, dex.quoter_virtual, dex.router [DEX],
//! dex.quoter_max_diff_pct, money.max_per_trade_usd, check.probe_usdt, signal.probe_usd.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::Side;
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::pools::listen_log;
use super::super::pools::registry::Entry;
use super::super::pools::v2_router_fee::{self, Found};
use super::super::pools::v2_router_fee_reg::Set;
use super::super::settings_epoch;
use super::quoter_block::Head;
use super::quoter_compare::Cmp;
use super::quoter_fee_batch::{self, First};
use super::quoter_fee_router::Way;
use super::quoter_fee_rule::{self, MOVED, Step};
use super::{quoter_fee_pair, quoter_fee_sums, quoter_pause};

/// Что сверялось первой сверкой: сторона, токен входа и вход (минимальные единицы), сумма сверки в расчётной монете,
/// знаки расчётной монеты.
pub type Asked = (Side, Address, U256, Decimal, u8);

/// Что делает: доказательство комиссии пары перед паузой (см. шапку). Принимает: пулы, запись из памяти, голову пула
/// (свежая запись на H), что сверялось, итог первой сверки. Возвращает: итог стороны — первый как есть (не пауза с
/// цифрами, пул не подходит), первая пауза с припиской (не доказано) или «прошла». Ошибки: только от первой сверки.
pub async fn again(
    p: &Pools,
    e: &Entry,
    head: &mut Option<Head>,
    asked: Asked,
    got: GatewayResult<Cmp>,
) -> GatewayResult<Cmp> {
    let (first, remote) = match got {
        Ok(Cmp::Pause {
            block,
            why,
            nums: Some(n),
        }) => {
            let remote = n.remote;
            let nums = Some(n);
            (Cmp::Pause { block, why, nums }, remote)
        }
        other => return other,
    };
    let Some(Head::Ready { block, entry }) = head.as_mut() else {
        return Ok(first);
    };
    // Будущее шагов — в куче: состояние сверки стороны (check/quoter_verify.rs) не растёт на пакет и симуляции.
    let step = Box::pin(steps(p, e, entry, *block, asked, remote)).await;
    let found = match &step {
        Step::Stored { pips, .. } => Some(*pips),
        _ => None,
    };
    let out = quoter_fee_rule::verdict(first, step);
    if let (Cmp::Ok { .. }, Some(pips)) = (&out, found) {
        entry.pool.fee_pips = Some(pips);
    }
    Ok(out)
}

/// Шаги доказательства по порядку (см. шапку). Принимает: пулы, запись из памяти, свежую запись на блоке, блок, что
/// сверялось, ответ роутера первой сверки. Возвращает: исход шагов. Ошибок нет: любой сбой — «не доказано».
async fn steps(
    p: &Pools,
    e: &Entry,
    fresh: &Entry,
    block: u64,
    asked: Asked,
    remote: U256,
) -> Step {
    let (side, token_in, amount, usd, usdt_dec) = asked;
    let generation = p.ctx.settings.generation();
    if !v2_router_fee::allowed(&p.ctx, fresh) {
        return Step::NotAllowed;
    }
    let inputs = match quoter_fee_sums::both(p, e, fresh, usdt_dec, (side, usd, amount)) {
        Ok(v) => v,
        Err(why) => return Step::Unproven(why),
    };
    let first = First {
        token_in,
        amount,
        remote,
    };
    let pips = match quoter_fee_batch::prove(&p.ctx, fresh, block, &inputs, first).await {
        Ok(v) => v,
        Err(u) => {
            if let Some(node) = &u.node {
                let what = format!(
                    ": доказательство комиссии пары по роутеру на блоке {block} — {}",
                    u.why
                );
                told(p, fresh, &what, node).await;
            }
            return Step::Unproven(u.why);
        }
    };
    let mut cand = fresh.clone();
    cand.pool.fee_pips = Some(pips);
    let accepted = quoter_fee_pair::accepts(&p.ctx, &cand, block, &inputs).await;
    if let Err(r) = &accepted {
        let what = format!(
            ", {}: проверка «пара принимает прямой обмен» с комиссией {pips} из 1e6 на блоке {block} — {}",
            quoter_pause::side_name(r.side),
            r.words
        );
        told(p, fresh, &what, &r.node).await;
        return Step::Unproven(quoter_fee_pair::refusal(pips, r.words, r.side));
    }
    if settings_epoch::check(&p.ctx, generation).is_err() {
        return Step::Unproven(MOVED.to_string());
    }
    let new = Found { pips, block };
    let (set, pool) = p.reg.set_router_fee(&fresh.pool.reference, new);
    if let Set::Written { was } = set {
        // Пул ядру сразу (колонка «Комиссия» экрана «Монеты»); канал ядра закрыт — молча. До строки журнала: отмена
        // задачи на её await не должна оставить ядро без пула (следующие проходы дадут Set::Same и пул не отправят).
        if let Some(pool) = pool {
            let _ = listen_log::emit(p, pool);
        }
        let count = (inputs.buy.len(), inputs.sell.len());
        let own = accepted.is_ok_and(|w| w == Way::Router);
        let msg = v2_router_fee::found_text(fresh, was, new, count, own);
        p.ctx.log(Level::Info, "dex.pool", msg, None).await;
    }
    Step::Stored { pips, set }
}

/// Одна строка журнала на вид причины (Warn dex.quoter; ключ записи — текст без цифр, pools/progress.rs once): что
/// не сошлось и полный текст узла. Принимает: пулы, запись, слова, текст узла. Ошибок нет.
async fn told(p: &Pools, e: &Entry, what: &str, node: &str) {
    let msg = format!("{}{what}; ответ узла: {node}", v2_router_fee::title(e));
    p.signals.once(&p.ctx, Level::Warn, "dex.quoter", msg).await;
}

//! Файл: venues/bsc_dex/exec/preapprove.rs
//! Что делает: решение 476 (Тигран 20.11: «approve заранее — да, газ — копейки»; меняет решение 303 «заранее не
//! отправляется»; живой NUM 20.11 — первая продажа Gate ждала approve, его блок и голову опроса, «котировке 2525 мс»,
//! затем откат) — разрешения (approve) продажи отправляются ЗАРАНЕЕ, пока монета идёт на кошелёк сделки. План продажи
//! собирается ТЕМ ЖЕ путём, что настоящая продажа и симуляция до покупки (exec/dry_build.rs, режим AsTrade: прямой,
//! умный путь, исполнитель при exec.executor_address), кошельком счёта сделки, на количество и маршрут запроса — и
//! разрешения, которых этому плану не хватает СЕЙЧАС (wallet/approve.rs lacking: сумма меньше продажи или истёк срок
//! Permit2), уходят теми же транзакциями, что перед обменом (exec/swap_send.rs send_approvals: квитанция своим
//! узлом, ожидание головы опроса ≥ блока approve — решение 303). Получатель разрешения — тот, кто заберёт монету по
//! плану (Universal Router / Permit2 / исполнитель — как решит сборка), по факту кода сборки, не по догадке.
//! Бандл (Built::Many) — разрешения и так в одном атомарном бандле с обменом: ничего не отправляется. Нативная BNB —
//! разрешений нет. Монеты на кошельке ещё может не быть — для разрешения она не нужна.
//! Ревью t238: срок нового разрешения Permit2 (сейчас + dex.permit2_expiration_s) не дольше ожидания до продажи —
//! заранее не шлём (NotApplicable с причиной); путь исполнения не свой сборщик (exec.via_kyber) — отсекает venue.rs.
//! Решение 595: и живое разрешение Permit2, которое истечёт до продажи (ожидание + dex.deadline_s), — продлевается
//! (wallet/approve_ahead.rs); место в очереди берётся после сборки, под ним — ни одного чтения разрешений.
//! Продажу это ни к чему не обязывает: при приходе ядро считает всё как раньше; другой путь / получатель к моменту
//! продажи — нужные разрешения уйдут перед обменом, как раньше.
//! Кто вызывает: venue.rs (контракт dex_preapprove).
//! От чего зависит: exec/{dry_build, swap_send, native}.rs, executor/dry.rs (DryMode, ExecTx),
//! wallet/{signer, nonce, approve_ahead}.rs, ctx.rs.
//! Настройки: dex.permit2_expiration_s (срок Permit2), dex.deadline_s (запас); через сборку — exec.dex_slippage_pct, exec.executor_address, dex.*, smart.*.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{DexRoute, Side, TradeRequest};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::quote::Quoting;
use super::super::wallet::approve::Approval;
use super::super::wallet::nonce::Nonces;
use super::super::wallet::{approve_ahead, signer};
use super::dry_build::{self, Built};
use super::executor::dry::DryMode;
use super::native;
use super::txs::Env;

/// Что делает: разрешения продажи `req` заранее (шапка). Принимает: котировку (вид на счёт сделки), окружение
/// отправки, nonce кошелька, запрос продажи (как у исполнения: количество — ожидаемый приход, маршрут плана),
/// ожидание до продажи, с (ядро: наибольшее из T плана и transfer.max_time_s).
/// Возвращает: газ отправленных разрешений, BNB (None — отправлять было нечего). Ошибки: NotConfigured (счёт не
/// выбран), NoRoute (нет маршрута / сборка), NotApplicable (срок Permit2 короче ожидания до продажи), отправка
/// разрешения (с газом уже отправленных — approve_gas_bnb), узел.
pub async fn run(
    q: &Quoting,
    env: &Env,
    nonces: &Nonces,
    req: TradeRequest,
    horizon_s: u64,
) -> GatewayResult<Option<Decimal>> {
    let ctx = &q.ctx;
    if req.side != Side::Sell {
        return Err(ctx.err(ErrorCode::Internal, "разрешения заранее — только продажа"));
    }
    // Решение 132: только кошельком счёта сделки.
    ctx.bound()?;
    if native::is_native(ctx, &req.asset) {
        return Ok(None);
    }
    let wallet = signer::address(ctx)?;
    let route = req
        .route
        .clone()
        .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "в плане продажи нет маршрута DEX"))?;
    // Решение 595: живое разрешение, которое истечёт до продажи (ожидание + срок транзакции), продлевается вместе с
    // недостающими. dex.deadline_s не задана — запас 0: как раньше, только недостающее сейчас.
    let margin = ctx.int("dex.deadline_s").map_or(0, |d| horizon_s.saturating_add(d));
    let build = || missing(q, &req, &route, wallet, (horizon_s, margin));
    match approve_ahead::place(ctx, nonces, &req.deal_id, build).await? {
        Some((slot, approvals)) => super::swap_send::send_approvals(env, &slot, &approvals).await,
        None => Ok(None),
    }
}

/// Что делает: разрешения, которых плану продажи не хватает сейчас или не хватит к продаже (шапка). Принимает: котировку,
/// запрос, маршрут, кошелёк, (ожидание до продажи, запас), с. Возвращает: вызовы; пусто — отправлять нечего. Ошибки:
/// сборка; NotApplicable — недостающее сейчас разрешение Permit2 истечёт раньше продажи.
async fn missing(
    q: &Quoting,
    req: &TradeRequest,
    route: &DexRoute,
    wallet: Address,
    (horizon_s, margin): (u64, u64),
) -> GatewayResult<Vec<Approval>> {
    let ctx = &q.ctx;
    let build = dry_build::build(q, req, route, wallet, DryMode::AsTrade);
    let (ready, futile) = approve_ahead::scope(margin, build).await;
    let approvals = match &ready?.built {
        Built::One(p) => p.approvals.clone(),
        // Режим AsTrade — развёрнутый исполнитель (подмены кода нет).
        Built::Exec(x) if x.over.is_empty() => x.approvals.clone(),
        Built::Exec(_) | Built::Many(_) => return Ok(Vec::new()),
    };
    if approvals.is_empty() {
        if futile {
            let exp = ctx.int("dex.permit2_expiration_s")?;
            approve_ahead::futile(ctx, wallet, margin, exp).await;
        }
        return Ok(approvals);
    }
    // Ревью t238: среди разрешений есть Permit2 (транзакция не на контракт монеты — wallet/approve.rs permit2_approve
    // шлёт её на Permit2) — его срок «сейчас + dex.permit2_expiration_s» должен пережить ожидание до продажи: иначе
    // заранее не шлём, продажа сделает своё разрешение.
    let coin = req.asset.contract;
    if approvals.iter().any(|(to, _)| Some(*to) != coin) {
        let exp = ctx.int("dex.permit2_expiration_s")?;
        if horizon_s >= exp {
            return Err(ctx.err(
                ErrorCode::NotApplicable,
                format!(
                    "срок разрешения Permit2 {exp} с (dex.permit2_expiration_s) не больше ожидания до продажи \
                     {horizon_s} с — разрешение истечёт раньше продажи"
                ),
            ));
        }
    }
    Ok(approvals)
}

//! Файл: venues/bsc_dex/exec/settlement_approve.rs
//! Что делает: решение Тиграна 28.11.2026 — разрешение (ERC-20 approve / Permit2.approve) денежного шага круга Base и
//! Ethereum отдельной обычной транзакцией перед обменом. Какие разрешения и кому — решает сборка плана сделки, как у
//! обычной сделки BSC (exec/plan.rs, wallet/approve.rs, wallet/approve_executor.rs; размер — dex.approve_unlimited);
//! отправка — тем же механизмом площадки (exec/swap_send.rs send_approvals → exec/txs.rs: nonce, газ по dex.gas_mode,
//! L1-плата OP Stack, квитанция, отмена по send.max_wait_blocks, голова опроса ≥ блока approve). Здесь — только связь с
//! журналом шага: nonce и хеш каждого разрешения сохраняются до отправки под своей частью шага
//! (gateway/settlement_intent.rs part), ключ шага остаётся транзакции обмена. Часть уже записана (сбой, перезапуск),
//! а свежая сборка на узле разрешения не показала — второго разрешения нет, своп не ставится.
//! Кто вызывает: exec/swap_send.rs (send_approvals), exec/settlement_swap.rs (marker — active).
//! От чего зависит: gateway/settlement_intent.rs, ctx.rs.
//! Настройки: нет (через сборку и отправку — dex.approve_unlimited, dex.permit2_expiration_s, send.*, channel.*).

use alloy_primitives::Address;
use std::future::Future;

use super::super::ctx::Ctx;
use crate::gateway::errors::{ErrorCode, GatewayResult};

tokio::task_local! { static APPROVING: (); }

/// Идёт ли сейчас отправка разрешения денежного шага (для отметки транзакции, settlement_swap.rs marker). Ошибок нет.
pub(super) fn active() -> bool {
    APPROVING.try_with(|_| ()).is_ok()
}

/// Что делает: одна транзакция разрешения внутри денежного шага (решение Тиграна 28.11.2026). Её nonce и хеш
/// сохраняются до отправки под частью шага (settlement_intent::part, имя — approval_part); если эта часть уже
/// записана (сбой или перезапуск, а свежий allowance на узле разрешения не показал), второй транзакции нет.
/// Вне денежного шага — отправка как есть (BSC, пачки, sell_approve не меняются).
/// Принимает: контекст, разрешение (контракт, calldata), отправку. Возвращает: итог отправки.
/// Ошибки: OutcomeUnknown (часть уже отправлялась — с её nonce и хешем), Internal (журнал), ошибки отправки.
pub(super) async fn approval<T>(
    ctx: &Ctx,
    (to, data): (Address, &[u8]),
    f: impl Future<Output = GatewayResult<T>>,
) -> GatewayResult<T> {
    use crate::gateway::settlement_intent as intent;
    if !intent::active() {
        return f.await;
    }
    let part = approval_part(to, data);
    if let Some(prior) = intent::part_prior(&part)
        .await
        .map_err(|e| ctx.err(ErrorCode::Internal, e))?
    {
        let sent = prior.lookup.venue_ref.clone().unwrap_or_default();
        return Err(ctx
            .err(
                ErrorCode::OutcomeUnknown,
                format!(
                    "Разрешение этого шага уже отправлялось (tx {sent}), а allowance на узле его не показывает — \
                     второе разрешение не отправляется, своп не ставится; требуется сверка"
                ),
            )
            .pending(prior.lookup));
    }
    intent::part(&part, APPROVING.scope((), f)).await
}

/// Имя части шага для разрешения: контракт, селектор и первый аргумент (spender у ERC-20 approve, токен у
/// Permit2.approve) и признак «второй аргумент ноль» (сброс до нуля у токенов из dex.approve_reset_tokens). Сумма в
/// имя не входит: после перезапуска сумма плана может быть другой, а повтор того же разрешения недопустим.
/// Ошибок нет. ABI: ERC-20 approve(address,uint256) — EIP-20; Permit2 approve(address,address,uint160,uint48) —
/// IAllowanceTransfer (ссылки — wallet/approve.rs).
pub(super) fn approval_part(to: Address, data: &[u8]) -> String {
    let head = alloy_primitives::hex::encode(data.get(..36).unwrap_or(data));
    let reset = data.get(36..68).is_some_and(|w| w.iter().all(|b| *b == 0));
    format!(
        "approve/{to:#x}/{head}/{}",
        if reset { "reset" } else { "set" }
    )
}

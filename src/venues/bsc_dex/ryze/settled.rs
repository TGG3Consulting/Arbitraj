//! Файл: venues/bsc_dex/ryze/settled.rs
//! Что делает: «устоявшийся» блок для восстановления Ryze после срока поручения (аудит RFQ 28.11.2026, п. 19). Раньше
//! вывод «срок истёк, nonce не израсходован / израсходован чужим поручением» делался только по финализированному блоку:
//! на Base финализация идёт за L1 (десятки минут), и денежный шаг всё это время висел в «исход неизвестен». Теперь —
//! выше из двух: финализированный блок или блок на глубине send.deposit_confirmations от последнего (та же глубина,
//! что у зачисления в кошелёк, wallet/transfer_status.rs), при подтверждённой каноничности последнего блока (повторное
//! чтение по номеру даёт тот же хеш). Не задана send.deposit_confirmations — как раньше, финализированный блок.
//! Начало поиска (marker.start / start_hash) по-прежнему финализированный якорь поручения.
//! Кто вызывает: ryze/recovery.rs (reconcile), ryze/chain.rs (unused_after_deadline), ryze/other.rs (consumed).
//! От чего зависит: quote/white_state.rs (head), ctx.rs.
//! Настройки: send.deposit_confirmations [площадка DEX].
use super::super::{
    ctx::Ctx,
    quote::white_state::{self, Head},
};
use crate::gateway::errors::GatewayResult;

/// Что делает: устоявшийся блок (шапка). Принимает: окружение. Возвращает: заголовок блока. Ошибки: узел.
pub(super) async fn head(ctx: &Ctx) -> GatewayResult<Head> {
    let fin = white_state::head(ctx, "finalized").await?;
    let Ok(need) = ctx.int("send.deposit_confirmations") else {
        return Ok(fin);
    };
    let latest = white_state::head(ctx, "latest").await?;
    let Some(depth) = latest.number.to::<u64>().checked_sub(need) else {
        return Ok(fin);
    };
    if depth <= fin.number.to::<u64>() {
        return Ok(fin);
    }
    let deep = white_state::head(ctx, &format!("{depth:#x}")).await?;
    let again = white_state::head(ctx, &format!("{:#x}", latest.number)).await?;
    if again.hash != latest.hash {
        return Ok(fin);
    }
    Ok(deep)
}

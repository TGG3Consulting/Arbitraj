//! Условия, при которых ордер Tristero можно подписать: одни и те же при котировке (market.rs) и повторно прямо перед
//! подписью под очередью кошелька (execute.rs) — В5 критики 23.12.2026.
//! Проверки: шлюз подписи (accepted.rs), роутер и keccak его кода на блоке, срок ордера, запас сроков выяснения исхода,
//! баланс кошелька сверх монет под другими живыми подписями, разрешение Permit2, свободный nonce; отдельно
//! untaxed — у монеты измерен нулевой налог (В11).
//! Кто вызывает: market.rs, execute.rs. От чего зависит: accepted.rs, ledger.rs, pools/{dagrow, solidly_classic_factory}.rs.
//! Настройки: tristero.contracts, tristero.min_validity_ms, tristero.max_lifetime_sec, tristero.settle_margin_s,
//! risk.outcome_max_s, risk.outcome_poll_s.
use super::{Config, accepted, ledger, wire::Order};
use crate::{
    core::types::{CheckState, TokenTaxes},
    venues::bsc_dex::{
        ctx::Ctx,
        node::call::canonical,
        pools::{dagrow, solidly_classic_factory},
        quote::white_state::Head,
    },
};
use alloy_primitives::{Address, U256};
use serde_json::Value;

alloy::sol! { function nonceBitmap(address owner, uint256 wordPos) view returns (uint256); }

/// Что делает: использован ли unordered nonce Permit2 на блоке. Принимает: блок — номер или {blockHash}. Ошибки: узел.
pub(super) async fn used(
    ctx: &Ctx,
    (permit2, owner, nonce): (Address, Address, U256),
    at: &Value,
) -> crate::gateway::errors::GatewayResult<bool> {
    let word = canonical(ctx, at, permit2, nonceBitmapCall { owner, wordPos: nonce >> 8 }).await?;
    Ok(word.bit((nonce & U256::from(255)).to::<usize>()))
}

/// Что делает: измерен ли у монеты нулевой налог. С налогом роутер получит меньше суммы ордера, и списание с выплатой не
/// сойдутся. Смотрит саму проверку, а не direct::taxes: та у продажи выхода отвечает нулём и за непройденную проверку.
/// Принимает: состояние проверки налога монеты (None — монеты нет в проверках). Ошибки: причина отказа.
pub(super) fn untaxed(state: Option<&CheckState<TokenTaxes>>) -> Result<(), String> {
    let Some(CheckState::Known(t)) = state else {
        return Err("налог монеты не измерен".into());
    };
    if t.buy_pct.is_zero() && t.sell_pct.is_zero() && t.transfer_pct.is_zero() {
        return Ok(());
    }
    Err("у монеты есть налог — роутер получит меньше суммы ордера".into())
}

/// Что делает: сроки ордера против настроек. Принимает: контекст, время сети (с), срок ордера (с).
/// Ошибки: какой предел нарушен. risk.outcome_max_s меньше срока с запасом — ядро отдало бы сделку человеку раньше,
/// чем цепь решит исход, поэтому такой ордер не подписывается.
pub(super) fn timely(ctx: &Ctx, block_time: u64, deadline: u64) -> Result<(), String> {
    let int = |k: &str| ctx.int(k).map_err(|e| e.message);
    let (min_ms, life) = (int("tristero.min_validity_ms")?, int("tristero.max_lifetime_sec")?);
    let (margin, max) = (int("tristero.settle_margin_s")?, int("risk.outcome_max_s")?);
    int("risk.outcome_poll_s")?;
    if margin == 0 {
        return Err("tristero.settle_margin_s = 0: «не исполнен» без запаса на откат блока не решается".into());
    }
    let now = block_time.max(chrono::Utc::now().timestamp().max(0) as u64);
    let left = deadline.saturating_sub(now);
    if left == 0 || left.saturating_mul(1000) < min_ms || left > life {
        return Err("остаток срока ордера вне [tristero.min_validity_ms, tristero.max_lifetime_sec]".into());
    }
    if left.saturating_add(margin) > max {
        return Err("risk.outcome_max_s меньше срока ордера с запасом tristero.settle_margin_s".into());
    }
    Ok(())
}

/// Что делает: можно ли подписать ордер на блоке h. Ошибки: причина отказа (без меняющихся сумм — rfq_skip.rs).
pub(super) async fn eligible(ctx: &Ctx, o: &Order, h: Head) -> Result<(), String> {
    let cfg = Config::read(ctx).ok_or("tristero.contracts не задана или не по формату")?;
    if (cfg.chain, cfg.permit2) != (o.chain, o.permit2) {
        return Err("сеть или Permit2 изменились".into());
    }
    let keccak = cfg.router(o.q.router).ok_or_else(|| format!("роутер {} нет в tristero.contracts", o.q.router))?;
    accepted::open(&accepted::ROWS, o.chain)?.allows(&o.q, keccak)?;
    timely(ctx, h.timestamp.to(), o.q.deadline)?;
    let at = h.selector();
    let say = |e: crate::gateway::errors::GatewayError| e.message;
    solidly_classic_factory::bind(ctx, o.q.router, keccak, None, &at).await.map_err(say)?;
    let held = ledger::held(ctx, o.q.src);
    let (balance, allowance, spent) = tokio::try_join!(
        dagrow::balance(ctx, o.q.src, o.owner, &at),
        dagrow::allowance(ctx, o.q.src, o.owner, o.permit2, &at),
        used(ctx, (o.permit2, o.owner, o.nonce), &at)
    )
    .map_err(say)?;
    if balance < o.amount.saturating_add(held) || allowance < o.amount {
        return Err("нет свободного баланса или разрешения Permit2 кошелька (approve ставит владелец)".into());
    }
    if spent {
        return Err("nonce Permit2 уже использован".into());
    }
    Ok(())
}

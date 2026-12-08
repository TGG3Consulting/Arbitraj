//! Файл: venues/bingx/deposit_hold.rs
//! Что делает: удержания вывода BingX (решение 514, 08.12.2026) — входящие депозиты, ещё не подтверждённые до
//! разблокировки. Живой случай 08.12: с 12:45 на BingX шли 7 наших депозитов CP; любой вывод (DEOD, SHOPINX — другие
//! монеты) получал 100437 «You have a deposit that has not been completed… withdrawals will only be allowed after the
//! deposit is fully confirmed». Раньше у BingX withdraw_hold отвечал «неизвестно» и предпроверка пропускала сделку.
//! Правило (по документации, api-ai-skills skills/spot-wallet/api-reference.md, «Query Deposit History»):
//! «unlockConfirm — Required confirmations to unlock the deposit», «confirmTimes — Current confirmation count / required
//! confirmations (e.g., "3/12")», «status: 0=In progress». Удержание — запись, у которой:
//!   - status 0 («In progress» / docs-v3 «в процессе»), или
//!   - confirmTimes есть и подтверждений меньше нужного (x < y) или поле не вида «x/y» (transfers.rs, тот же разбор), или
//!   - status 6 без confirmTimes (docs-v3: «есть в сети», ещё не зачислен; api-ai-skills: «Chain confirmed» — источники
//!     расходятся, принято строже: без числа подтверждений полным не считается).
//! status 1 (docs-v3 — зачислен) и 6 с полным confirmTimes — не удержание; status 2 («Wrong amount») — не удержание
//! (депозит не будет разблокирован). Другой status — BadResponse (не торгуем вслепую).
//! Как BingX считает сумму, которую держит (вся сумма вывода или только монета депозита), в документации НЕТ —
//! ответ 100437 запрещает ЛЮБОЙ вывод; строгий режим — настройка ядра venue.withdraw_hold_mode = any.
//! Окно: параметры startTime/endTime не задаются (как deposit_status в transfers.rs) — умолчание API, limit 1000.
//! Кто вызывает: mod.rs (withdraw_hold из контракта).
//! От чего зависит: rest.rs, num.rs, transfers.rs (confirmations_complete), ctx.rs, errors.rs, core/types (WithdrawHold).
//! Настройки: нет своих.
//!
//! Официальная документация: GET /openApi/api/v3/capital/deposit/hisrec — «Rate limit: 10 requests/s per UID. API Key
//! permission: Read», ответ — голый массив записей (insertTime, amount, coin, network, txId, status, unlockConfirm,
//! confirmTimes).

use reqwest::Method;
use serde_json::Value;

use crate::core::types::{HoldItem, WithdrawHold};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::transfers::confirmations_complete;
use super::{num, rest};

/// Удержания вывода сейчас: незавершённые депозиты истории BingX. Возвращает: список (пусто — незавершённых нет).
/// Ошибки: ключ, права, связь, лимит частоты, непонятный ответ (BadResponse).
pub async fn withdraw_hold(ctx: &Ctx) -> GatewayResult<WithdrawHold> {
    let data = rest::signed(
        ctx,
        Method::GET,
        "/openApi/api/v3/capital/deposit/hisrec",
        vec![],
        Op::Other,
    )
    .await?;
    parse(&data)
}

/// Разбор ответа deposit/hisrec в удержания по правилу шапки. Принимает: ответ (массив записей). Возвращает:
/// удержания. Ошибки: BadResponse — не массив, нет status / coin / amount, неизвестный status.
pub fn parse(data: &Value) -> GatewayResult<WithdrawHold> {
    let list = data
        .as_array()
        .ok_or_else(|| errors::bad("история депозитов не массив", &data.to_string()))?;
    let mut items = vec![];
    for rec in list {
        let held = match num::int(rec, "status")? {
            0 => true,
            1 => confirmations_complete(rec) == Some(false),
            2 => false,
            6 => confirmations_complete(rec) != Some(true),
            other => {
                return Err(errors::bad(
                    &format!("неизвестный статус депозита {other}"),
                    &rec.to_string(),
                ));
            }
        };
        if !held {
            continue;
        }
        let coin = num::text(rec, "coin")?;
        let amount = num::dec(rec, "amount")?;
        let field = |f: &str| num::text_opt(rec, f).unwrap_or_else(|| "не указано".into());
        items.push(HoldItem {
            reason: format!(
                "депозит {amount} {coin} не завершён (подтверждений {}, нужно для разблокировки {}, сеть {}) — \
                 BingX не даёт выводить до полного подтверждения (код 100437)",
                field("confirmTimes"),
                field("unlockConfirm"),
                field("network")
            ),
            asset: coin,
            amount,
        });
    }
    Ok(WithdrawHold::of(items))
}

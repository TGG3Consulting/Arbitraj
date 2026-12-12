//! Файл: venues/bingx/fund_move.rs
//! Что делает: перевод зачисленного депозита с фондового счёта BingX на спот (решение 102). Депозит по сети BSC
//! BingX зачисляет на фондовый счёт (Funding Account), а торгует и считает баланс бот на споте
//! (GET /openApi/spot/v1/account/balance, account.rs) — без перевода монеты сделки DEX → BingX не продать,
//! а возвращённые USDT не видны для покупки.
//! Кто вызывает: mod.rs (deposit_to_trading контракта — после зачисления перевода, core/transfer_credit.rs).
//! От чего зависит: rest.rs, num.rs, ctx.rs, errors.rs.
//! Настройки: venue.deposit_to_spot [bingx] (да — переводить; нет или не задано — не переводить).
//!
//! Официальная документация (BingX api-ai-skills, skills/fund-account/api-reference.md и
//! skills/spot-account/api-reference.md, «Transfer Assets Between Account Types»):
//! - POST /openApi/api/asset/v1/transfer — fromAccount (fund — Funding Account, spot — Spot Account, …),
//!   toAccount (то же), asset (например USDT), amount; ответ data.tranId (docs-v3 «Asset Transfer New» — transferId,
//!   читаются оба). Лимит 2 запроса/с на UID.
//! - Право ключа — «универсальный перевод» (код 4 в GET /openApi/v1/account/apiPermissions, account.rs).
//!   https://github.com/BingX-API/api-ai-skills/blob/main/skills/fund-account/api-reference.md

use reqwest::Method;
use rust_decimal::Decimal;

use crate::core::types::Asset;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Счёт-источник и счёт-получатель — значения fromAccount / toAccount из документации.
const FROM_ACCOUNT: &str = "fund";
const TO_ACCOUNT: &str = "spot";

/// Переводит amount монеты с фондового счёта на спот, если включено venue.deposit_to_spot.
/// Принимает: монету (тикер BingX), сумму зачисления. Возвращает: None — перевод выключен; Some(текст) — переведено
/// (с tranId BingX). Ошибки: сумма не больше нуля, ключи, связь, отказ BingX (код и текст BingX).
pub async fn to_spot(ctx: &Ctx, asset: &Asset, amount: Decimal) -> GatewayResult<Option<String>> {
    // Не задано — функция не работает (CLAUDE.md: не задан параметр — функция не работает).
    if !ctx.flag("venue.deposit_to_spot").unwrap_or(false) {
        return Ok(None);
    }
    transfer(ctx, asset, amount).await.map(Some)
}

/// Решение 518: перевод fund → spot через книгу денег сделки (gateway/fund_book_run.rs): Moving до POST, успех — вся
/// сумма (OnTradingAcc), отказ — шаг снят, без ответа — Unknown и тревога. Поиска в истории нет: Query Asset Transfer
/// Records GET /openApi/api/v3/asset/transfer (api-ai-skills, fund-account/api-reference.md, 10/с на UID) требует type
/// или tranId, значения type для fund → spot в документации не перечислены, tranId при неизвестном исходе у нас нет —
/// до записанного ответа API (docs/TASKS.md). Принимает: монету, сумму. Возвращает: текст. Ошибки: как post_transfer.
pub async fn transfer(ctx: &Ctx, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
    use crate::gateway::fund_book_run as run;
    let mv = run::to_trading(&ctx.venue().0, &asset.ticker, (FROM_ACCOUNT, TO_ACCOUNT), amount);
    let search = run::search_of(&ctx.settings, ctx.at());
    run::run_text(mv, post_transfer(ctx, asset, amount), run::not_applicable, search).await
}

/// Решение 174: тот же перевод без условия venue.deposit_to_spot — для явного действия человека (кнопка «Продать»
/// панели «Балансы», «Продать сейчас» по монете на фонде; контракт move_to_trading). Принимает: монету, сумму.
/// Возвращает: текст перевода. Ошибки: как у to_spot.
async fn post_transfer(ctx: &Ctx, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
    if amount <= Decimal::ZERO {
        return Err(ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!(
                "Перевод на спот не отправлен: сумма {amount} {} не больше нуля",
                asset.ticker
            ),
        )));
    }
    let params = vec![
        ("fromAccount", FROM_ACCOUNT.to_string()),
        ("toAccount", TO_ACCOUNT.to_string()),
        ("asset", asset.ticker.clone()),
        ("amount", amount.normalize().to_string()),
    ];
    let data = rest::signed(
        ctx,
        Method::POST,
        "/openApi/api/asset/v1/transfer",
        params,
        // Деньги двигаются: без ответа итог неизвестен (OutcomeUnknown), на резервный адрес не повторяем.
        Op::Move,
    )
    .await?;
    // Источники расходятся в имени поля: api-ai-skills — data.tranId, docs-v3 («Asset Transfer New») — transferId.
    // Читаются оба (только для текста журнала); живой записи ответа нет.
    let id = num::text_opt(&data, "tranId")
        .or_else(|| num::text_opt(&data, "transferId"))
        .unwrap_or_else(|| "—".into());
    Ok(format!(
        "BingX: {} {} переведено с фондового счёта на спот (tranId {id})",
        amount.normalize(),
        asset.ticker
    ))
}

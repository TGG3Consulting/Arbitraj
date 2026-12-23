//! Файл: venues/bsc_dex/exec/flash/onchain.rs
//! Что делает: решение 566 (4.5, 4.9; И15, Н5, Н24) — сверка заёмщика FlashCycle кошелька в сети: код по адресу =
//! contracts/out/flash/FlashCycle.bin-runtime; слот 0 (owner) = кошелёк; слот 1 (executor) = заёмщик.create(1) (EIP-161:
//! первый CREATE контракта — nonce 1); исполнитель внутри — сверка исполнителя (exec/executor/onchain.rs inspect: код
//! v5 / v6, у v6 движок, владелец исполнителя = ЗАЁМЩИК). Итог (успех — до конца процесса, отказ) помнится картой по (площадка, chainId, кошелёк,
//! заёмщик, поколение настроек) — Н24: при X кошельках, чередующихся по сделкам, код с узла на пути сделки не
//! перечитывается; Н5: повторных безуспешных сверок нет до смены настроек. Успех пишется в запись кошелька
//! (исполнитель и версия — признак «допущен», settings/accounts/edit_flash.rs), отказ снимает допуск.
//! Кнопка «Проверить подключение» заёмщика — probe (сверка без памяти, по записанному адресу, даже не сверенному).
//! Кто вызывает: exec/cycle_flash.rs (ensure), exec/executor/onchain.rs (warm при допущенном заёмщике — Н5),
//! venue_flash.rs (check_borrower → probe), exec/flash/deploy.rs (inspect после развёртывания).
//! От чего зависит: exec/flash/code.rs, exec/executor/onchain.rs (inspect), node/rpc.rs, wallet/signer.rs,
//! settings/accounts/edit_flash.rs.
//! Настройки: нет (адрес — запись кошелька).
//!
//! eth_getCode / eth_getStorageAt — execution-apis 16caee27 src/eth/state.yaml.

use std::collections::BTreeMap;
use std::sync::Mutex;

use alloy_primitives::{Address, B256, Bytes};
use serde_json::json;

use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::ctx::Ctx;
use super::super::super::node::rpc;
use super::super::super::wallet::signer;
use super::super::executor::code::Version;
use super::code;

type Key = (&'static str, Option<u64>, Address, Address, u64);
type Verdict = Result<(Address, Version), String>;
/// Итоги сверки по (площадка, chainId, кошелёк, заёмщик, поколение настроек) — Н24. Решение 584 (Д4): успех годен до конца
/// процесса, в любом поколении — у FlashCycle нет сеттеров, код и слоты не меняются (contracts/FlashCycle.sol); отказ — до
/// смены настроек.
static CHECKED: Mutex<BTreeMap<Key, Verdict>> = Mutex::new(BTreeMap::new());

/// Итог сверки пары в памяти: успех любого поколения, иначе — итог текущего. Ошибок нет.
fn known(ctx: &Ctx, borrower: Address, wallet: Address) -> Option<Verdict> {
    let (chain, generation) = (ctx.chain_id(), ctx.settings.generation());
    let m = CHECKED.lock().unwrap_or_else(|p| p.into_inner());
    m.range((ctx.place.id, chain, wallet, borrower, 0)..=(ctx.place.id, chain, wallet, borrower, u64::MAX))
        .find(|((.., g), v)| v.is_ok() || *g == generation)
        .map(|(_, v)| v.clone())
}

/// Что делает: сверка с узла без памяти. Принимает: адрес заёмщика, кошелёк. Возвращает: Ok(Ok((исполнитель, версия,
/// текст))) или Ok(Err(точная причина)). Ошибки: Internal (артефакт), узел.
pub async fn inspect(ctx: &Ctx, borrower: Address, wallet: Address) -> GatewayResult<Result<(Address, Version, String), String>> {
    let internal = |w: String| ctx.err(ErrorCode::Internal, w);
    let have: Bytes = rpc::call(ctx, "eth_getCode", json!([borrower, "latest"])).await?;
    if have.is_empty() {
        return Ok(Err(format!("по адресу заёмщика {borrower:#x} нет кода контракта")));
    }
    let want = code::runtime().map_err(internal)?;
    if have != want {
        return Ok(Err(format!(
            "код по адресу {borrower:#x} ({} байт) не совпал с contracts/out/flash/FlashCycle.bin-runtime ({} байт)",
            have.len(),
            want.len()
        )));
    }
    let (s_owner, s_exec) = code::slots().map_err(internal)?;
    let word = |slot: B256| async move { rpc::call::<B256>(ctx, "eth_getStorageAt", json!([borrower, slot, "latest"])).await };
    let owner = Address::from_word(word(s_owner).await?);
    if owner != wallet {
        return Ok(Err(format!("владелец заёмщика {owner:#x} — не кошелёк бота {wallet:#x}")));
    }
    let exec = Address::from_word(word(s_exec).await?);
    if exec != borrower.create(1) {
        return Ok(Err(format!("исполнитель заёмщика {exec:#x} ≠ адресу первого CREATE заёмщика {:#x}", borrower.create(1))));
    }
    match super::super::executor::onchain::inspect(ctx, exec, borrower).await? {
        Ok((text, v @ (Version::V5 | Version::V6 | Version::V7), _)) => Ok(Ok((
            exec,
            v,
            format!("заёмщик {borrower:#x}: код совпал с репозиторием, владелец — кошелёк бота {wallet:#x}; {text}"),
        ))),
        Ok((_, v, _)) => Ok(Err(format!("исполнитель заёмщика версии {} — нужен v5, v6 или v7", v.label()))),
        Err(why) => Ok(Err(format!("исполнитель заёмщика {exec:#x}: {why}"))),
    }
}

/// Что делает: заёмщик кошелька сверен (память — карта Н24; нет итога — сверка с узла и запись в кошелёк). Принимает:
/// заёмщика, кошелёк. Возвращает: (исполнитель, версия). Ошибки: InvalidAddress — сверка не прошла (причина; до смены
/// настроек повторно не сверяется — Н5), Internal, узел.
pub async fn ensure(ctx: &Ctx, borrower: Address, wallet: Address) -> GatewayResult<(Address, Version)> {
    let key = (ctx.place.id, ctx.chain_id(), wallet, borrower, ctx.settings.generation());
    let v = match known(ctx, borrower, wallet) {
        Some(v) => v,
        None => {
            let v = inspect(ctx, borrower, wallet).await?.map(|(x, ver, _)| (x, ver));
            remember(ctx, borrower, &v).await;
            CHECKED.lock().unwrap_or_else(|p| p.into_inner()).insert(key, v.clone());
            v
        }
    };
    v.map_err(|why| {
        ctx.err(
            ErrorCode::InvalidAddress,
            format!("заёмщик FlashCycle кошелька «{}»: {why} — займа нет", ctx.wallet_name()),
        )
    })
}

/// Что делает: суд (а) Wrap::Flash — пара (кошелёк, заёмщик) сверена успешно в этом процессе (только память,
/// без узла и без ключа). Возвращает: кошелёк-владелец заёмщика. Ошибок нет: нет успешной сверки — None.
pub fn verified(ctx: &Ctx, borrower: Address) -> Option<Address> {
    let chain = ctx.chain_id();
    let m = CHECKED.lock().unwrap_or_else(|p| p.into_inner());
    m.iter()
        .find(|((at, c, _, b, _), v)| *at == ctx.place.id && *c == chain && *b == borrower && v.is_ok())
        .map(|((_, _, w, _, _), _)| *w)
}

/// Что делает: тест — итог сверки пары в памяти (как после ensure). Ошибок нет.
#[cfg(test)]
pub fn remember_for_test(ctx: &Ctx, wallet: Address, borrower: Address, exec: Address) {
    let key = (ctx.place.id, ctx.chain_id(), wallet, borrower, ctx.settings.generation());
    CHECKED.lock().unwrap_or_else(|p| p.into_inner()).insert(key, Ok((exec, Version::V6)));
}

/// Что делает: Н5 — прогрев сверки допущенного заёмщика кошелька окружения (смена настроек каналов, atomic_tip.rs →
/// executor/onchain.rs warm). Ошибок нет.
pub async fn warm(ctx: &Ctx) {
    let Some((borrower, _, _)) = ctx.borrower() else { return };
    if let Ok(wallet) = signer::address(ctx) {
        let _ = ensure(ctx, borrower, wallet).await;
    }
}

/// Что делает: итог сверки — в запись кошелька (успех: исполнитель и версия — «допущен»; отказ: сброс — не допущен).
/// Сбой записи — в журнал. Ошибок нет.
async fn remember(ctx: &Ctx, borrower: Address, v: &Verdict) {
    let Ok(w) = ctx.wallet() else { return };
    let checked = match v {
        Ok((x, ver)) => (Some(format!("{x:#x}")), Some(ver.label().to_string())),
        Err(_) => (None, None),
    };
    let b = format!("{borrower:#x}");
    let acc = ctx.settings.accounts();
    if let Err(e) = acc.set_borrower_checked(ctx.place.id, &w.id, &b, checked, "сверка заёмщика").await {
        let text = format!("итог сверки заёмщика {b} не записан у кошелька «{}»: {e}", w.name);
        ctx.log(crate::storage::journal::Level::Error, "dex.borrower", text, None).await;
    }
}

/// Что делает: кнопка «Проверить подключение» заёмщика: «Подключено …» или точная причина (заёмщик не записан, Б3,
/// ключ, нет кода, код не тот, владельцы, исполнитель, узел). Итог пишется в запись кошелька и в память. Ошибок нет.
pub async fn probe(ctx: &Ctx) -> ConnectionCheck {
    let res = async {
        let w = ctx.wallet().map_err(|e| e.message)?;
        let Some(f) = w.flash.get(ctx.place.id) else {
            return Err(format!("у кошелька «{}» не записан заёмщик FlashCycle (экран «Маппинг кошельков»)", w.name));
        };
        if let Some(why) = ctx.settings.accounts().flash_refusal(&w.id) {
            return Err(why);
        }
        let borrower: Address = f.borrower.parse().map_err(|_| format!("заёмщик {} — не адрес", f.borrower))?;
        let wallet = signer::address(ctx).map_err(|e| e.message)?;
        let v = inspect(ctx, borrower, wallet).await.map_err(|e| e.message)?;
        let short = v.clone().map(|(x, ver, _)| (x, ver));
        remember(ctx, borrower, &short).await;
        let key = (ctx.place.id, ctx.chain_id(), wallet, borrower, ctx.settings.generation());
        CHECKED.lock().unwrap_or_else(|p| p.into_inner()).insert(key, short);
        v.map(|(_, _, text)| text)
    }
    .await;
    match res {
        Ok(s) => ConnectionCheck { ok: true, details: format!("Подключено: {s}") },
        Err(why) => ConnectionCheck { ok: false, details: why },
    }
}

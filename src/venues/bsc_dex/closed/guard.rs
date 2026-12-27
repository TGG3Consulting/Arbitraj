//! Файл: venues/bsc_dex/closed/guard.rs
//! Что делает: решение 627 — защита от строителя, который включил откат. Транзакция ушла только бандлами без разрешённых
//! откатов, а в блоке лежит с status 0 — строитель правила бандла не соблюл. Кто собрал блок, видно по extraData; «кто
//! принял» не годится: принимают все. Такой строитель выключается до человека, владельцу — событие send.private_reverted.
//! Блок собран не нашим строителем или не прочитан — выключаются все: транзакция ушла не туда, куда её отдавали.
//! Решение 667: выключается только для той цели, чья транзакция откатилась: откат круга DEX ↔ DEX — channel.off_for_cycles,
//! откат покупки — channel.off_for_buys, продажи — channel.off_for_sells (670). channel.enabled = нет ставит человек, и оно действует на
//! все. Решение 670: открытого пути нет, поэтому последнего готового строителя у продаж защита не выключает — откат стоит газа, а
//! монета, которую нечем продать, дороже. Покупки и круги без строителей стоят.
//! Решение 730: откат разрешения (approve) никого не выключает (approval) — оно уходит с целью продажи, и защита закрыла бы строителя продажам.
//! Кто вызывает: closed/{after, watch}.rs. От чего зависит: closed/builders.rs, node/rpc.rs, send/stats.rs,
//! closed/path.rs (Purpose), settings/store.rs. Настройки: channel.enabled; пишет channel.off_for_buys, channel.off_for_sells,
//! channel.off_for_cycles [строитель].

use std::time::Duration;

use alloy_primitives::{B256, Bytes};
use serde::Deserialize;
use serde_json::json;

use crate::gateway::events::MarketEvent;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::{call::block_tag, rpc};
use super::super::send::stats::Stats;
use super::builders::{self, Builder};
use super::path::Purpose;

/// Кто меняет настройку (журнал настроек).
const BY: &str = "защита решения 627: строитель включил откат";
/// Проверка «останется ли готовый строитель» и запись отметки — под одним замком: два отката разом не выключат двух последних.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Попыток прочитать блок: узел мог ещё не отдать его.
const TRIES: u32 = 5;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Block {
    extra_data: Bytes,
}

/// Строитель блока `number`. Возвращает: Ok(None) — не наш. Ошибки: блок не прочитан — причина.
pub async fn builder_of(ctx: &Ctx, number: u64) -> Result<Option<&'static Builder>, String> {
    let mut why = String::new();
    for _ in 0..TRIES {
        match rpc::call::<Option<Block>>(ctx, "eth_getBlockByNumber", json!([block_tag(number), false])).await {
            Ok(Some(b)) => return Ok(builders::of_block(&b.extra_data)),
            Ok(None) => why = "узел не отдал блок".into(),
            Err(e) => why = e.message,
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(why)
}

/// Закрытая транзакция `hash` цели `purpose` откатилась в блоке `number` (см. шапку). Ошибок нет: не записалось — в журнал и в
/// событие.
pub async fn reverted(ctx: Ctx, stats: Stats, hash: B256, number: u64, purpose: Purpose) {
    let found = builder_of(&ctx, number).await;
    let (mut off, mut who): (Vec<&Builder>, String) = match &found {
        Ok(Some(b)) => (vec![*b], format!("блок собрал {}, он выключен", b.title)),
        Ok(None) => (builders::ALL.iter().collect(), "блок собрал чужой строитель, выключены все".into()),
        Err(e) => (builders::ALL.iter().collect(), format!("строитель блока не прочитан ({e}), выключены все")),
    };
    let turn = ONE.lock().await;
    if purpose == Purpose::Sell && !builders::ALL.iter().any(|b| !off.iter().any(|x| x.id == b.id) && b.lane_for(&ctx, purpose).is_ok()) {
        off.clear();
        who = "других готовых строителей у продаж нет, поэтому никто не выключен: открытым каналом продажа не уходит".into();
    }
    let kept = off.is_empty();
    let mut failed = Vec::new();
    for b in off {
        let scope = Scope::Channel(b.id.into());
        if !matches!(ctx.settings.flag_in("channel.enabled", &scope), Ok(true)) {
            continue;
        }
        if let Err(e) = ctx.settings.set(purpose.off(), scope, Some(json!(true)), BY).await {
            failed.push(format!("{}: {e:?}", b.id));
        }
    }
    drop(turn);
    let mut text = format!(
        "Закрытая транзакция {hash} откатилась в блоке {number} — газ сгорел, хотя строителям включать откат не разрешено: {who}"
    );
    if !kept {
        text = format!("{text} — только {}. Включить снова — очистить {} на экране «Каналы отправки»", purpose.words(), purpose.off());
    }
    if !failed.is_empty() {
        text = format!("{text}. Не выключились, выключите вручную: {}", failed.join("; "));
    }
    ctx.log(Level::Error, "send.private_reverted", text.clone(), None).await;
    stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "send.private_reverted".into(), text });
}

/// Разрешение `hash` откатилось в блоке `number` (решение 730): строители остаются включены, в журнал — кто собрал блок. Сделке об откате
/// говорит ошибка её обмена (exec/swap_send.rs send_approvals). Ошибок нет.
pub async fn approval(ctx: Ctx, hash: B256, number: u64) {
    let who = match builder_of(&ctx, number).await {
        Ok(Some(b)) => format!("блок собрал {}", b.title),
        Ok(None) => "блок собрал чужой строитель".into(),
        Err(e) => format!("строитель блока не прочитан ({e})"),
    };
    let text = format!("Разрешение (approve) {hash} откатилось в блоке {number} — газ сгорел: {who}. Строители не выключены");
    ctx.log(Level::Error, "send.approve_reverted", text, None).await;
}

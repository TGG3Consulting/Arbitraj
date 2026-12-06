//! Файл: core/gas_buy.rs
//! Что делает: решение 497 (spec-T Б, Р13.2) — команды ядра «Купить газ» (ManualAction::BuyGas) и «Повторить вывод»
//! (ManualAction::RetryGasWithdraw): купить монету газа на бирже на сумму USDT и вывести её по сети BSC на кошелёк DEX,
//! у которого не хватает газа на отмену застрявшей транзакции. Шаги:
//! 1. одна покупка на кошелёк (повторное нажатие или вторая биржа — «уже идёт: <биржа>, <этап>»);
//! 2. план заново (core/gas_buy_plan.rs: стакан, правила пары, сеть, минимумы, точность, комиссия — данные биржи);
//! 3. адрес кошелька — у адаптера DEX из ключа кошелька (контракт wallet_address, решение 132) в момент «Да» и ещё раз
//!    перед выводом; изменился — отказ «адрес кошелька изменился — повторите»; из текста адрес не берётся;
//! 4. покупка — core/trade_ops.rs trade (лимит — худший уровень плана, бюджет — сумма USDT; ордер не исполнился —
//!    отмена, без повтора: правило шлюза);
//! 5. вывод купленного (минус торговая комиссия в монете) — существующий перевод ядра transfers::send_as биржа → кошелёк
//!    DEX (сеть BSC, точность вывода, ожидание зачисления по блокчейну, venue.status_poll_ms, transfer.max_time_s);
//!    отказ вывода — монета остаётся на бирже, «Повторить вывод» без новой покупки; адрес не в белом списке вывода
//!    биржи (код InvalidAddress адаптера, решение 411) — ясная причина;
//! 6. итог записывается (биржа, хеш вывода, сумма USDT, количество) — core/queue_gas.rs берёт его в gas.funded, когда
//!    остановленная очередь подпишет отмену после поступления (venues/bsc_dex/send/gas_feed.rs).
//!
//! Покупка газа nonce кошелька не трогает. Память покупок — на процесс.
//! Кто вызывает: core/commands.rs (run_command), core/queue_gas.rs (record), api/notify (ход — progress).
//! От чего зависит: gas_buy_plan.rs, trade_ops.rs, transfers.rs, engine.rs, gateway (wallet_address).
//! Настройки: свои — нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::types::{ManualAction, Side, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::storage::journal::Level;

use super::engine::Core;
use super::gas_buy_plan as plan;

/// Этап покупки.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Checking,
    Buying,
    /// Куплено (количество к выводу).
    Bought(Decimal),
    Withdrawing,
    /// Выведено и зачислено: хеш вывода.
    Credited(String),
    /// Куплено, вывод отклонён: количество на бирже (для «Повторить вывод»).
    WithdrawFailed(Decimal),
}

/// Покупка газа кошелька.
#[derive(Debug, Clone)]
pub struct Buy {
    pub cex: VenueId,
    pub usdt: Decimal,
    pub stage: Stage,
    /// Идёт ли сейчас команда (метка «одна операция»).
    pub busy: bool,
}

static BUYS: LazyLock<Mutex<HashMap<String, Buy>>> = LazyLock::new(Default::default);

fn buys() -> MutexGuard<'static, HashMap<String, Buy>> {
    BUYS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Этап словами. Ошибок нет.
pub fn stage_text(s: &Stage) -> String {
    match s {
        Stage::Checking => "проверка".into(),
        Stage::Buying => "покупка".into(),
        Stage::Bought(q) => format!("куплено {q}"),
        Stage::Withdrawing => "вывод".into(),
        Stage::Credited(h) => format!("зачислено (вывод {h})"),
        Stage::WithdrawFailed(q) => format!("куплено {q}, вывод отклонён"),
    }
}

/// Метка «идёт покупка газа кошелька»: снимается при выходе из любой ветки.
struct Mark(String);

impl Drop for Mark {
    fn drop(&mut self) {
        if let Some(b) = buys().get_mut(&self.0) {
            b.busy = false;
        }
    }
}

/// Ставит этап. Ошибок нет.
fn set(wallet: &str, s: Stage) {
    if let Some(b) = buys().get_mut(wallet) {
        b.stage = s;
    }
}

/// Покупка газа кошелька сейчас (экран, Telegram). Ошибок нет.
pub fn current(wallet: &str) -> Option<Buy> {
    buys().get(wallet).cloned()
}

/// Что делает: итог покупки, зачисленной на кошелёк, — для gas.funded (core/queue_gas.rs); запись забирается.
/// Возвращает: (биржа, хеш вывода, сумма USDT); None — покупки через бота не было. Ошибок нет.
pub fn take_credited(wallet: &str) -> Option<(String, String, Decimal)> {
    let mut m = buys();
    match m.get(wallet) {
        Some(Buy {
            stage: Stage::Credited(h),
            cex,
            usdt,
            busy: false,
        }) => {
            let r = (cex.0.clone(), h.clone(), *usdt);
            m.remove(wallet);
            Some(r)
        }
        _ => None,
    }
}

/// Команды «Купить газ» / «Повторить вывод». Принимает: ядро, действие, кто. Возвращает: None — действие не отсюда.
pub async fn command(core: &Core, a: &ManualAction, who: &str) -> Option<Result<String, String>> {
    match a {
        ManualAction::BuyGas {
            dex,
            wallet,
            cex,
            usdt,
        } => Some(buy(core, dex, wallet, cex, usdt, who).await),
        ManualAction::RetryGasWithdraw { dex, wallet, cex } => {
            Some(retry(core, dex, wallet, cex, who).await)
        }
        _ => None,
    }
}

/// Ставит метку «одна операция на кошелёк». Принимает: кошелёк, биржу, сумму, повтор вывода. Ошибки: уже идёт.
fn mark(wallet: &str, cex: &VenueId, usdt: Decimal, retry: bool) -> Result<Mark, String> {
    let mut m = buys();
    if let Some(b) = m.get(wallet) {
        if b.busy {
            return Err(format!(
                "Купить газ уже идёт: {}, {}.",
                b.cex.0,
                stage_text(&b.stage)
            ));
        }
        if !retry && matches!(b.stage, Stage::WithdrawFailed(_)) {
            return Err(format!(
                "Купленный газ уже лежит на {} — сначала «Повторить вывод».",
                b.cex.0
            ));
        }
        if retry && (b.cex != *cex || !matches!(b.stage, Stage::WithdrawFailed(_))) {
            return Err("Повторить вывод нечего: отклонённого вывода купленного газа нет".into());
        }
    }
    if retry {
        let b = m
            .get_mut(wallet)
            .ok_or("Повторить вывод нечего: покупки газа не было")?;
        b.busy = true;
    } else {
        m.insert(
            wallet.to_string(),
            Buy {
                cex: cex.clone(),
                usdt,
                stage: Stage::Checking,
                busy: true,
            },
        );
    }
    Ok(Mark(wallet.to_string()))
}

/// Адрес кошелька у адаптера DEX (из ключа). Ошибки: текст причины.
async fn address(core: &Core, dex: &VenueId, wallet: &str) -> Result<String, String> {
    let acc = crate::core::types::DexAccountId(wallet.to_string());
    let gw = core
        .inner
        .deps
        .gw
        .get_as(dex, Some(&acc))
        .await
        .map_err(|e| e.message)?;
    gw.wallet_address()
        .await
        .map_err(|e| format!("адрес кошелька: {}", e.message))
}

/// Покупка и вывод. Ошибки: текст причины для человека.
async fn buy(
    core: &Core,
    dex: &str,
    wallet: &str,
    cex: &str,
    usdt: &str,
    who: &str,
) -> Result<String, String> {
    let usdt: Decimal = usdt
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| format!("сумма «{usdt}» — не число"))?;
    let (dex, cex) = (VenueId(dex.into()), VenueId(cex.into()));
    let _mark = mark(wallet, &cex, usdt, false)?;
    let addr = address(core, &dex, wallet).await?;
    let p = plan::plan(core, &dex, wallet, &cex, usdt).await?;
    let id = format!("gb{}", Utc::now().format("%Y%m%d%H%M%S%3f"));
    let line = format!(
        "Купить газ {id}: {usdt} USDT на {} → {} {} кошелька «{}», нажал {who}",
        cex.0, p.qty, p.ticker, p.name
    );
    core.inner
        .deps
        .log(Level::Info, "core.gas_buy", Some(&cex.0), line, None)
        .await;
    set(wallet, Stage::Buying);
    let r = super::trade_ops::trade(
        core,
        &id,
        &cex,
        &p.asset,
        Side::Buy,
        p.qty,
        None,
        p.avg,
        Some(p.worst),
        Some(usdt),
        None,
    )
    .await
    .map_err(|e| {
        if e.outcome_unknown() {
            format!(
                "Купить газ: исход ордера на {} неизвестен — проверьте баланс на бирже: {}",
                cex.0, e.message
            )
        } else {
            format!(
                "Купить газ: покупка на {} не прошла — USDT на месте: {}",
                cex.0, e.message
            )
        }
    })?;
    if r.filled_qty <= Decimal::ZERO {
        return Err(format!(
            "Купить газ: ордер на {} не исполнился и отменён — USDT на месте.",
            cex.0
        ));
    }
    let fee: Decimal = r
        .fees
        .iter()
        .filter(|f| f.asset == p.ticker)
        .map(|f| f.amount)
        .sum();
    let qty = r.filled_qty - fee;
    set(wallet, Stage::Bought(qty));
    withdraw(core, (&dex, &cex), wallet, &addr, qty, &p, &id).await
}

/// «Повторить вывод» купленного газа (без новой покупки). Ошибки: текст причины.
async fn retry(
    core: &Core,
    dex: &str,
    wallet: &str,
    cex: &str,
    who: &str,
) -> Result<String, String> {
    let (dex, cex) = (VenueId(dex.into()), VenueId(cex.into()));
    let _mark = mark(wallet, &cex, Decimal::ZERO, true)?;
    let Some(Buy {
        stage: Stage::WithdrawFailed(qty),
        usdt,
        ..
    }) = current(wallet)
    else {
        return Err("Повторить вывод нечего".into());
    };
    let addr = address(core, &dex, wallet).await?;
    let p = plan::plan(core, &dex, wallet, &cex, usdt).await?;
    let id = format!("gb{}", Utc::now().format("%Y%m%d%H%M%S%3f"));
    let line = format!(
        "Купить газ {id}: повтор вывода {qty} {} с {}, нажал {who}",
        p.ticker, cex.0
    );
    core.inner
        .deps
        .log(Level::Info, "core.gas_buy", Some(&cex.0), line, None)
        .await;
    withdraw(core, (&dex, &cex), wallet, &addr, qty, &p, &id).await
}

/// Вывод купленного на кошелёк: адрес сверяется ещё раз; отказ — «Повторить вывод». Ошибки: текст причины.
async fn withdraw(
    core: &Core,
    (dex, cex): (&VenueId, &VenueId),
    wallet: &str,
    addr: &str,
    qty: Decimal,
    p: &plan::Plan,
    id: &str,
) -> Result<String, String> {
    if address(core, dex, wallet).await? != addr {
        set(wallet, Stage::WithdrawFailed(qty));
        return Err(format!(
            "Купить газ: адрес кошелька {} изменился — повторите.",
            p.name
        ));
    }
    set(wallet, Stage::Withdrawing);
    let mut gas = Vec::new();
    match super::transfers::send_as(core, id, cex, dex, &p.asset, qty, Some(&p.wallet), &mut gas)
        .await
    {
        Ok((sent, credited)) => {
            let hash = sent
                .tx_hash
                .clone()
                .or(credited.tx_hash.clone())
                .unwrap_or_else(|| sent.venue_ref.clone());
            set(wallet, Stage::Credited(hash.clone()));
            Ok(format!(
                "Куплено {qty} {} на {} за {} USDT, выведено на кошелёк {} (вывод {hash}), зачислено {} {}; очередь подпишет отмену сама",
                p.ticker, cex.0, p.usdt, p.name, credited.amount, p.ticker
            ))
        }
        Err(e) => {
            set(wallet, Stage::WithdrawFailed(qty));
            let why = if e.code == Some(ErrorCode::InvalidAddress) {
                format!(
                    "адрес не в белом списке вывода биржи — добавьте адрес кошелька {} в кабинете {} ({})",
                    p.name, cex.0, e.message
                )
            } else {
                e.message
            };
            Err(format!(
                "Куплено {qty} {} на {}, вывод отклонён: {why}.",
                p.ticker, cex.0
            ))
        }
    }
}

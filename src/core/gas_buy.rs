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
//! Аудит code-audit-2: С1 — исход ордера покупки неизвестен (после выяснения outcome_resolve в trade_ops) — этап
//! BuyUnknown; С2 — вывод вернул OutcomeUnknown — этап WithdrawUnknown («ждём поступление», не «отклонён»).
//! Аудит 4 N1/N7: этап с неизвестным исходом САМ запрещает новую покупку и «Повторить вывод» (и после перезапуска —
//! этап читается из базы); снимает его только человек кнопкой «Проверено, снять» (ManualAction::GasBuyChecked) после
//! проверки на бирже. Поступление газа на кошелёк этап не снимает (сумма не сверяется с выводом; купленное могло
//! остаться на бирже).
//! М2 — этапы пишутся в wallet_state.sqlite (core/gas_buy_store.rs) и читаются при запуске.
//! Решение 611: перед покупкой и перед выводом база подтверждает запись «исход неизвестен» (confirm) — падение посреди шага
//! не даёт купить или вывести второй раз; база не приняла — шаг не начат. Вывод «отклонён» — только если он точно не ушёл
//! (OpError::withdraw_unsent), иначе — «исход неизвестен».
//! Покупка газа nonce кошелька не трогает.
//! Кто вызывает: core/commands.rs (run_command), core/queue_gas.rs (record), api/notify (ход — progress).
//! От чего зависит: gas_buy_plan.rs, trade_ops.rs, transfers.rs, engine.rs, gateway (wallet_address).
//! Настройки: свои — нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::types::{Cash, ManualAction, Side, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::storage::journal::Level;

use super::cash_return_state::doubt;
use super::engine::Core;
use super::gas_buy_plan as plan;

pub mod stage;
pub use stage::{Stage, stage_text, unknown};

/// Покупка газа кошелька.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Buy {
    pub cex: VenueId,
    pub usdt: Decimal,
    pub stage: Stage,
    /// Идёт ли сейчас команда (метка «одна операция»). Не хранится в базе.
    #[serde(skip)]
    pub busy: bool,
}

static BUYS: LazyLock<Mutex<HashMap<String, Buy>>> = LazyLock::new(Default::default);

fn buys() -> MutexGuard<'static, HashMap<String, Buy>> {
    BUYS.lock().unwrap_or_else(|p| p.into_inner())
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

/// Ставит этап и пишет его в wallet_state.sqlite (М2). Принимает: ядро, кошелёк, этап. Ошибок нет.
fn set(core: &Core, wallet: &str, s: Stage) {
    let mut m = buys();
    if let Some(b) = m.get_mut(wallet) {
        b.stage = s;
        super::gas_buy_store::save(core, wallet, Some(b));
    }
}

/// Шаг с деньгами: в базе — `doubt` (подтверждено), в памяти — `now`. Ошибки: база не приняла запись — шаг не начинать.
pub async fn confirm(core: &Core, wallet: &str, now: Stage, doubt: Stage) -> Result<(), String> {
    let row = {
        let mut m = buys();
        let b = m.get_mut(wallet).ok_or("покупки газа нет")?;
        b.stage = now;
        Buy { stage: doubt, ..b.clone() }
    };
    let r = super::gas_buy_store::save_now(core, wallet, &row).await;
    r.map_err(|e| format!("база не приняла запись этапа: {e}"))
}

/// Что делает: этапы покупок из wallet_state.sqlite при запуске (М2). Принимает: ядро. Ошибок нет (сбой — журнал).
pub async fn restore(core: &Core) {
    match super::gas_buy_store::load(core).await {
        Ok(m) => buys().extend(m),
        Err(e) => {
            core.inner
                .deps
                .log(
                    Level::Error,
                    "core.gas_buy_persist",
                    None,
                    format!("Этапы «Купить газ» не прочитаны: {e}"),
                    None,
                )
                .await
        }
    }
}

/// Покупки с неизвестным исходом: кошелёк → покупка (экран — кошелёк виден и без нехватки газа). Ошибок нет.
pub fn unknown_all() -> Vec<(String, Buy)> {
    buys()
        .iter()
        .filter(|(_, b)| unknown(&b.stage))
        .map(|(w, b)| (w.clone(), b.clone()))
        .collect()
}

/// Что делает: «Проверено, снять» (аудит 4 N1) — снимает этап с неизвестным исходом. Принимает: ядро, кошелёк, кто.
/// Возвращает: текст итога. Ошибки: этапа с неизвестным исходом нет или идёт команда.
async fn checked(core: &Core, wallet: &str, who: &str) -> Result<String, String> {
    let b = {
        let mut m = buys();
        if !m.get(wallet).is_some_and(|b| !b.busy && unknown(&b.stage)) {
            return Err("Снимать нечего: покупки или вывода газа с неизвестным исходом нет".into());
        }
        super::gas_buy_store::save(core, wallet, None);
        m.remove(wallet)
    };
    let b = b.ok_or("Снимать нечего")?;
    let line = format!(
        "Купить газ: «{}» на {} снято человеком ({who}) после проверки на бирже",
        stage_text(&b.stage),
        b.cex.0
    );
    core.inner
        .deps
        .log(
            Level::Warn,
            "core.gas_buy",
            Some(&b.cex.0),
            line.clone(),
            None,
        )
        .await;
    Ok(line)
}

/// Покупка газа кошелька сейчас (экран, Telegram). Ошибок нет.
pub fn current(wallet: &str) -> Option<Buy> {
    buys().get(wallet).cloned()
}

/// Что делает: итог покупки, зачисленной на кошелёк, — для gas.funded (core/queue_gas.rs); запись забирается.
/// Возвращает: (биржа, хеш вывода, сумма USDT); None — покупки через бота не было. Ошибок нет.
pub fn take_credited(core: &Core, wallet: &str) -> Option<(String, String, Decimal)> {
    let mut m = buys();
    // Аудит 4 N7: поступление газа этап «исход неизвестен» не снимает — только человек («Проверено, снять»).
    match m.get(wallet) {
        Some(Buy {
            stage: Stage::Credited(h),
            cex,
            usdt,
            busy: false,
        }) => {
            let r = (cex.0.clone(), h.clone(), *usdt);
            m.remove(wallet);
            super::gas_buy_store::save(core, wallet, None);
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
        ManualAction::GasBuyChecked { wallet } => Some(checked(core, wallet, who).await),
        ManualAction::RetryGasWithdraw { dex, wallet, cex } => {
            Some(retry(core, dex, wallet, cex, who).await)
        }
        _ => None,
    }
}

/// Ставит метку «одна операция на кошелёк». Принимает: кошелёк, биржу, сумму, повтор вывода. Ошибки: уже идёт.
fn mark(
    core: &Core,
    wallet: &str,
    cex: &VenueId,
    usdt: Decimal,
    retry: bool,
) -> Result<Mark, String> {
    let mut m = buys();
    if let Some(b) = m.get_mut(wallet) {
        // Аудит 4 N1: этап с неизвестным исходом запрещает и покупку, и повтор вывода — до «Проверено, снять».
        if !b.busy && unknown(&b.stage) {
            return Err(format!(
                "Купить газ: {} на {} — проверьте на бирже (ордер, история выводов) и нажмите «Проверено, снять».",
                stage_text(&b.stage),
                b.cex.0
            ));
        }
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
        let b = Buy {
            cex: cex.clone(),
            usdt,
            stage: Stage::Checking,
            busy: true,
        };
        super::gas_buy_store::save(core, wallet, Some(&b));
        m.insert(wallet.to_string(), b);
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
    let _mark = mark(core, wallet, &cex, usdt, false)?;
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
    if let Err(e) = confirm(core, wallet, Stage::Buying, Stage::BuyUnknown).await {
        set(core, wallet, Stage::Checking);
        return Err(format!("Купить газ: {e} — покупка не начата, USDT на месте."));
    }
    let r = super::trade_ops::trade(
        core,
        &id,
        &cex,
        &p.asset,
        &Cash::Base,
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
        if !e.order_unsent() {
            // Аудит С1, решение 613: ордер мог исполниться — новая покупка запрещена, пока исход не выяснен.
            set(core, wallet, Stage::BuyUnknown);
            format!(
                "Купить газ: исход ордера на {} неизвестен — новая покупка запрещена, пока исход не выяснен (проверьте баланс на бирже): {}",
                cex.0, e.message
            )
        } else {
            set(core, wallet, Stage::Checking);
            format!(
                "Купить газ: покупка на {} не прошла — USDT на месте: {}",
                cex.0, e.message
            )
        }
    })?;
    if r.filled_qty <= Decimal::ZERO {
        set(core, wallet, Stage::Checking);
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
    set(core, wallet, Stage::Bought(qty));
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
    let _mark = mark(core, wallet, &cex, Decimal::ZERO, true)?;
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
        set(core, wallet, Stage::WithdrawFailed(qty));
        return Err(format!(
            "Купить газ: адрес кошелька {} изменился — повторите.",
            p.name
        ));
    }
    if let Err(e) = confirm(core, wallet, Stage::Withdrawing, Stage::WithdrawUnknown(qty)).await {
        set(core, wallet, Stage::WithdrawFailed(qty));
        return Err(format!("Куплено {qty} {} на {}, вывод не начат: {e} — «Повторить вывод».", p.ticker, cex.0));
    }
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
            set(core, wallet, Stage::Credited(hash.clone()));
            Ok(format!(
                "Куплено {qty} {} на {} за {} USDT, выведено на кошелёк {} (вывод {hash}), зачислено {} {}; очередь подпишет отмену сама",
                p.ticker, cex.0, p.usdt, p.name, credited.amount, p.ticker
            ))
        }
        Err(e) if doubt::maybe(&e) => {
            // Аудит С2: вывод мог уйти — не «отклонён»; повтор запрещён, пока исход не выяснен; ждём поступление.
            set(core, wallet, Stage::WithdrawUnknown(qty));
            Err(format!(
                "Куплено {qty} {} на {}, исход вывода неизвестен — ждём поступление на кошелёк {}; повтор вывода запрещён, пока исход не выяснен: {}.",
                p.ticker, cex.0, p.name, e.message
            ))
        }
        Err(e) => {
            set(core, wallet, Stage::WithdrawFailed(qty));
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

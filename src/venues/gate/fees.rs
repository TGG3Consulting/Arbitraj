//! Файл: venues/gate/fees.rs
//! Что делает: ставки торговой комиссии нашего аккаунта по паре (taker/maker).
//! Ставки обновляются фоновой задачей (не в момент котировки — чтобы не упираться в лимит
//! запросов и не задерживать расчёт); котировка берёт ставку только из памяти.
//! Кто вызывает: subs.rs (запускает фоновое обновление для подписанных пар), book.rs (читает ставку).
//! От чего зависит: rest.rs, num.rs, ctx.rs, settings/wait.rs.
//! Настройки: venue.fee_cache_s (как часто обновлять), venue.fee_requests_per_sec (частота запросов).
//!
//! Официальная документация: API v4 → Wallet → «Query personal trading fees» GET /wallet/fee?currency_pair=
//! https://www.gate.com/docs/developers/apiv4/en/ (SDK: docs/WalletApi.md#get_trade_fee, модель docs/TradeFee.md) —
//! taker_fee «spot taker fee rate», maker_fee, gt_discount; «Usually fee settings are the same for all currency pairs»,
//! но currency_pair уточняет («Specify currency pair to get more accurate fee settings») — запрос по паре.
//! GET /spot/fee того же смысла помечен «This API is deprecated» — не используется. Пакетный GET /spot/batch_fee
//! («Maximum 50 currency pairs per request») не используется: формат списка пар в параметре не описан (вопрос
//! Тиграну, docs/TASKS.md). Лимит — приватные «200r/10s» на конечную точку: venue.fee_requests_per_sec — меньше 20.
//! Скидка GT (решение 135, Тигран 04.11): вариант списания — настройка venue.fee_deduction [gate] (coin — комиссия в
//! монете сделки по taker_fee; gt — в GT по gt_taker_fee, «Taker fee rate if using GT deduction. It will be 0 if GT
//! deduction is disabled»; gt_discount — «Whether GT deduction discount is enabled»). Вариант сверяется со счётом:
//! coin при включённой скидке GT или gt при выключенной — котировки нет (Gate списал бы не так, как посчитано). Что
//! Gate делает при нехватке GT, в документации API нет (вопрос Тиграну, docs/TASKS.md); факт комиссии — из ордера
//! (order_state.rs: fee / fee_currency или gt_fee).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqwest::Method;
use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::settings::wait::{Note, until_ok};
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Ставки комиссии пары (доли, например 0.001 = 0,1%) и скидка GT аккаунта.
#[derive(Debug, Clone, Copy)]
pub struct Rates {
    pub taker: Decimal,
    pub maker: Decimal,
    /// Скидка GT включена на счёте (gt_discount).
    pub gt_discount: bool,
    /// Ставка taker при списании в GT (gt_taker_fee; 0 — скидка выключена).
    pub gt_taker: Decimal,
}

impl Rates {
    /// Что делает: ставки из ответа GET /wallet/fee (поля — шапка). Принимает: data ответа. Возвращает: Rates.
    /// Ошибки: BadResponse — нет taker_fee / maker_fee или не число; gt_* отсутствуют — скидки нет (0, false).
    pub fn parse(data: &serde_json::Value) -> GatewayResult<Self> {
        Ok(Self {
            taker: num::dec(data, "taker_fee")?,
            maker: num::dec(data, "maker_fee")?,
            gt_discount: data.get("gt_discount").and_then(|v| v.as_bool()) == Some(true),
            gt_taker: num::dec_opt(data, "gt_taker_fee")?.unwrap_or_default(),
        })
    }

    /// Что делает: ставка taker для расчёта по варианту списания venue.fee_deduction (решение 158, Тигран 05.11).
    /// coin — обычная ставка в монете сделки, даже если на счёте включена скидка GT (обычная ставка — худший случай:
    /// со скидкой комиссия только меньше и уходит в GT, монеты остаётся не меньше; факт — из ордера).
    /// gt — ставка со скидкой в GT, только если скидка на счёте включена и GT хватает (gt_ok — gt_balance.rs);
    /// иначе — обычная ставка в монете сделки (когда GT кончится, сделки идут дальше по обычной ставке).
    /// Принимает: вариант, хватает ли GT. Возвращает: (ставка, комиссия в GT ли, пояснение или None).
    /// Ошибки: текст причины (котировки нет) — вариант неизвестен.
    pub fn plan(&self, mode: &str, gt_ok: bool) -> Result<(Decimal, bool, Option<String>), String> {
        match mode {
            FEE_COIN if self.gt_discount => Ok((
                self.taker,
                false,
                Some(
                    "скидка GT на счёте включена — расчёт по обычной ставке (худший случай)".into(),
                ),
            )),
            FEE_COIN => Ok((self.taker, false, None)),
            FEE_GT if self.gt_discount && self.gt_taker > Decimal::ZERO && gt_ok => {
                Ok((self.gt_taker, true, None))
            }
            FEE_GT => Ok((
                self.taker,
                false,
                Some(format!(
                    "скидка GT недоступна (gt_discount = {}, gt_taker_fee = {}, GT хватает: {gt_ok}) — расчёт по обычной ставке",
                    self.gt_discount, self.gt_taker
                )),
            )),
            other => Err(format!(
                "venue.fee_deduction = {other}: у Gate варианты {FEE_COIN} (в монете сделки) или {FEE_GT} (в GT)"
            )),
        }
    }
}

/// Варианты venue.fee_deduction [gate]: комиссия в монете сделки или в GT (решение 135, Тигран 04.11).
pub const FEE_COIN: &str = "coin";
pub const FEE_GT: &str = "gt";

/// Состояние текущего фонового обхода. После переподписки старый обход
/// дописывает в собственную копию и не меняет статус новой подписки.
#[derive(Clone, Copy)]
enum Refresh {
    Queued,
    Fetching,
    Failed(ErrorCode, i64),
}
type Progress = Arc<RwLock<HashMap<String, Refresh>>>;

/// Ставки по символу. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Fees {
    cache: Arc<RwLock<HashMap<String, Rates>>>,
    progress: Arc<RwLock<Progress>>,
    /// Баланс GT для скидки (решение 158, gt_balance.rs).
    pub gt: super::gt_balance::GtBalance,
}

impl Fees {
    /// Ставка пары для тестов адаптера (venues/deep_tests.rs).
    #[cfg(test)]
    pub(super) fn known(&self, symbol: &str) {
        let r = Rates { taker: Decimal::new(1, 3), maker: Decimal::new(1, 3), gt_discount: false, gt_taker: Decimal::ZERO };
        self.cache.write().unwrap().insert(symbol.to_string(), r);
    }

    /// Ставка из памяти. Ошибка StaleData — ставка ещё не получена (котировки нет).
    pub fn get(&self, ctx: &Ctx, symbol: &str) -> GatewayResult<Rates> {
        let rate = self
            .cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(symbol)
            .copied();
        rate.ok_or_else(|| {
            let run = self.progress.read().unwrap_or_else(|p| p.into_inner());
            let state = run
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .get(symbol)
                .copied();
            let reason = match state {
                None => "пара вне текущего списка обновления ставок".into(),
                Some(Refresh::Queued) => {
                    match ctx
                        .int("venue.fee_cache_s")
                        .and_then(|_| ctx.int("venue.fee_requests_per_sec"))
                    {
                        Err(e) => format!("обновление ждёт настройку: {}", e.message),
                        Ok(_) => "ожидает очереди фонового обновления".into(),
                    }
                }
                Some(Refresh::Fetching) => "фоновое получение ставки началось".into(),
                Some(Refresh::Failed(code, ms)) => {
                    format!("последняя попытка: {code:?}, Unix мс {ms} (venue.fees {symbol})")
                }
            };
            ctx.tag(GatewayError::new(
                ErrorCode::StaleData,
                None,
                format!(
                    "Gate {symbol}: ставка комиссии ещё не получена ({reason}) — котировки нет"
                ),
            ))
        })
    }

    /// Фоновое обновление ставок по списку символов: по кругу, не чаще venue.fee_requests_per_sec,
    /// круг — раз в venue.fee_cache_s. Работает, пока задачу не остановят (новая подписка).
    /// Ошибки пишутся в журнал; при незаданных настройках — одна запись и ожидание их задания (settings/wait.rs).
    pub fn refresh_loop(self, ctx: Ctx, symbols: Vec<String>) -> impl Future<Output = ()> {
        let run: Progress = Arc::new(RwLock::new(
            symbols
                .iter()
                .cloned()
                .map(|s| (s, Refresh::Queued))
                .collect(),
        ));
        *self.progress.write().unwrap_or_else(|p| p.into_inner()) = run.clone();
        self.refresh(ctx, symbols, run)
    }

    async fn refresh(self, ctx: Ctx, symbols: Vec<String>, run: Progress) {
        loop {
            // Не заданы — обновление ждёт настройку и продолжает само (settings/wait.rs, решение 75), а не
            // останавливается до пересборки подписки.
            let read = || {
                Ok((
                    ctx.int("venue.fee_cache_s")?,
                    ctx.int("venue.fee_requests_per_sec")?,
                ))
            };
            let note = Note {
                journal: &ctx.journal,
                kind: "venue.fees",
                venue: Some(super::ctx::ID),
            };
            let Some((period, rate)) =
                until_ok(&ctx.settings, note, "Обновление ставок комиссии", read).await
            else {
                return;
            };
            let gap = Duration::from_secs_f64(1.0 / rate.max(1) as f64);
            // Решение 149: круг со сбоями (например, секреты ещё не разблокированы при старте) — повтор через
            // venue.fee_retry_s, а не через полный venue.fee_cache_s (пары без ставки иначе стоят без котировки весь срок).
            // Решения 149, 449 (общее правило): номер изменения секретов на начало круга — круг со сбоями
            // повторяется сразу после разблокировки / смены секретов, а не через venue.fee_retry_s.
            let secrets_gen = crate::secrets::vault::generation();
            let mut failed = false;
            for s in &symbols {
                if let Some(state) = run.write().unwrap_or_else(|p| p.into_inner()).get_mut(s) {
                    *state = Refresh::Fetching;
                }
                match fetch(&ctx, s).await {
                    Ok(r) => {
                        self.cache
                            .write()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert(s.clone(), r);
                    }
                    Err(e) => {
                        failed = true;
                        if let Some(state) =
                            run.write().unwrap_or_else(|p| p.into_inner()).get_mut(s)
                        {
                            *state = Refresh::Failed(e.code, chrono::Utc::now().timestamp_millis());
                        }
                        let m = format!("Ставка комиссии {s} не получена: {}", e.message);
                        let _ = ctx
                            .journal
                            .write(Level::Warn, "venue.fees", Some(super::ctx::ID), m, None)
                            .await;
                    }
                }
                tokio::time::sleep(gap).await;
            }
            let retry = failed.then(|| ctx.int("venue.fee_retry_s").ok()).flatten();
            crate::secrets::wait::sleep_or_change(
                Duration::from_secs(retry.unwrap_or(period)),
                failed.then_some(secrets_gen),
            )
            .await;
        }
    }
}

/// Запрос ставок одной пары (GET /wallet/fee?currency_pair=, см. шапку). Ошибки: ключи, связь, ответ Gate.
async fn fetch(ctx: &Ctx, symbol: &str) -> GatewayResult<Rates> {
    let p = vec![("currency_pair", symbol.to_string())];
    let data = rest::signed(ctx, Method::GET, "/wallet/fee", p, None, Op::Other).await?;
    Rates::parse(&data)
}

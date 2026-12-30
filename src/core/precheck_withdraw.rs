//! Файл: core/precheck_withdraw.rs
//! Что делает: предпроверка до покупки (решение 150, Тигран 04.11.2026): хватит ли на бирже A средств, которые МОЖНО
//! ВЫВЕСТИ. Живой случай 04.11 (сделка 20261104173851521BABYDOGE, mexc → bsc_dex): покупка на MEXC прошла, вывод —
//! отказ «код 16021: Some pre-crediting assets are temporarily unavailable for withdrawal». Предварительно зачисленные
//! депозиты торгуются, но не выводятся; как именно MEXC ограничивает вывод, в документации нет. Строгое правило
//! Тиграна до ответа MEXC: из того, что можно вывести, вычитается ВСЯ стоимость удержаний в USDT, в какой бы монете они
//! ни были: можно вывести = свободная котируемая монета на A − удержания в USDT; меньше суммы покупки — сделки нет.
//! Проверка — только если A биржа (после покупки будет вывод с неё). Удержаний нет — ничего не меняет; у бирж без
//! такого механизма контракт отвечает пусто без запросов. Сбой запроса удержаний или нет цены удержания — сделки нет.
//! Сумма покупки — Calc::spend_max (наибольшее списание плана, не больше бюджета сделки; решение 66).
//! Решение 166 (Тигран, 05.11.2026): «механизм должен быть в ядре для всех бирж». Каждая сделка в предпроверке
//! спрашивает у биржи A (контракт withdraw_hold с котируемой монетой): MEXC, Binance, OKX — удержания депозитов; Gate —
//! депозиты DEP_CREDITED; KuCoin — lockedAmount квоты вывода; Bybit — доступно минус «можно вывести». Биржа без
//! официального источника (Bitget; BingX — до решения 514) отвечает «неизвестно» — проверка не блокирует, одна запись в журнал на
//! площадку (core.precheck_withdraw); дальше страхует повтор вывода (core/transfer_locked.rs).
//! Решение 266 (precheck.parallel = да): check разделён на fetch («получить» — запросы к бирже, от расчёта не зависят,
//! идут одновременно с запросами сторон, precheck_par.rs) и settle («решить» — на прежнем месте шага, после расчёта и
//! проверки продажи); check — прежний, для выключенного режима. Часть 4 (precheck.balance_first = да): свободный баланс
//! котируемой A уже прочитан предпроверкой тем же запросом (limits::free_now той же биржи и монеты; счёт DEX бирже не
//! нужен — gateway/registry.rs get_as) — fetch его не читает, settle берёт прочитанный: один запрос баланса на сделку;
//! если тот не получен — settle читает сам, как check.
//! Кто вызывает: core/precheck.rs (после пересчёта с финальной котировкой), core/precheck_par.rs (fetch).
//! От чего зависит: trade_ops.rs (вид площадки), limits.rs (free_now), convert_at.rs (price_at), deps.rs (шлюз).
//! Решение 514 (Тигран, 08.12.2026; BingX 100437 — незавершённый депозит держит ЛЮБОЙ вывод): venue.withdraw_hold_mode
//! [площадка A] = amount (как раньше: свободно − удержания ≥ покупки) | any (есть хоть одно удержание — сделки нет,
//! verdict_any); не задана — amount. BingX теперь отдаёт удержания (venues/bingx/deposit_hold.rs).
//! Решение 770: удержания, свободное и сумма покупки — в валюте пары покупки (Direction.buy_cash): биржу спрашивают о ней же (Bybit отвечает по одной
//! монете). Fetch направления не знает — валюту ему даёт область paying (precheck.rs); её нет — основная валюта, как раньше. Удержание в другой
//! монете — через валюту сети по курсам K. Settle сверяет валюту полученного с валютой плана: другая — отказ, чужие суммы не сравниваются.
//! Настройки: venue.quote_asset, venue.withdraw_hold_mode (по площадке A).

use std::collections::HashSet;
use std::future::Future;
use std::sync::Mutex;

use rust_decimal::Decimal;

use crate::core::types::{Cash, Direction, HoldItem, Unit, VenueId, WithdrawHold};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::settings::venue_quotes;
use crate::storage::journal::Level;

use super::costs::Calc;
use super::engine::{Core, rd};

/// Чем платит покупка: валюта пары на A и курсы расчёта (None — списка валют нет ни у одной биржи: без K, как раньше).
#[derive(Clone)]
struct Paying {
    cash: Cash,
    unit: Option<Unit>,
}

tokio::task_local! { static PAYING: Paying; }

impl Paying {
    /// Валюта покупки направления. Курсы — из памяти, без запросов; валюта сети не задана — без K. Ошибок нет.
    fn of(core: &Core, d: &Direction) -> Paying {
        let second = !d.buy_cash.is_base();
        let unit = (second || super::cash_rate::listed(core).is_some())
            .then(|| super::net_cash::of_dir(core, d).ok())
            .flatten()
            .and_then(|net| super::cash_rate::unit(core, &net, second));
        Paying { cash: d.buy_cash.clone(), unit }
    }

    /// Валюта области задачи; области нет — основная. Ошибок нет.
    fn current() -> Paying {
        PAYING.try_with(Paying::clone).unwrap_or(Paying { cash: Cash::Base, unit: None })
    }

    /// Тикер валюты на A. Ошибки: не задана venue.quote_asset.
    fn name(&self, core: &Core, a: &VenueId) -> Result<String, String> {
        let at = At { venue: Some(&a.0), coin: None };
        venue_quotes::name(&core.inner.deps.settings, at, &self.cash).map_err(|e| e.message)
    }
}

/// Что делает: исполняет `work` в области «чем платит покупка направления»: fetch внутри спрашивает удержания в этой валюте. Область живёт в той же
/// задаче: внутри `work` fetch не должен уходить в spawn. Принимает: ядро, направление, работу. Ошибок нет.
pub(super) async fn paying<T>(core: &Core, d: &Direction, work: impl Future<Output = T>) -> T {
    // Работа большая — в куче, как прочие будущие предпроверки.
    PAYING.scope(Paying::of(core, d), Box::pin(work)).await
}

/// Что делает: проверка «можно вывести» на бирже A перед покупкой. Принимает: ядро, направление, свежий расчёт.
/// Возвращает: Ok — A не биржа, удержаний нет или выводимого хватает. Ошибки: текст причины — сбой запроса удержаний,
/// нет цены удержания, не задана venue.quote_asset, сбой баланса, выводимого меньше суммы покупки.
pub async fn check(core: &Core, d: &Direction, plan: &Calc) -> Result<(), String> {
    let a = &d.buy_on;
    if super::trade_ops::kind(core, a)? != VenueKind::Cex {
        return Ok(());
    }
    let pay = Paying::of(core, d);
    let quote = pay.name(core, a)?;
    let (held, why) = match held_in(core, a, &quote, &pay).await? {
        Held::Nothing => return Ok(()),
        Held::Unknown(why) => {
            unknown_once(core, a, &why).await;
            return Ok(());
        }
        Held::Usdt { usdt, why } => (usdt, why),
    };
    if mode_any(core, a) {
        return verdict_any(&a.0, &quote, held, &why);
    }
    let free = super::limits::free_now(core, a, None, &quote).await?;
    verdict(&a.0, &quote, free, held, plan.own_spend_max(), &why)
}

/// Решение 514: строгий режим удержаний на бирже A — venue.withdraw_hold_mode = any. Не задана или amount — false
/// (как раньше: свободно − удержания ≥ покупки). Ошибок нет.
pub fn mode_any(core: &Core, a: &VenueId) -> bool {
    let at = At {
        venue: Some(&a.0),
        coin: None,
    };
    core.inner
        .deps
        .settings
        .text("venue.withdraw_hold_mode", at)
        .is_ok_and(|m| m == "any")
}

/// Решение 514 (живой случай BingX 08.12: незавершённый депозит CP — любой вывод отклонён кодом 100437): в режиме any
/// хоть одно удержание — покупки с выводом нет. Принимает: площадку, котируемую, удержано (в котируемой), тексты
/// удержаний (монета и сумма). Возвращает: Ok — удержаний нет (held ≤ 0). Ошибки: текст причины.
pub fn verdict_any(venue: &str, quote: &str, held: Decimal, why: &str) -> Result<(), String> {
    if held <= Decimal::ZERO {
        return Ok(());
    }
    Err(format!(
        "{venue}: {why} — удержание вывода {} {quote}; режим venue.withdraw_hold_mode = any: при любом удержании \
         покупки с выводом нет",
        held.round_dp(4)
    ))
}

/// Решение 266 (precheck.parallel): всё, что проверка «можно вывести» берёт у биржи A, — без расчёта сделки.
pub struct Got {
    /// Валюта пары покупки, о которой спрошено (решение 770).
    cash: Cash,
    what: What,
}

/// Ответ биржи A об удержаниях.
enum What {
    /// Удержаний нет.
    Nothing,
    /// Биржа не может сказать — причина от адаптера (запись в журнал — в settle, на прежнем месте шага).
    Unknown(String),
    /// Удержания есть: котируемая монета A, свободно на A (None — fetch баланс не читал), удержано в котируемой монете A
    /// (валюта пары покупки; поле usdt — прежнее имя), тексты удержаний.
    Held {
        quote: String,
        free: Option<Decimal>,
        usdt: Decimal,
        why: String,
    },
}

/// Что делает: решение 266 — «получить» из check: те же запросы в том же порядке (venue.quote_asset, удержания, при
/// непустых удержаниях — свободный баланс котируемой), от расчёта сделки не зависят — предпроверка запускает их
/// одновременно с запросами сторон (precheck_par.rs). Принимает: ядро, биржу A (вид Cex проверяет вызывающий), читать
/// ли свободный баланс (false — часть 4: его читает предпроверка, precheck_balance.rs).
/// Возвращает: Got. Ошибки: те же тексты, что у check (не задана venue.quote_asset, сбой удержаний, нет цены
/// удержания, сбой баланса).
pub async fn fetch(core: &Core, a: &VenueId, own_free: bool) -> Result<Got, String> {
    let pay = Paying::current();
    let quote = pay.name(core, a)?;
    let got = |what: What| Got { cash: pay.cash.clone(), what };
    let (usdt, why) = match held_in(core, a, &quote, &pay).await? {
        Held::Nothing => return Ok(got(What::Nothing)),
        Held::Unknown(why) => return Ok(got(What::Unknown(why))),
        Held::Usdt { usdt, why } => (usdt, why),
    };
    let free = if own_free {
        Some(super::limits::free_now(core, a, None, &quote).await?)
    } else {
        None
    };
    Ok(got(What::Held {
        quote,
        free,
        usdt,
        why,
    }))
}

/// Что делает: решение 266 — «решить» из check по уже полученному (fetch) и свежему расчёту: запись «неизвестно» в
/// журнал (одна на площадку, как у check) и решение по числам (verdict). Принимает: ядро, биржу A, полученное,
/// расчёт, свободный баланс A в валюте пары, прочитанный предпроверкой (часть 4; None — нет). Свободного нет ни в
/// полученном, ни от предпроверки — читается здесь, как в check. Возвращает: Ok — удержаний нет, неизвестно или
/// выводимого хватает. Ошибки: текст verdict; сбой баланса; полученное — не в валюте покупки плана.
pub async fn settle(
    core: &Core,
    a: &VenueId,
    got: Got,
    plan: &Calc,
    known: Option<Decimal>,
) -> Result<(), String> {
    if got.cash != plan.direction.buy_cash {
        return Err(format!(
            "{}: удержания вывода получены не в валюте покупки — ожидается свежий план",
            a.0
        ));
    }
    match got.what {
        What::Nothing => Ok(()),
        What::Unknown(why) => {
            unknown_once(core, a, &why).await;
            Ok(())
        }
        What::Held {
            quote,
            free,
            usdt,
            why,
        } => {
            if mode_any(core, a) {
                return verdict_any(&a.0, &quote, usdt, &why);
            }
            let free = match free.or(known) {
                Some(f) => f,
                None => super::limits::free_now(core, a, None, &quote).await?,
            };
            verdict(&a.0, &quote, free, usdt, plan.own_spend_max(), &why)
        }
    }
}

/// Удержания вывода биржи (решение 166).
pub enum Held {
    /// Удержаний нет.
    Nothing,
    /// Биржа не может сказать (нет в документации) — причина от адаптера.
    Unknown(String),
    /// Удержано на сумму usdt (в спрошенной валюте; имя поля прежнее), тексты удержаний через «; ».
    Usdt { usdt: Decimal, why: String },
}

/// Сколько удержано от вывода на бирже A — контракт withdraw_hold с котируемой монетой, в ней же по живым ценам.
/// Тот же расчёт — у ручного перевода USDT (решение 176, cash_transfer_plan.rs). Принимает: ядро, биржу, котируемую.
/// Возвращает: Held. Ошибки: сбой запроса удержаний («не торгуем вслепую»), нет цены удержания.
pub async fn held(core: &Core, a: &VenueId, quote: &str) -> Result<Held, String> {
    held_in(core, a, quote, &Paying { cash: Cash::Base, unit: None }).await
}

/// То же для валюты покупки `pay` (её тикер на A — `quote`). Ошибки: как у held; нет K валюты.
async fn held_in(core: &Core, a: &VenueId, quote: &str, pay: &Paying) -> Result<Held, String> {
    let gw = core.inner.deps.gw.get(a).await.map_err(|e| e.message)?;
    let hold = gw.withdraw_hold(quote).await.map_err(|e| {
        format!(
            "{}: сколько можно вывести — не получено: {} — не торгуем вслепую",
            a.0, e.message
        )
    })?;
    if let Some(why) = &hold.unknown {
        return Ok(Held::Unknown(why.clone()));
    }
    if hold.is_empty() {
        return Ok(Held::Nothing);
    }
    let usdt = held_usdt(core, a, quote, pay, &hold).await?;
    Ok(Held::Usdt {
        usdt,
        why: reasons(&hold),
    })
}

/// Что делает: стоимость всех удержаний в котируемой монете A (аудит 28.11.2026: не всегда USDT). Котируемая монета A —
/// как есть; другая — по живому стакану биржи
/// (convert_at::price_at — как у оценки монет в USDT, credit_event.rs): сначала A, затем остальные биржи по их тикеру
/// того же адреса (решение 211, ревью В7).
/// Ошибки: текст — у удержания нет живой цены (неизвестная стоимость = сделки нет).
async fn held_usdt(
    core: &Core,
    a: &VenueId,
    quote: &str,
    pay: &Paying,
    hold: &WithdrawHold,
) -> Result<Decimal, String> {
    let mut cex = vec![a.clone()];
    cex.extend(
        rd(&core.inner.kinds)
            .iter()
            .filter(|(v, k)| *k == VenueKind::Cex && v != a)
            .map(|(v, _)| v.clone()),
    );
    let mut sum = Decimal::ZERO;
    for h in &hold.items {
        if h.asset == quote {
            sum += h.amount;
            continue;
        }
        // Решение 211 (ревью В7): удержание — в тикере биржи A; на других биржах — по их тикеру того же адреса.
        let p = own_price(core, &cex, a, h, pay).await.map_err(|e| {
            format!(
                "{}: {} — стоимость в {quote} неизвестна ({e}), вывод может не пройти",
                a.0, h.reason
            )
        })?;
        sum += h.amount * p;
    }
    Ok(sum)
}

/// Цена удержанной монеты в валюте покупки (решение 770). Курсов нет — живая цена, как раньше. Есть — цена в валюте сети: у валюты со своим K на A
/// это K, у монеты — живая цена; затем делится на K валюты покупки. Принимает: ядро, биржи по порядку, биржу A, удержание, чем платит покупка.
/// Ошибки: нет живой цены, нет K валюты покупки; покупка за вторую валюту, а курсов нет совсем.
async fn own_price(core: &Core, cex: &[VenueId], a: &VenueId, h: &HoldItem, pay: &Paying) -> Result<Decimal, String> {
    let live = super::convert_at::price_at(core, cex, a, &h.asset, None, h.amount, pay.unit.as_ref());
    let Some(unit) = &pay.unit else {
        // Живая цена — не в валюте покупки: без курсов её не перевести, а сложить как есть — чужие суммы (судья, С1).
        return if pay.cash.is_base() { live.await } else { Err("курсов валют нет — цену не перевести в валюту покупки".into()) };
    };
    let own = unit.ratio(a, &pay.cash).map_err(|e| e.to_string())?;
    let net = match unit.ratio(a, &Cash::Named(h.asset.as_str().into())) {
        Ok(k) => k.unwrap_or(Decimal::ONE),
        Err(_) => live.await?,
    };
    Ok(own.map_or(net, |k| net / k))
}

/// Площадки, о которых уже записано «неизвестно» (одна запись на площадку за запуск).
static UNKNOWN_LOGGED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Решение 166: биржа не может сказать, сколько можно вывести, — одна запись в журнал на площадку, сделка не
/// блокируется. Принимает: ядро, площадку, причину от адаптера. Ошибок нет.
async fn unknown_once(core: &Core, a: &VenueId, why: &str) {
    let fresh = {
        let mut g = UNKNOWN_LOGGED.lock().unwrap_or_else(|p| p.into_inner());
        g.get_or_insert_with(HashSet::new).insert(a.0.clone())
    };
    if !fresh {
        return;
    }
    let text = format!(
        "{}: сколько можно вывести до покупки — неизвестно ({why}); проверка не блокирует, страхует повтор вывода \
         (transfer.locked_retry_ms, transfer.locked_retries_max)",
        a.0
    );
    core.inner
        .deps
        .log(
            Level::Info,
            "core.precheck_withdraw",
            Some(&a.0),
            text,
            None,
        )
        .await;
}

/// Тексты удержаний через «; ». Ошибок нет.
fn reasons(hold: &WithdrawHold) -> String {
    let parts: Vec<&str> = hold.items.iter().map(|h| h.reason.as_str()).collect();
    parts.join("; ")
}

/// Что делает: решение по числам (чистая функция). Принимает: площадку, котируемую монету, свободно на A, удержания в
/// USDT, сумму покупки, тексты удержаний. Возвращает: Ok — удержаний нет (held ≤ 0) или «можно вывести» не меньше
/// покупки. Ошибки: текст «mexc: предварительно зачислено … — вывод не пройдёт: можно вывести …».
pub fn verdict(
    venue: &str,
    quote: &str,
    free: Decimal,
    held: Decimal,
    spend: Decimal,
    why: &str,
) -> Result<(), String> {
    if held <= Decimal::ZERO {
        return Ok(());
    }
    let can = free - held;
    if can >= spend {
        return Ok(());
    }
    Err(format!(
        "{venue}: {why} — вывод не пройдёт: можно вывести {free} − {} = {} {quote} меньше покупки {} {quote}",
        held.round_dp(4),
        can.round_dp(4),
        spend.round_dp(4)
    ))
}

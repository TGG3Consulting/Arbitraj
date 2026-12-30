//! Файл: core/limits.rs
//! Что делает: сколько денег можно вложить в сделку (шаг 4 ТЗ, «режем объём по ограничениям»): лимит на сделку
//! (money.max_per_trade_usd, можно по площадке A), на монету с учётом уже открытых сделок (money.max_per_coin_usd),
//! на все переводы в пути (money.max_in_transit_usd). Сухой режим (решение 74, dry.rs) — дополнительно виртуальный
//! бюджет dry.budget_usdt.
//! Решение 94: свободный баланс площадки A в РАСЧЁТЕ кандидата больше не читается — расчёт идёт на каждом тике по
//! многим кандидатам, и биржа блокирует частые запросы баланса (BingX, код 100410). Реальный свободный баланс
//! читается ОДИН раз — прямо перед отправкой ордера покупки (free_now, вызывает executor.rs) и ограничивает списание.
//! Решение 141: составляющие бюджета и какая ограничила — limits_parts.rs (budget — меньшее из них).
//! Решение 266 (precheck.balance_first = да, изменяет решение 94 по указанию Тиграна 13.11): тот же один запрос
//! делает предпроверка — прямо перед последним расчётом объёма (buy_free, precheck_balance.rs); перед ордером он не
//! повторяется.
//! Решение 405 (t191): предел покупки (buy_free → buy_cap, предпроверка) — свободно минус резерв возвратов USDT на
//! площадке A (cash_return_hold.rs: отложенные части общего возврата, «идёт», «ждёт повтора»); free_now — без резерва (им
//! читают перегоны, тратящие свой резерв; ручной перевод вычитает резерв сам — cash_transfer_plan.rs).
//! Решение 770: предел — в валюте пары покупки (Direction.buy_cash) и за вычетом резерва в ней же: USDT не покрывают покупку за USDC. Расчёт
//! идёт в валюте сети, поэтому свободное отдаётся в ней (по K биржи); отказ «свободно 0» — в валюте пары. Каждое чтение биржи со списком
//! валют запоминает free_cash.rs. Валюта одна — числа и тексты прежние.
//! Кто вызывает: core/profit.rs (budget), core/executor.rs (buy_cap), core/precheck_balance.rs (buy_free),
//! core/precheck_withdraw.rs (free_now); executor.rs ведёт учёт Exposure.
//! От чего зависит: engine.rs, deps.rs (шлюз), dry.rs, cash_return_hold.rs, free_cash.rs, cash_unit.rs (перевод по K), settings.
//! Настройки: money.max_per_trade_usd, money.max_per_coin_usd, money.max_in_transit_usd, dry.enabled, dry.budget_usdt.

use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::core::types::{Asset, VenueId};
use crate::settings::read::At;

use super::dirctx::DirCtx;
use super::engine::Core;

/// Деньги в открытых сделках (ведёт executor.rs): вложено по монете и сумма в пути.
#[derive(Default, Debug, Clone)]
pub struct Exposure {
    pub per_coin: HashMap<Asset, Decimal>,
    pub in_transit: Decimal,
    /// Решение 534: в пути по сетям (ключ — сеть монеты сделки, Asset.chain) — только в новой базе (у каждой сети свой
    /// money.max_in_transit_usd); в старой базе пусто, лимит считает in_transit, как раньше.
    pub in_transit_net: HashMap<Option<crate::core::types::ChainId>, Decimal>,
}

/// Сколько USDT можно вложить в сделку направления по лимитам (без запроса баланса площадки — решение 94).
/// Принимает: ядро, контекст направления, режим (зафиксирован вызывающим). Возвращает: сумму USDT (> 0).
/// Ошибки: не задан лимит, лимит исчерпан; в сухом режиме — не задан dry.budget_usdt.
pub async fn budget(core: &Core, cx: &DirCtx, mode: &super::dry::Mode) -> Result<Decimal, String> {
    // Решение 141: составляющие — limits_parts.rs (та же формула; «без потолка» пишет, какая ограничила).
    let p = super::limits_parts::parts(core, &cx.dir, mode)?;
    let cap = p.cap();
    if cap <= Decimal::ZERO {
        let virt = p
            .dry
            .map(|b| format!(", виртуальный бюджет dry.budget_usdt {b}"))
            .unwrap_or_default();
        return Err(format!(
            "нет бюджета: на сделку {}, остаток на монету {}, остаток лимита в пути {}{virt}",
            p.per_trade, p.coin_left, p.transit_left
        ));
    }
    Ok(cap)
}

/// Предел списания покупки прямо перед ордером (решение 94): меньшее из бюджета плана и свободного баланса котируемой
/// монеты на A, прочитанного сейчас одним запросом (решение 405 — за вычетом резерва возвратов USDT, cash_return_hold.rs).
/// Принимает: ядро, направление, бюджет плана, счёт DEX сделки. Возвращает: Cap. Ошибки: не задан venue.quote_asset у A, сбой балансов, свободно 0 (с резервом — сумма и сделки резерва).
pub async fn buy_cap(
    core: &Core,
    d: &crate::core::types::Direction,
    budget: Decimal,
    acc: Option<&crate::core::types::DexAccountId>,
) -> Result<Cap, String> {
    let (free, quote, h) = buy_free(core, d, acc).await?;
    let budget = if free <= Decimal::ZERO { own_budget(core, d, budget) } else { budget };
    let own = own_left(free, &h);
    let (cap, free, quote) = cap_of(&d.buy_on, budget, (free, quote), &h)?;
    Ok(Cap { cap, free, quote, own })
}

/// Предел списания покупки: он и свободно — в валюте сети, её тикер; `own` — то же свободно, как его держит биржа, в валюте пары (решение 770).
#[derive(Debug, Clone, PartialEq)]
pub struct Cap {
    pub cap: Decimal,
    pub free: Decimal,
    pub quote: String,
    pub own: Decimal,
}

/// Свободное после резерва в валюте пары — по прочитанному buy_free. Принимает: его свободное, резерв. Ошибок нет.
pub(super) fn own_left(free: Decimal, h: &super::cash_return_hold::Held) -> Decimal {
    h.free.map_or(free, |raw| super::cash_return_hold::spendable(raw, h))
}

/// Множитель валюты пары покупки в валюту сети и её тикер. None — это она и есть или списка валют у биржи нет. Ошибки: текст — нет K, валюта
/// сети не задана; валюта вторая, а списка валют у ядра нет.
fn to_net(core: &Core, d: &crate::core::types::Direction, quote: &str) -> Result<Option<(Decimal, String)>, String> {
    if !super::free_cash::listed(core, &d.buy_on) {
        // Основная валюта без списка — она и есть валюта сети. Вторая без списка — K неизвестен, а не 1 (судья, С3).
        return if d.buy_cash.is_base() { Ok(None) } else { Err(format!("{}: курс {quote} неизвестен — список валют биржи пуст или ещё не прочитан", d.buy_on.0)) };
    }
    let net = super::net_cash::of_dir(core, d)?;
    let ratio = super::cash_rate::now(core, &net).ratio(&d.buy_on, quote).map_err(|e| e.to_string())?;
    Ok(ratio.map(|x| (x, net)))
}

/// Валюту пары покупки не перевести в валюту сети: нет K. Валюта одна или списка валют у биржи нет — false. Ошибок нет.
pub(super) fn no_rate(core: &Core, d: &crate::core::types::Direction) -> bool {
    let at = At { venue: Some(&d.buy_on.0), coin: None };
    let quote = crate::settings::venue_quotes::name(&core.inner.deps.settings, at, &d.buy_cash);
    quote.is_ok_and(|q| to_net(core, d, &q).is_err())
}

/// Бюджет плана (он в валюте сети) для текста отказа — в валюте пары. K нет — как есть. Ошибок нет.
fn own_budget(core: &Core, d: &crate::core::types::Direction, budget: Decimal) -> Decimal {
    let at = At { venue: Some(&d.buy_on.0), coin: None };
    let quote = crate::settings::venue_quotes::name(&core.inner.deps.settings, at, &d.buy_cash).unwrap_or_default();
    to_net(core, d, &quote).ok().flatten().map_or(budget, |(x, _)| budget / x)
}

/// Что делает: предел списания по уже прочитанному (М6/М7 ревью t191: та же сумма резерва и в вычете, и в тексте).
/// Принимает: площадку A, бюджет плана, (свободно ПОСЛЕ резерва, тикер), резерв, из которого оно посчитано.
/// Возвращает: (min(бюджет, свободно), свободно, тикер). Ошибки: свободно 0 — none_free + сумма и сделки резерва.
pub fn cap_of(
    a: &VenueId,
    budget: Decimal,
    (free, quote): (Decimal, String),
    h: &super::cash_return_hold::Held,
) -> Result<(Decimal, Decimal, String), String> {
    if free <= Decimal::ZERO {
        return Err(zero_text(a, &quote, h, Some(budget)));
    }
    Ok((budget.min(free), free, quote))
}

/// Текст отказа «свободно 0»: none_free (начало прежнее — окно ставит метку «баланс») и, если есть, резерв возвратов
/// (решение 405; требование Тиграна 18.11: что хотели купить, сколько на счёте, сколько и чьё в резерве, что делать —
/// cash_return_hold_text.rs). Принимает: площадку, тикер, резерв, бюджет покупки (None — предпроверка). Ошибок нет.
pub fn zero_text(
    a: &VenueId,
    quote: &str,
    h: &super::cash_return_hold::Held,
    budget: Option<Decimal>,
) -> String {
    super::cash_return_hold_text::zero(&none_free(a, quote), h, budget, quote)
}

/// Чтение для buy_cap: валюта пары покупки на A (решение 770; у основной — venue.quote_asset) и её свободный баланс — один запрос;
/// решение 405 — за
/// вычетом резерва возвратов USDT на A (у DEX — кошелька; cash_return_hold.rs; резерва нет — то же число, что раньше).
/// Решение 266 (precheck.balance_first = да): тем же кодом баланс читает предпроверка (precheck_balance.rs) — до
/// расчёта, один раз на сделку. Принимает: ядро, направление, счёт DEX сделки. Возвращает: (свободно после резерва,
/// её тикер, резерв — для текста отказа). Решение 770: валюта пары — не валюта сети: свободное и тикер — в валюте сети; 0 — в валюте пары.
/// Ошибки: не задан venue.quote_asset у A, сбой балансов, нет K валюты.
pub async fn buy_free(
    core: &Core,
    d: &crate::core::types::Direction,
    acc: Option<&crate::core::types::DexAccountId>,
) -> Result<(Decimal, String, super::cash_return_hold::Held), String> {
    let at = At {
        venue: Some(&d.buy_on.0),
        coin: None,
    };
    let quote = crate::settings::venue_quotes::name(&core.inner.deps.settings, at, &d.buy_cash)
        .map_err(|e| e.message)?;
    let venue = d.buy_on.clone();
    let free = free_now(core, &venue, acc, &quote).await?;
    let mut h = super::cash_return_hold::held(core, &venue, acc, &quote);
    // Для текста отказа (требование Тиграна 18.11): сколько на счёте до резерва и где.
    h.free = Some(free);
    h.place = Some(super::deal_words::place(core, &venue, acc));
    let left = super::cash_return_hold::spendable(free, &h);
    if left > Decimal::ZERO
        && let Some((x, net)) = to_net(core, d, &quote)?
    {
        return Ok((left * x, net, h));
    }
    Ok((left, quote, h))
}

/// Текст «свободно 0» (buy_cap; решение 266 — и предпроверка). Принимает: площадку A, котируемую монету. Ошибок нет.
pub fn none_free(a: &VenueId, quote: &str) -> String {
    format!("на {} свободно 0 {quote}", a.0)
}

/// Свободный баланс котируемой монеты на площадке — ОДИН запрос прямо перед ордером покупки (решение 94).
/// Принимает: ядро, площадку, счёт DEX (решение 132; None — биржа), тикер котируемой монеты. Возвращает: свободную сумму (0, если монеты нет).
/// Ошибки: площадка не подключена, сбой запроса балансов (текст площадки, например лимит частоты).
pub async fn free_now(
    core: &Core,
    venue: &VenueId,
    acc: Option<&crate::core::types::DexAccountId>,
    quote: &str,
) -> Result<Decimal, String> {
    // Решение 132: у DEX — баланс кошелька счёта (сделки или перегона).
    let a = core
        .inner
        .deps
        .gw
        .get_as(venue, acc)
        .await
        .map_err(|e| e.message)?;
    // Решение 113: баланс одной монеты — у DEX один balanceOf, а не запрос по каждому токену кошелька (~11 с);
    // у биржи — тот же один REST балансов (по умолчанию контракта).
    let free = a
        .balance(quote)
        .await
        .map_err(|e| format!("{}: балансы: {}", venue.0, e.message))?
        .map(|b| b.free)
        .unwrap_or_default();
    if acc.is_none() {
        super::free_cash::note(core, venue, quote, free);
    }
    Ok(free)
}

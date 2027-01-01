//! Файл: core/cash_return.rs
//! Что делает: возврат USDT между биржей и кошельком (решение 34). Режим usdt_return.mode:
//! «в каждой сделке» (per_trade) — после закрытия сделки выручка переводится с B обратно на A
//! (стоимость перегона уже была в расчёте сделки, costs.rs); «отдельно» (separate) — при сверке
//! балансов: на площадке USDT меньше usdt_return.low_balance_usd — перегнать usdt_return.amount_usd
//! с площадки, где USDT хватает (решение 118: донор — только если у него после отдачи не меньше его порога; свободное
//! ведётся по ходу круга). «В каждой сделке» уходит выручка минус комиссия продажи в котируемой монете. Каждый перегон — уведомление usdt.relayed. Сухой режим (решение 74, dry.rs) — «отдельно»
//! не перегоняет; «в каждой сделке» — часть начатой сделки, она доводится как обычно.
//! Кнопка «Продать и перегнать» (решение 101, deal.return_usdt) — перегон выручки этой сделки при любом режиме.
//! Решение 138: возврат выручки закрытой сделки решает cash_return_deal.rs (общий шаг ledger::finish), здесь — сам
//! перегон (relay) и режим «отдельно». Решение 236: перегон возвращает итог (Relayed: ушло, зачислено, газ в USDT) —
//! затраты возврата входят в итог сделки (deal_return_cost.rs).
//! Кто вызывает: cash_return_job.rs (relay, relay_try), cash_return_retry.rs (relay_try, решение 163), reconcile.rs (separate).
//! От чего зависит: cash_chain.rs (сеть возврата — то же правило, что у dirctx.rs; биржа ↔ биржа — cex_net.rs, решение 533), transfers.rs, net_ready.rs (решение 489: USDT сети, «перечитывается»), engine.rs (адрес USDT), dry.rs, deal_return_cost.rs (Relayed, газ в USDT), settings.
//! Решение 249: «отдельно» биржа → биржа — только если разрешено venue.cex_cex обеих и списком venue.cex_cex_deny
//! донора (cex_link::pair); иначе этот донор не берётся.
//! Решение 611: «отдельно» — перевод под записью в базе (cash_transfer/record.rs): исход неизвестен — получатель ждёт человека;
//! сообщение о сбое — cash_return/failed.rs (вывод мог уйти — «проверьте», кнопки перевода нет).
//! Решение 770: часть едет в своей валюте (Cargo.cur, route_in): USDC — как USDC, а не основной валютой биржи.
//! Решение 731: «отдельно» не берёт деньги с биржи, которая сейчас закрыла вывод (withdraw_closed_cash.rs) — следующая сверка выберет снова.
//! Настройки: usdt_return.mode, usdt_return.low_balance_usd, usdt_return.amount_usd (по площадке), venue.quote_asset;
//! venue.cex_cex, venue.cex_cex_deny (через cex_link.rs).

use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::core::types::{Asset, DexAccountId, VenueId};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::cash_transfer::record;
use super::cex_net::Own;
use super::deal_return_cost::Relayed;
use super::engine::Core;
use super::op_error::OpError;

pub mod failed;

/// Держатель USDT в сверке: площадка и счёт DEX (None — биржа).
pub type Holder = (VenueId, Option<DexAccountId>);

/// Что делает: монета перегона денег с `venue` на `to`: сторона DEX задаёт сеть и адрес токена в обе стороны; биржа ↔
/// биржа — сеть своего бота (решение 533, cash_chain::route → cex_net.rs: старая база — сеть по умолчанию, как раньше;
/// новая — сеть монеты сделки, у перевода без сделки — сеть по валюте бирж). Принимает: ядро, отправителя, получателя,
/// чей перевод. Возвращает: монету (сеть, тикер venue.quote_asset, адрес валюты сети). Ошибки: межсетевой перевод между
/// DEX, валюта не та, адрес валюты сети неизвестен, сеть биржа ↔ биржа не определена.
pub fn route_asset(core: &Core, venue: &VenueId, to: &VenueId, own: Own) -> Result<Asset, String> {
    let from_dex = super::daily_venue::is_dex(core, &venue.0);
    let to_dex = super::daily_venue::is_dex(core, &to.0);
    one_net(core, venue, to)?;
    let ticker = crate::settings::venue_quotes::base(&core.inner.deps.settings, At { venue: Some(&venue.0), coin: None })
        .map_err(|e| e.message)?;
    // Живой бот 29.11.2026: одно правило сети возврата для перегона и расчёта направления (cash_chain.rs, dirctx.rs).
    let (network, tag) = super::cash_chain::route(core, venue, to, own)?;
    let network = &network;
    // Этот путь проводит USDT. Вернуть USDC можно лишь с отдельным подтверждённым обменом.
    let other = crate::settings::venue_quotes::own(&core.inner.deps.settings, to);
    // Решение 530: переводится только валюта сети перевода.
    let net = super::net_cash::of_tag(core, tag.as_ref())?;
    super::settlement::direct_return(&net, &ticker, other.as_deref())?;
    let addr = super::net_ready::usdt_of(core, network, tag.as_ref())?;
    if from_dex || to_dex {
        bound(core, network, addr)?;
    }
    let asset = Asset {
        chain: tag,
        ticker,
        contract: Some(addr),
    };
    if from_dex != to_dex {
        let cex = if from_dex { to } else { venue };
        super::net_ready::direct_cash(core, cex, &asset, !from_dex)?;
    }
    Ok(asset)
}

/// Кошельки DEX двух сетей: такого перевода нет. Ошибки: текст причины.
fn one_net(core: &Core, venue: &VenueId, to: &VenueId) -> Result<(), String> {
    let dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
    if dex(venue) && dex(to) && venue != to && super::chain::tag_of_dex(core, venue)? != super::chain::tag_of_dex(core, to)? {
        return Err(format!("{} → {}: для возврата USDT нужен межсетевой перевод", venue.0, to.0));
    }
    Ok(())
}

/// Адрес валюты сети — тот же, что подтверждён у площадки DEX. Ошибки: текст причины.
fn bound(core: &Core, dex: &VenueId, addr: alloy_primitives::Address) -> Result<(), String> {
    if let Some(bound) = super::settlement_market::configured(core, dex)?
        && bound.contract != Some(addr)
    {
        return Err("Адрес расчётного токена DEX отличается от подтверждённого адреса прямого возврата".into());
    }
    Ok(())
}

/// Решение 770: монета перегона в валюте части `cur` — обе стороны её держат (cash_return_drift.rs own). None и основная валюта обеих сторон — route_asset, как раньше.
/// Другая едет сама собой: сеть перевода та же, адрес — из справочников бирж, отправитель её выводит, получатель принимает. Ошибки: чего нет.
pub(super) fn route_in(core: &Core, venue: &VenueId, to: &VenueId, own: Own, cur: Option<&str>) -> Result<Asset, String> {
    let Some(cur) = cur else { return route_asset(core, venue, to, own) };
    one_net(core, venue, to)?;
    let s = &core.inner.deps.settings;
    let (network, tag) = super::cash_chain::route(core, venue, to, own)?;
    let in_net = super::net_cash::of_tag(core, tag.as_ref())? == cur;
    let main = crate::settings::venue_quotes::base(s, at(venue)).is_ok_and(|m| m == cur);
    if in_net && main && crate::settings::venue_quotes::own(s, to).is_none_or(|m| m == cur) {
        return route_asset(core, venue, to, own);
    }
    let dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
    let addr = super::registry_chains::cash_of(core, tag.as_ref(), cur)?;
    if in_net && (dex(venue) || dex(to)) {
        bound(core, &network, addr)?;
    }
    let asset = Asset { chain: tag, ticker: cur.to_string(), contract: Some(addr) };
    for (v, out) in [(venue, true), (to, false)] {
        if !dex(v) {
            super::net_ready::cash_row(core, v, &asset, out)?;
        }
    }
    Ok(asset)
}

/// Решение 770: биржа вывод отклонила, а по её справочнику сумма меньше минимума — к её ответу обе суммы. Справочник мог отстать: до запроса по нему не судим. Минимум в ответе уже
/// назван, вывод мог уйти, отправитель — кошелёк DEX — ответ как есть. Ошибок нет.
fn small(core: &Core, from: &VenueId, (asset, amount): (&Asset, Decimal), mut e: OpError) -> OpError {
    let row = Some(from).filter(|v| e.withdraw_unsent() && !super::daily_venue::is_dex(core, &v.0)).and_then(|v| super::net_ready::cash_row(core, v, asset, true).ok());
    if let Some(min) = row.and_then(|i| i.withdraw_min).filter(|min| amount < *min).map(|min| min.normalize().to_string())
        && !e.message.contains(&min)
    {
        e.message.push_str(&format!("; {} {} меньше минимума вывода {min} {}", amount.normalize(), asset.ticker, asset.ticker));
    }
    e
}

/// Имя валюты для запроса остатка отправителя: на бирже — тикер; кошелёк DEX по тикеру знает только валюту сети, другую — по адресу. Ошибок нет.
pub(super) fn purse(core: &Core, from: &VenueId, asset: &Asset) -> String {
    if super::daily_venue::is_dex(core, &from.0) && super::quote_unit::of(core, from) != asset.ticker {
        return super::venue_ticker::balance_key(core, asset, from);
    }
    asset.ticker.clone()
}

/// Чьи деньги едут: чей перевод (решение 533: монета сделки или без монеты — сеть биржа ↔ биржа) и валюта, в которой они едут (решение 770, cash_return_drift.rs own; None — основная валюта биржи).
#[derive(Debug, Clone, Copy)]
pub(super) struct Cargo<'a> {
    pub own: Own<'a>,
    pub cur: Option<&'a str>,
}

impl<'a> From<Own<'a>> for Cargo<'a> {
    fn from(own: Own<'a>) -> Self {
        Self { own, cur: None }
    }
}

/// Кто просит перевод. Человек решает сам: о минимуме депозита его спрашивают до перевода — у «Перегнать» вторым подтверждением (manual_cash.rs), у ручного перевода — в сводке
/// (cash_transfer_check.rs deposit_min_manual).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Bot,
    Human,
}

/// Начало отказа бота слать сумму меньше минимума депозита получателя: повтор откажет так же (cash_return_retry.rs fail).
pub(super) const LITTLE: &str = "меньше минимума депозита";

/// Что делать с такой суммой.
pub(super) const TOGETHER: &str = "отдельно эту сумму не переводите: отправьте её вместе с другими деньгами, чтобы дошло не меньше минимума";

/// Почему бот эту сумму не отправит: дойдёт меньше минимума депозита получателя, и она могла бы пропасть. None — отправит. Только память. Ошибок нет.
pub(super) fn little(core: &Core, (from, to): (&VenueId, &VenueId), amount: Decimal, cargo: Cargo<'_>) -> Option<String> {
    let words = less(core, (from, to), amount, cargo)?;
    Some(format!("{LITTLE}: {words} — сумма могла бы пропасть; вывод не запрошен, деньги на {}", crate::notify::human::venue(&from.0)))
}

/// То же числами: «из 5.5 USDT дойдёт 4.5, а BingX зачисляет от 5». None — дойдёт достаточно или минимум не известен. Ошибок нет.
pub(super) fn less(core: &Core, (from, to): (&VenueId, &VenueId), amount: Decimal, cargo: Cargo<'_>) -> Option<String> {
    let asset = route_in(core, from, to, cargo.own, cargo.cur).ok()?;
    let (arrives, min) = super::cash_return_quote::below_deposit(core, from, to, &asset, amount)?;
    let sum = amount.normalize();
    let come = arrives.map_or_else(|| format!("не больше {sum} (комиссия вывода неизвестна)"), |x| x.normalize().to_string());
    Some(format!("из {sum} {} дойдёт {come}, а {} зачисляет от {}", asset.ticker, crate::notify::human::venue(&to.0), min.normalize()))
}

/// Перегон USDT с from на to. Принимает: …, счёт DEX перегона (решение 132; None — DEX не участвует), сумму, что едет (Cargo).
/// Возвращает: итог перегона (решение 236: ушло, зачислено, газ в USDT). Ошибки: перегон не состоялся (OpError; уже в
/// журнале и usdt.relay_failed).
#[allow(clippy::too_many_arguments)]
pub(super) async fn relay(
    core: &Core,
    id: &str,
    from: &VenueId,
    to: &VenueId,
    acc: Option<&DexAccountId>,
    amount: Decimal,
    cargo: impl Into<Cargo<'_>>,
    who: Who,
) -> Result<Relayed, OpError> {
    let cargo = cargo.into();
    let res = relay_try(core, id, from, to, acc, amount, cargo, who).await;
    if let Err(e) = &res {
        failed::tell(core, id, (from, to), acc, (amount, cargo.own != Own::Free, cargo.cur), e).await;
    }
    res
}

/// Перегон как relay, но сбой не извещается (решение 163: при повторах возврата выручки итог извещает
/// cash_return_retry.rs — журнал на каждую попытку, Telegram только когда повторы кончились). Успех — журнал и
/// usdt.relayed. Принимает: как relay (чей перевод — для сети биржа ↔ биржа, решение 533). Возвращает: итог перегона
/// (решение 236): ушло с площадки (после округления вывода), зачислено, газ вывода не в USDT — в USDT (затраты
/// возврата, deal_return_cost.rs). Ошибки: перегон не состоялся (OpError).
#[allow(clippy::too_many_arguments)]
pub(super) async fn relay_try(
    core: &Core,
    id: &str,
    from: &VenueId,
    to: &VenueId,
    acc: Option<&DexAccountId>,
    amount: Decimal,
    cargo: Cargo<'_>,
    who: Who,
) -> Result<Relayed, OpError> {
    let deps = &core.inner.deps;
    if let Some(why) = Some(who).filter(|w| *w == Who::Bot).and_then(|_| little(core, (from, to), amount, cargo)) {
        return Err(OpError::from(why));
    }
    // Решение 108: ожидание баланса у отправителя и повтор при откате (cash_relay_retry.rs).
    let a = route_in(core, from, to, cargo.own, cargo.cur)?;
    let sent_q = super::transfers::floored(core, from, &a, amount);
    let (sent, t) = super::cash_relay_retry::send(core, id, from, to, acc, &a, amount)
        .await
        .map_err(|e| if cargo.cur.is_some() { small(core, from, (&a, amount), e) } else { e })?;
    let net = deps.gw.get(from).await.is_ok_and(|g| g.use_net_withdrawal_budget());
    let sent_q = if net { sent.amount } else { sent_q };
    // Решение 587: часть с вводом человека могла уйти меньше на допуск — «ушло» по принятому площадкой выводу.
    let sent_q = super::manual_own::human_hold::sent(core, id, from, sent_q);
    // Решение 236: газ кошелька DEX (BNB) — в USDT по живой цене; комиссия в USDT уже в «ушло − зачислено».
    let (fee_usd, fee_note) = match super::deal_return_cost::fee_usd(
        core,
        id,
        from,
        &a.ticker,
        sent.fee.as_ref(),
    )
    .await
    {
        Ok(v) => (v, None),
        Err(e) => {
            let n = format!(
                "отдельную затрату возврата не удалось оценить ({e}); удержание из отправленной суммы уже учтено по зачислению"
            );
            deps.log(
                Level::Warn,
                "core.usdt_return",
                Some(&from.0),
                format!("{id}: {n}"),
                None,
            )
            .await;
            (None, Some(n))
        }
    };
    let name = cargo.cur.unwrap_or("USDT");
    let mut text = format!(
        "{id}: {name} {amount}: {} → {}, зачислено {}",
        from.0, to.0, t.amount
    );
    if let Some(fee) = &sent.fee {
        text.push_str(&format!(
            "; вывод {}, история {} (сеть {}), затрата {:?} {} {}",
            sent.venue_ref,
            sent.asset.ticker,
            if sent.network.is_empty() {
                "не указана"
            } else {
                &sent.network
            },
            fee.kind,
            fee.amount.normalize(),
            fee.asset
        ));
    }
    deps.log(Level::Info, "core.usdt_return", Some(&from.0), &text, None)
        .await;
    // Решение 164: текст Telegram — человеческий.
    let tg = crate::notify::human::Msg::new(crate::notify::human::OK, format!("{name} перегнаны"))
        .line(format!(
            "{} {}",
            crate::notify::human::amount(amount, name),
            crate::notify::human::route(&from.0, &to.0)
        ))
        .kv("Зачислено", crate::notify::human::amount(t.amount, name))
        .id(id)
        .render();
    deps.notify("usdt.relayed", Some(&from.0), &tg).await;
    Ok(Relayed {
        sent: sent_q,
        credited: t.amount,
        fee_usd,
        fee_note,
    })
}

/// Режим «отдельно»: по свободным USDT площадок (из сверки). Решение 132: у DEX — каждый кошелёк отдельно; перегон
/// биржа ↔ DEX — только между биржей и её кошельком по маппингу, между кошельками DEX — нет.
/// Принимает: (площадка, счёт DEX) → свободно USDT.
/// Ошибок нет: не заданы пороги площадки — она пропускается (журнал пишет reconcile.rs); сухой режим — ничего.
pub async fn separate(core: &Core, free: &HashMap<Holder, Decimal>) {
    let s = &core.inner.deps.settings;
    if s.text("usdt_return.mode", At::default()).ok().as_deref() != Some("separate") {
        return;
    }
    // Сухой режим (решение 74): перегон без сделки — тоже перевод денег, не выполняется.
    if let Some(why) = super::dry::blocks(s) {
        // Шаг 12 (решение 541): файл переименован, цель строки журнала процесса — прежняя (бывший module_path!).
        tracing::info!(target: "arb::core::usdt_return", "перегон USDT «отдельно» пропущен: {why}");
        return;
    }
    // Решение 118 (Я-13): свободное ведётся по ходу круга — донор не отдаёт дважды, получатель не становится донором
    // тех же денег; донор — только если после отдачи у него не меньше его порога (иначе перегон туда-обратно).
    let mut free = free.clone();
    let low_of = |h: &Holder| s.decimal("usdt_return.low_balance_usd", at(&h.0)).ok();
    let holders: Vec<Holder> = free.keys().cloned().collect();
    let key = |h: &Holder| crate::notify::acts::end_key(&h.0.0, h.1.as_ref().map(|a| a.0.as_str()));
    for low_h in &holders {
        let (Some(low), Ok(amount)) = (
            low_of(low_h),
            s.decimal("usdt_return.amount_usd", at(&low_h.0)),
        ) else {
            continue;
        };
        // Решение 611: перевод этому получателю не закрыт — деньги могут быть в пути: сам бот не шлёт ни с кого.
        if free.get(low_h).is_none_or(|h| *h >= low) || record::incoming(core, &key(low_h)) {
            continue;
        }
        let donor = free
            .iter()
            .filter(|(h, f)| *h != low_h && low_of(h).is_some_and(|l| **f - amount >= l))
            .filter(|(h, _)| pair_ok(core, h, low_h) && super::withdraw_closed_cash::refusal(core, &h.0).is_none())
            // Решение 249: донор-биржа → биржа-получатель — по venue.cex_cex обеих и списку venue.cex_cex_deny донора.
            .filter(|(h, _)| {
                h.1.is_some()
                    || low_h.1.is_some()
                    || super::cex_link::pair(s, &h.0.0, &low_h.0.0).is_none()
            })
            .max_by_key(|(_, f)| **f)
            .map(|(h, _)| h.clone());
        if let Some(from) = donor {
            // Сумма меньше минимума депозита не уйдёт; сказать об этом — один раз на пару и сумму, а не каждой сверкой.
            if little(core, (&from.0, &low_h.0), amount, Own::Free.into()).is_some() {
                static TOLD: std::sync::Mutex<Vec<(Holder, Holder, Decimal)>> = std::sync::Mutex::new(Vec::new());
                let this = (from.clone(), low_h.clone(), amount);
                let mut told = super::engine::lk(&TOLD);
                if told.contains(&this) {
                    continue;
                }
                told.push(this);
            }
            let id = format!("u{}", chrono::Utc::now().format("%Y%m%d%H%M%S%3f"));
            let acc = from.1.clone().or_else(|| low_h.1.clone());
            // Итог перегона «отдельно» — в журнале и уведомлениях (relay); сверка продолжается.
            // Решение 533: перегон без сделки — биржа ↔ биржа по сети валюты бирж (cex_net::by_cash).
            let job = Box::pin(relay(core, &id, &from.0, &low_h.0, acc.as_ref(), amount, Own::Free, Who::Bot));
            let unit = super::quote_unit::of(core, &from.0);
            let x = record::Open::new(&id, (key(&from), key(low_h)), amount, unit);
            let _ = Box::pin(record::guarded(core, x, acc.as_ref(), job)).await;
            *free.entry(from).or_default() -= amount;
            *free.entry(low_h.clone()).or_default() += amount;
        }
    }
}

/// Можно ли перегнать между двумя держателями (решение 132): биржа ↔ биржа — да (решение 249 — ещё правила cex_link.rs
/// в separate); биржа ↔ кошелёк DEX — только если
/// кошелёк привязан к этой бирже в маппинге; кошелёк ↔ кошелёк — нет. Ошибок нет.
fn pair_ok(core: &Core, a: &Holder, b: &Holder) -> bool {
    let acc = core.inner.deps.settings.accounts();
    match (&a.1, &b.1) {
        (None, None) => true,
        // Решение 540: строка биржи в сети площадки DEX держателя (старая база — как раньше).
        (Some(w), None) => acc.row_at(&b.0.0, &a.0.0).as_deref() == Some(w.0.as_str()),
        (None, Some(w)) => acc.row_at(&a.0.0, &b.0.0).as_deref() == Some(w.0.as_str()),
        (Some(_), Some(_)) => false,
    }
}

/// Область настройки «площадка». Принимает: площадку. Возвращает: At. Ошибок нет.
fn at(v: &VenueId) -> At<'_> {
    At {
        venue: Some(&v.0),
        coin: None,
    }
}

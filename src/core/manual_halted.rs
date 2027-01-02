//! Файл: core/manual_halted.rs
//! Что делает: ручной разбор сделки, которую бот сам довести не может (решение 100):
//! «Продать сейчас» для остановленной сделки (Halted) — бот продаёт по рынку то, что реально лежит на площадке
//! (не больше количества сделки); «Продано вручную» — человек продал сам и вводит полученные USDT: сделка
//! закрывается этим фактом (вместо предварительного убытка, решение 53). Решения 236, 587: ввод — выручка человека только
//! за его монеты; дальше бот сам возвращает и свою выручку, и ввод (папка manual_own). Плюс «сколько монет реально на площадке»
//! (on_hand) — общий для «Продать сейчас» по алерту, по остановленной сделке и «Вернуть боту»; у продаж — on_hand_sell:
//! монеты не на торговом счёте биржи сначала переводятся на него (to_trading.rs, решение 174).
//! «Продать и перегнать» (решение 101) — то же, плюс выручка USDT на площадку покупки (deal.return_usdt); решение 235 —
//! продажа на площадке, где больше после всех затрат перевода (manual_relay.rs), без порогов убытка.
//! Решение 177: продажа кнопкой — ручная команда (risk_count.rs), итог отдельным событием (manual_outcome.rs).
//! Кто вызывает: core/commands.rs (команды SellHalted, SellHaltedReturn, SoldManually), manual.rs (sell_now), manual_return.rs.
//! От чего зависит: deal.rs, ledger.rs, sell.rs, manual.rs, manual_wait.rs (решение 405: ожидание окончания сделок монеты), native.rs, to_trading.rs, deps.rs (шлюз — балансы),
//! manual_own (захват записи, проверка ввода, хранение ввода и тексты «Продано вручную»).
//! Настройки: risk.min_bnb_balance — через native.rs (газовая монета на DEX — сверх резерва на газ, решение 62);
//! manual.sold_max_over_pct — через manual_own/sold_check.rs.

use rust_decimal::Decimal;

use crate::core::types::{Asset, SaleLeast, VenueId};

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Сколько монет можно продать на площадке: реальный свободный баланс (BNB на DEX — сверх резерва на газ и газа
/// продажи), не больше `cap`. Решение 132: у DEX — баланс кошелька сделки. Принимает: ядро, сделку, площадку, монету,
/// предел. Возвращает: количество и заметку для хронологии. Ошибки: шлюз, балансы, ноль, нет кошелька сделки.
pub async fn on_hand(
    core: &Core,
    deal: &Deal,
    venue: &VenueId,
    asset: &Asset,
    cap: Decimal,
) -> Result<(Decimal, Option<String>), String> {
    let gw = super::dex_account::venue_of(core, deal, venue).await?;
    let on = super::venue_ticker::ticker_on(core, asset, venue);
    let free = free_of(core, gw.as_ref(), venue, asset).await?;
    let native = super::native::is_native(core, asset);
    let free = super::native::spendable(core, venue, native, &on, free)?;
    let (free, note) = super::native::minus_sell_gas(core, &gw, venue, asset, free).await;
    if free <= Decimal::ZERO {
        return Err(format!(
            "на {} нет свободных {} — если продали сами, нажмите «Продано вручную»",
            venue.0, asset.ticker
        ));
    }
    Ok((free.min(cap), note))
}

/// Свободный баланс монеты на площадке (торговый счёт биржи; у DEX — кошелёк вида `gw`, решение 132), без резервов.
/// Общий для on_hand и сверки остатка перед автоматической продажей (core/remain_fact.rs, решение 222).
/// Принимает: ядро, адаптер (вид на счёт сделки), площадку, монету. Возвращает: free (монеты нет — 0). Ошибки: шлюз.
pub async fn free_of(
    core: &Core,
    gw: &dyn crate::gateway::contract::Venue,
    venue: &VenueId,
    asset: &Asset,
) -> Result<Decimal, String> {
    // Решение 113: баланс одной монеты (у DEX — 1–2 запроса к узлу, а не по каждому токену кошелька).
    // Решение 211: баланс площадки — у биржи по её тикеру, у DEX по адресу (balance_key); резерв BNB — по тикеру.
    Ok(gw
        .balance(&super::venue_ticker::balance_key(core, asset, venue))
        .await
        .map_err(|e| format!("{}: балансы: {}", venue.0, e.message))?
        .map_or(Decimal::ZERO, |x| x.free))
}

/// «Продать сейчас» / «Продать и перегнать» (решение 174, живой случай ION 05.11): монеты сделки, лежащие на бирже не
/// на торговом счёте (фонд / main / Funding), сначала переводятся на торговый общим шагом to_trading::top_up (тот же, что у
/// кнопки «Продать» панели «Балансы»), не больше количества сделки; затем — on_hand по торговому счёту.
/// Принимает и возвращает — как on_hand (заметка — с текстом перевода). Ошибки: как on_hand и сбой перевода.
pub async fn on_hand_sell(
    core: &Core,
    deal: &Deal,
    venue: &VenueId,
    asset: &Asset,
    cap: Decimal,
) -> Result<(Decimal, Option<String>), String> {
    let gw = super::dex_account::venue_of(core, deal, venue).await?;
    // Решение 211: площадке — её тикер монеты.
    let on = super::venue_ticker::on_venue(core, asset, venue);
    let moved = super::to_trading::top_up(gw.as_ref(), &on, cap).await?;
    match (on_hand(core, deal, venue, asset, cap).await, moved) {
        (Ok((q, note)), Some(m)) => Ok((
            q,
            Some(match note {
                Some(n) => format!("{m}; {n}"),
                None => m,
            }),
        )),
        (Ok(x), None) => Ok(x),
        (Err(e), Some(m)) => Err(format!("{m}; {e}")),
        (Err(e), None) => Err(e),
    }
}

/// Ставит количество сделки по реальному балансу (заметка, если меньше). Ошибок нет.
pub fn set_qty(deal: &mut Deal, qty: Decimal, note: Option<String>) {
    if qty < deal.qty {
        deal.note(format!(
            "На площадке {qty} из {} — продаётся то, что есть",
            deal.qty
        ));
    }
    deal.qty = qty;
    if let Some(n) = note {
        deal.note(n);
    }
}

/// «Продать сейчас» для остановленной сделки; ret — «Продать и перегнать» (решение 101); net — предел, который назвал вопрос (решение 770). Возвращает: текст. Ошибки: сделки нет, не остановлена, монет нет.
pub async fn sell_halted(core: &Core, deal_id: &str, ret: bool, net: Option<&SaleLeast>) -> Result<String, String> {
    // Решение 621: монеты ещё в пути — продавать нечего. Решение 521: сначала коридор цены биржи (sell_band.rs): не пройдёт — ордера нет.
    super::manual_own::stop_book::blocked(deal_id).map_or(Ok(()), Err)?;
    let snap = lk(&core.inner.deals)
        .get(deal_id)
        .filter(|d| d.step == Step::Halted)
        .cloned();
    if !ret && let Some(d) = snap {
        super::sell_for::fits(&d, net)?;
        let origin = crate::core::types::ManualAction::SellHalted {
            deal_id: deal_id.to_string(),
            net: net.cloned().map(Box::new),
        };
        super::sell_band::check(core, &d.id, (&d.at, d.held_asset(), d.qty), &origin, Some(&d))
            .await?;
    }
    // Проверка и смена шага под одним замком — двойное нажатие не запустит две продажи.
    let mut deal = {
        let mut deals = lk(&core.inner.deals);
        let d = deals
            .get_mut(deal_id)
            .ok_or(format!("сделки {deal_id} нет"))?;
        if d.step != Step::Halted {
            return Err(format!(
                "сделка {deal_id} не остановлена (шаг {:?})",
                d.step
            ));
        }
        if let Some(route) = &d.relay_route
            && d.transit_to.as_ref() == Some(&route.to)
        {
            return Err(format!(
                "Исход перевода {} → {} в сети {} не подтверждён. Сверьте вывод и зачисление.",
                route.from.0, route.to.0, route.source_network
            ));
        }
        if d.qty <= Decimal::ZERO && super::credit_fact::rest(d).is_none() {
            return Err(format!(
                "в сделке {deal_id} монет нет — закройте её «Продано вручную»"
            ));
        }
        // Решение 770: сделка уже другая, чем в вопросе, — продажи нет.
        super::sell_for::fits(d, net)?;
        d.step = Step::Selling;
        d.clone()
    };
    // Решение 118 (Я-2): одна сделка на монету — пока по монете идёт другая, продажа не запускается.
    let key = super::coin_key::CoinKey::of(deal.held_asset());
    if !super::coin_ride::take(core, &key) {
        if let Some(d) = lk(&core.inner.deals).get_mut(deal_id) {
            d.step = Step::Halted;
        }
        // Решение 405 (ответ Тиграна на ревью Н3): не отказ — ждём окончания идущих сделок монеты (manual_wait.rs).
        let old = format!(
            "по монете {} идёт другая сделка — продайте после её окончания",
            deal.direction.asset.ticker
        );
        return super::manual_wait::defer(core, &key, &deal.direction.asset.ticker, old);
    }
    // Решение 413 (шестое ревью, С-3): у сделки остаток «не присвоено» — «Продать сейчас» сначала решает его по факту
    // счёта в тихий момент (credit_rest::locked); не тихо или баланс не прочитан — отказ с причиной, сделка остаётся.
    match Box::pin(super::credit_rest::for_button(core, &mut deal)).await {
        Ok(None) => {}
        Ok(Some(t)) => {
            super::coin_ride::free_active(core, &key);
            return Ok(t);
        }
        Err(e) => {
            deal.step = Step::Halted;
            deal.note(format!("«Продать сейчас»: {e}"));
            Box::pin(super::ledger::save(core, &deal)).await;
            super::coin_ride::free_active(core, &key);
            return Err(e);
        }
    }
    match on_hand_sell(core, &deal, &deal.at, deal.held_asset(), deal.qty).await {
        Ok((qty, note)) => set_qty(&mut deal, qty, note),
        Err(e) => {
            deal.step = Step::Halted;
            deal.note(format!("«Продать сейчас»: {e}"));
            super::ledger::save(core, &deal).await;
            super::coin_ride::free_active(core, &key);
            return Err(e);
        }
    }
    // Решение 247, п. А (Тигран 10.11: согласовано): нажатие — новая цепочка повторов кнопки: счётчик автоматики
    // (Deal.unsent_retries) не наследуется, иначе после исчерпания автоматики кнопка давала одну попытку и Exhausted.
    deal.unsent_retries = 0;
    // Решение 770: и отказы с порогом прежней продажи — нажатие начинает с цены за валюту плана или с той, что показали (sell_for.rs agree).
    super::sell_for::agree(core, &mut deal, net);
    // Решение 496: и промахи продажи выхода — первое нажатие идёт по обычной цене газа.
    deal.exit_misses = 0;
    // Решение 268: и отметки «рыночный ордер отправлен» / «по коридору уходили в режим» — нажатие даёт кнопке свой
    // один рыночный повтор.
    deal.clear_range();
    // Решение 588: продаёт бот — цена покупки вместо рынка в оценке больше не берётся.
    deal.taken_unpriced = false;
    if ret {
        // Решения 101 и 235: лучшая площадка после затрат перевода (manual_relay.rs), затем выручка USDT — на площадку
        // покупки (cash_return.rs).
        deal.return_usdt = true;
        deal.note("«Продать и перегнать»: оценка всех площадок, продажа там, где больше после затрат, затем выручка на площадку покупки");
    } else {
        deal.note("«Продать сейчас»: продажа по рынку без порогов убытка (решение 235)");
    }
    super::ledger::save(core, &deal).await;
    let text = if ret {
        format!(
            "Сделка {deal_id}: оценка площадок для {} {} (сейчас на {}) и продажа по рынку запущены — итог придёт отдельно",
            deal.qty, deal.direction.asset.ticker, deal.at.0
        )
    } else {
        format!(
            "Сделка {deal_id}: продажа {} {} на {} по рынку запущена — итог придёт отдельно",
            deal.qty, deal.direction.asset.ticker, deal.at.0
        )
    };
    let c = core.clone();
    // Решение 177: ручная команда — не «ошибка площадки подряд» (risk_count.rs); итог — manual_outcome.rs.
    // Решение 235: кнопка — без порогов убытка на всём пути (manual_sell.rs); «Продать и перегнать» — manual_relay.rs.
    // Решение 497 (M1): подтверждение газа выше потолка (если дано) — в задачу продажи (exit_scope::carry).
    tokio::spawn(crate::gateway::exit_scope::carry(super::risk_count::manual(async move {
        super::sell_loop::hop(super::sell_entry::press(&c, deal, ret)).await;
        super::coin_ride::free_active(&c, &key);
    })));
    Ok(text)
}

/// «Продано вручную» — manual_own/sold.rs.
pub use super::manual_own::sold::sold_manually;

/// Критерий остановленной записи, которая ещё требует действий владельца. Решение 770: сделка, ждущая K, оценки в итоге дня не имеет, а запись её остаётся.
pub(crate) fn needs_review(d: &Deal) -> bool {
    d.step == Step::Halted && (d.qty > Decimal::ZERO || d.provisional_usd.is_some() || super::proceeds_ledger::waits_k(d))
}

impl Core {
    /// Остановленные сделки, которые ждут разбора человеком (экран «Ручное управление»): монеты ещё в сделке
    /// или в итоге дня стоит предварительный убыток. Ошибок нет.
    pub fn halted(&self) -> Vec<Deal> {
        let mut v: Vec<Deal> = lk(&self.inner.deals)
            .values()
            .filter(|d| needs_review(d))
            .cloned()
            .collect();
        v.sort_by_key(|d| std::cmp::Reverse(d.updated_at));
        v
    }
}

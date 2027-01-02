//! Файл: core/shown_net.rs
//! Что делает: решение 770, П7.3, часть 2 — «Продать», когда за валюту возврата R монету на DEX не продать (пути нет, домой R не уедет, её ордер отклонён или не исполнился), а за валюту сети D — можно.
//! Предпросмотр, запрос цены и отказ кнопки показывают D: сколько останется по худшей цене ордера, что с путём домой и почему не R. Число едет в самой команде (types/control.rs SaleLeast): «Да» на
//! один вопрос продаёт не хуже цифры из него, что бы ни показал другой. Команда без числа за D не продаёт: её отказ сам его покажет и положит в кнопку записи — для следующего нажатия.
//! R котируется и доедет, а мешает только отказ её ордера — выбирает человек: рядом вторая кнопка, «Продать за R», тоже с числом (SaleLeast.plan). Она забывает прежний отказ R и на D сама не переходит;
//! просмотр и отмена памяти об отказе не трогают.
//! Это предел одной продажи, без прежних; остаток после части — не хуже той же доли. R к нажатию снова продаётся и не хуже показанного — продают за неё (sell_for.rs agreed).
//! Пере-замер ордера остановила граница — следующее число считают от неё самой (sell_for.rs ended), у каждой валюты своей: от котировки кнопка отказывала бы вечно. Нажатие эту долю забывает: она уже в
//! числе команды.
//! Число — о площадке, где показано: «Продать и перегнать» везёт монету, только если цель после дороги не хуже (manual_relay.rs), а там продаёт по рынку, как раньше.
//! Кто вызывает: sale_preview.rs, sale_price.rs (look, look_plan), manual_outcome.rs (after), manual_feed.rs (fill), sell_for.rs (owes, way, least, pressed), manual_relay.rs (least), remeasure.rs (bound), api/control.rs и notify/press_confirm.rs
//! (Core::sale_question). От чего зависит: sell_for.rs (offer), gateway/sell_probe.rs, engine.rs. Память — в процессе. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualAction, ManualButton, ManualRecord, SaleLeast};
use crate::notify::human as hu;

use super::cash_return_way::Home;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что сделка помнит после отказа кнопки.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    /// Что предложили отказом: оно — в кнопках записи.
    least: Option<Box<SaleLeast>>,
    /// Вторая кнопка: за R, с её тикером. Её узнаёт и просмотр — отказ мог получить не человек, а бот.
    plan: Option<(Box<SaleLeast>, String)>,
    /// Путь домой, которого выручка последней котировки по показанной цене ещё не потеряла.
    owes: Decimal,
    /// Нынешний путь домой выручки, по которой судят показанную цену, и на сколько монет он посчитан. None — не посчитан.
    way: Option<(Decimal, Decimal)>,
    /// Числа — о части монет: глубины на все нет, а ордер части не прошёл. Часть продаёт только «Продать и перегнать».
    part: bool,
}

/// Что предложить: предел для команды, слова о нём и вторая кнопка — за R.
pub(super) struct Offer {
    pub least: Box<SaleLeast>,
    pub text: String,
    pub plan: Option<Box<SaleLeast>>,
    /// То же об одной второй кнопке — когда за D «здесь» не продать. Пусто — её нет.
    pub only: String,
}

/// Где стоит вторая кнопка: от этого её надпись.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// «Продать сейчас».
    Here,
    /// «Продать и перегнать».
    Return,
    /// Запрос цены.
    Ask,
}

/// Котировка по показанной цене: за R — её путь домой из выручки не вычтен, за D — вычтен (`Unknown` — вычитать нечего). Нужен границе ордера (remeasure.rs). Ошибок нет.
pub(super) fn owes(core: &Core, deal: &Deal, way: &Home) {
    let cost = if let Home::Costs(cost) = way { *cost } else { Decimal::ZERO };
    lk(&core.inner.net_shown).entry(deal.id.clone()).or_default().owes = cost;
}

/// Сейчас судят по этому пути домой: у остатка он меньше показанного. Ошибок нет.
pub(super) fn way(core: &Core, deal: &Deal, way: &Home) {
    let cost = if let Home::Costs(cost) = way { Some(*cost) } else { None };
    lk(&core.inner.net_shown).entry(deal.id.clone()).or_default().way = cost.map(|cost| (super::relay_part::qty(deal), cost));
}

/// Кнопка нажата: пути домой прежней продажи забыты. Ошибок нет.
pub(super) fn pressed(core: &Core, deal: &Deal) {
    if let Some(x) = lk(&core.inner.net_shown).get_mut(&deal.id) {
        (x.way, x.owes) = (None, Decimal::ZERO);
    }
}

/// Сколько должно остаться после дороги от продажи `qty` монет по показанной цене. None — продают не по ней. Ошибок нет.
pub(super) fn least(core: &Core, deal: &Deal, qty: Decimal) -> Option<Decimal> {
    let way = lk(&core.inner.net_shown).get(&deal.id).and_then(|x| x.way);
    super::sell_for::least_at(deal, qty, way.filter(|x| x.0 == qty).map(|x| x.1))
}

/// То же до дороги, для ордера этой сделки: путь домой, который из его выручки ещё не вычтен (owes), тоже должен остаться. Ошибок нет.
pub(super) fn bound(core: &Core, deal: &Deal) -> Option<Decimal> {
    let owes = lk(&core.inner.net_shown).get(&deal.id).map_or(Decimal::ZERO, |x| x.owes);
    Some(least(core, deal, super::relay_part::qty(deal))? + owes)
}

/// Тикер валюты возврата этой сделки. None — на DEX она продаёт за одну валюту. Ошибок нет.
pub(super) fn planned(deal: &Deal) -> Option<&str> {
    deal.cash.as_ref()?.dex_out.as_ref().map(|x| x.ticker.as_str())
}

/// «за USDT, не меньше 89.95 USDT после пути домой», у части — и сколько монет из скольких: три разных конца — путь посчитан, не посчитан, домой выручка сама не уедет. Возврат ничего не стоит — конца нет. Ошибок нет.
fn words(x: &SaleLeast, deal: &Deal) -> Option<String> {
    let unit = deal.cash.as_ref()?.unit.as_str();
    let cur = if x.plan { planned(deal)? } else { unit };
    let sum = x.gross - x.costs - x.way.unwrap_or_default();
    let part = if x.qty < deal.qty { format!(", {} из {} {}", hu::qty(x.qty), hu::qty(deal.qty), deal.direction.asset.ticker) } else { String::new() };
    let tail = match x.way {
        _ if x.stays => "; домой она сама не уедет, останется на DEX",
        None => "; путь домой не посчитан",
        Some(cost) if cost.is_zero() => "",
        Some(_) => " после пути домой",
    };
    Some(format!("за {cur}{part}, не меньше {}{tail}", hu::amount(sum, unit)))
}

/// За R не продать — посчитать D. None — продажа идёт за R или сделка не такая. Не продать и всё количество, а отказали ордеру части — «Продать и перегнать» считают ту же часть; другим кнопкам части
/// не продать, и её чисел они не трогают. Принимает: ядро, сделку с количеством, которое продадут, где стоит вторая кнопка. Ошибок нет.
pub(super) async fn look(core: &Core, deal: &Deal, place: Place) -> Option<Offer> {
    let mut found = Box::pin(super::sell_for::offer(core, deal)).await;
    let cap = deal.sale_for.part().filter(|_| found.is_none()).map(|qty| super::relay_part::Cap::of(deal, qty));
    let part = cap.is_some();
    if part {
        if place != Place::Return {
            return None;
        }
        found = Box::pin(super::relay_part::scoped(cap, super::sell_for::offer(core, deal))).await;
    }
    let plan = found.as_ref().and_then(|x| x.2.clone()).map(Box::new);
    if let Some((x, r)) = plan.clone().zip(planned(deal)) {
        let mut all = lk(&core.inner.net_shown);
        let now = all.entry(deal.id.clone()).or_default();
        (now.plan, now.part) = (Some((x, r.to_string())), part);
    } else if let Some(x) = lk(&core.inner.net_shown).get_mut(&deal.id) {
        x.plan = None;
    }
    let (least, why, _) = found?;
    let other = also(plan.as_deref(), deal, place);
    let tail = other.as_ref().map_or(String::new(), |t| format!("; или {t}"));
    let text = format!("{why}; продажа — {}{tail}", words(&least, deal)?);
    let only = other.map_or(String::new(), |t| format!("{why}; {t}"));
    Some(Offer { least: Box::new(least), text, plan, only })
}

/// Человек выбрал R: её предел и слова о нём; часть — как у look. Ошибки: R не котируется или домой не уедет.
pub(super) async fn look_plan(core: &Core, deal: &Deal, place: Place) -> Result<(Box<SaleLeast>, String), String> {
    let mut found = Box::pin(super::sell_for::offer_plan(core, deal)).await;
    let cap = deal.sale_for.part().filter(|_| found.is_err() && place == Place::Return).map(|qty| super::relay_part::Cap::of(deal, qty));
    if cap.is_some() {
        found = Box::pin(super::relay_part::scoped(cap, super::sell_for::offer_plan(core, deal))).await;
    }
    let least = found?;
    let text = words(&least, deal).map_or(String::new(), |t| format!("продажа — {t}"));
    Ok((Box::new(least), text))
}

/// «кнопкой «Продать за USDC» — за USDC, не меньше 89.99 USDT». None — второй кнопки нет. Ошибок нет.
fn also(plan: Option<&SaleLeast>, deal: &Deal, place: Place) -> Option<String> {
    Some(format!("кнопкой «{}» — {}", title(planned(deal)?, place), words(plan?, deal)?))
}

/// Надпись второй кнопки. Ошибок нет.
pub fn title(r: &str, place: Place) -> String {
    let tail = match place {
        Place::Here => "",
        Place::Return => " и перегнать",
        Place::Ask => " на тек. месте",
    };
    format!("Продать за {r}{tail}")
}

/// Кнопка с возвратом или без. Ошибок нет.
pub(super) fn place(ret: bool) -> Place {
    if ret { Place::Return } else { Place::Here }
}

/// Кнопка не продала, и сделка снова ждёт человека: что предложить — к её отказу и в кнопки записи. Пусто — нечего. Ошибок нет.
pub(super) async fn after(core: &Core, deal: &Deal) -> String {
    if planned(deal).is_none() {
        return String::new();
    }
    let now = lk(&core.inner.deals).get(&deal.id).is_some_and(|d| matches!(d.step, Step::Halted | Step::WaitingHuman));
    if !now || deal.qty <= Decimal::ZERO {
        return String::new();
    }
    {
        // Закрытых сделок в памяти не держат.
        let open: std::collections::HashSet<String> = lk(&core.inner.deals).values().filter(|d| d.step != Step::Closed).map(|d| d.id.clone()).collect();
        let mut all = lk(&core.inner.net_shown);
        all.retain(|id, _| open.contains(id));
        let x = all.entry(deal.id.clone()).or_default();
        (x.least, x.plan) = (None, None);
    }
    let ret = deal.sale_for.part().is_some();
    let Some(offer) = look(core, deal, place(ret)).await else { return String::new() };
    if let Some(x) = lk(&core.inner.net_shown).get_mut(&deal.id) {
        (x.part, x.least) = (offer.least.qty < deal.qty, Some(offer.least));
    }
    let both = match (&offer.plan, ret) {
        (Some(_), _) => "выберите кнопку",
        (None, false) => "нажмите «Продать сейчас» ещё раз",
        (None, true) => "нажмите «Продать и перегнать» ещё раз",
    };
    format!(". {} — {both}", offer.text)
}

/// Предел команды кнопки продажи. None — команда другая. Ошибок нет.
fn slot(a: &mut ManualAction) -> Option<&mut Option<Box<SaleLeast>>> {
    use ManualAction as A;
    match a {
        A::SellNow { net, .. } | A::SellNowReturn { net, .. } | A::SellHalted { net, .. } | A::SellHaltedReturn { net, .. } => Some(net),
        _ => None,
    }
}

/// Кнопки продажи записей — с пределом, который назвал отказ, и рядом с каждой — вторая, за R. В тексте вопроса предела нет: число там одно, из предпросмотра (sale_question). Ошибок нет.
pub(super) fn fill(core: &Core, all: &mut [ManualRecord]) {
    let shown: std::collections::HashMap<String, Shown> = lk(&core.inner.net_shown).clone();
    if shown.is_empty() {
        return;
    }
    for r in all {
        let Some(x) = shown.get(&r.deal_id) else { continue };
        let least = x.least.clone().filter(|x| x.at.0 == r.venue);
        let plan = x.plan.as_ref().filter(|(x, _)| x.at.0 == r.venue);
        r.buttons = std::mem::take(&mut r.buttons).into_iter().flat_map(|mut b| {
            if x.part && b.code != "sell_ret" {
                return std::iter::once(b).chain(None::<ManualButton>);
            }
            let other = plan.and_then(|(x, cur)| second(&b, x, cur));
            if let Some(net) = slot(&mut b.action) {
                net.clone_from(&least);
            }
            std::iter::once(b).chain(other)
        }).collect();
    }
}

/// Вторая кнопка рядом с `b`: то же, но за R. None — `b` не о продаже. Ошибок нет.
fn second(b: &ManualButton, x: &SaleLeast, cur: &str) -> Option<ManualButton> {
    let mut b = b.clone();
    *slot(&mut b.action)? = Some(Box::new(x.clone()));
    (b.code, b.title) = (format!("{}_r", b.code), title(cur, place(b.code == "sell_ret")));
    Some(b)
}

/// Оценка перед кнопкой продажи.
pub struct Question {
    /// Сама оценка; ошибка — её нет, с причиной.
    pub text: Result<String, String>,
    /// Вторая кнопка: надпись и команда.
    pub other: Option<(String, ManualAction)>,
}

impl Core {
    /// Вопрос кнопки продажи: оценка — и её предел в самой команде. Оценки нет, а предел уже назвал отказ — он остаётся, и вопрос говорит о нём. Принимает: команду. Возвращает: None — у команды
    /// оценки нет. Ошибок нет: оценка недоступна — так и сказано в ответе.
    pub async fn sale_question(&self, action: &mut ManualAction) -> Option<Question> {
        let (key, with_return) = action.sale_preview_record()?;
        let plan = slot(action).and_then(|x| x.as_ref()).is_some_and(|x| x.plan);
        let asked = Box::pin(self.sale_preview_as(&key, with_return, plan)).await;
        let deal = super::sale_price::record_deal(self, &key);
        // То же нажатие, но за R.
        let button = |action: &ManualAction, x: Option<Box<SaleLeast>>| {
            let (x, cur) = x.zip(deal.as_ref().and_then(planned))?;
            let mut a = action.clone();
            *slot(&mut a)? = Some(x);
            Some((title(cur, place(with_return)), a))
        };
        let mut other = None;
        let text = match asked {
            Ok((text, now)) => {
                let (least, plan) = now.unzip();
                other = button(action, plan.flatten());
                if let Some(net) = slot(action) {
                    *net = least;
                }
                Ok(text)
            }
            Err(e) => {
                let had = slot(action).and_then(|x| x.clone()).zip(deal.as_ref());
                let Some((x, d)) = had else { return Some(Question { text: Err(e), other }) };
                let second = lk(&self.inner.net_shown).get(&d.id).and_then(|s| s.plan.clone()).map(|(x, _)| x).filter(|_| !x.plan);
                other = button(action, second.clone());
                let tail = also(second.as_deref(), d, place(with_return)).map_or(String::new(), |t| format!("; или {t}"));
                Err(words(&x, d).map_or(e.clone(), |t| format!("{e}. Раньше показано: продажа — {t}{tail}")))
            }
        };
        Some(Question { text, other })
    }
}

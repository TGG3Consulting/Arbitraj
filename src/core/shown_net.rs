//! Файл: core/shown_net.rs
//! Что делает: решение 770, П7.3, часть 2 — «Продать», когда за валюту возврата R монету на DEX не продать (пути нет, домой R не уедет, её ордер отклонён или не исполнился), а за валюту сети D — можно.
//! Предпросмотр, запрос цены и отказ кнопки показывают D: сколько останется по худшей цене ордера, что с путём домой и почему не R. Число едет в самой команде (types/control.rs NetLeast): «Да» на
//! один вопрос продаёт не хуже цифры из него, что бы ни показал другой. Команда без числа за D не продаёт: её отказ сам его покажет и положит в кнопку записи — для следующего нажатия.
//! Это предел одной продажи, без прежних; остаток после части — не хуже той же доли. R к нажатию снова продаётся и не хуже показанного — продают за неё (sell_for.rs agreed).
//! Проба ордера дала меньше модели — следующее число считают от настоящего выхода: от котировки кнопка отказывала бы вечно.
//! Кто вызывает: sale_preview.rs, sale_price.rs (look), manual_outcome.rs (after), manual_feed.rs (fill), api/control.rs и notify/press_confirm.rs (Core::sale_question). От чего зависит: sell_for.rs
//! (offer), gateway/sell_probe.rs, engine.rs. Память — в процессе и только для записи после отказа. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualAction, ManualRecord, NetLeast};
use crate::gateway::sell_probe::SellProbe;
use crate::notify::human as hu;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что сделка помнит после отказа кнопки.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    /// Что предложили отказом: оно — в кнопках записи.
    least: Option<Box<NetLeast>>,
    /// Какую долю выхода модели дала на деле последняя проба ордера за D.
    real: Option<Decimal>,
}

/// Что предложить: предел для команды и слова о нём.
pub(super) type Offer = (Box<NetLeast>, String);

/// «продажа — за USDT, не меньше 89.95 USDT после пути домой»: три разных конца — путь посчитан, не посчитан, домой она сама не уедет. Возврат ничего не стоит — конца нет. Ошибок нет.
fn words(x: &NetLeast, unit: &str) -> String {
    let sum = x.gross - x.costs - x.way.unwrap_or_default();
    let tail = match x.way {
        _ if x.stays => "; домой она сама не уедет, останется на DEX",
        None => "; путь домой не посчитан",
        Some(cost) if cost.is_zero() => "",
        Some(_) => " после пути домой",
    };
    format!("продажа — за {unit}, не меньше {}{tail}", hu::amount(sum, unit))
}

/// За R не продать — посчитать D. None — продажа идёт за R или сделка не такая. Принимает: ядро, сделку с количеством, которое продадут. Ошибок нет.
pub(super) async fn look(core: &Core, deal: &Deal) -> Option<Offer> {
    let real = lk(&core.inner.net_shown).get(&deal.id).and_then(|x| x.real);
    let (least, why) = Box::pin(super::sell_for::offer(core, deal, real)).await?;
    let text = format!("{why}; {}", words(&least, &deal.cash.as_ref()?.unit));
    Some((Box::new(least), text))
}

/// Кнопка не продала, и сделка снова ждёт человека: что предложить — к её отказу и в кнопки записи. Принимает: причину отказа (в ней — факт пробы). Пусто — нечего. Ошибок нет.
pub(super) async fn after(core: &Core, deal: &Deal, why: &str) -> String {
    let Some(unit) = deal.cash.as_ref().filter(|c| c.dex_out.is_some()).map(|c| c.unit.as_str()) else { return String::new() };
    let now = lk(&core.inner.deals).get(&deal.id).is_some_and(|d| matches!(d.step, Step::Halted | Step::WaitingHuman));
    if !now || deal.qty <= Decimal::ZERO {
        return String::new();
    }
    let probe = SellProbe::parse(why).filter(|p| p.min_out && p.unit == unit);
    let real = probe.and_then(|p| p.real_out?.checked_div(p.model)).filter(|x| *x > Decimal::ZERO && *x < Decimal::ONE);
    {
        // Закрытых сделок в памяти не держат.
        let open: std::collections::HashSet<String> = lk(&core.inner.deals).values().filter(|d| d.step != Step::Closed).map(|d| d.id.clone()).collect();
        let mut all = lk(&core.inner.net_shown);
        all.retain(|id, _| open.contains(id));
        let x = all.entry(deal.id.clone()).or_default();
        (x.least, x.real) = (None, real.or(x.real));
    }
    let Some((least, text)) = look(core, deal).await else { return String::new() };
    if let Some(x) = lk(&core.inner.net_shown).get_mut(&deal.id) {
        x.least = Some(least);
    }
    format!(". {text} — нажмите «Продать сейчас» ещё раз")
}

/// Предел команды кнопки продажи. None — команда другая. Ошибок нет.
fn slot(a: &mut ManualAction) -> Option<&mut Option<Box<NetLeast>>> {
    use ManualAction as A;
    match a {
        A::SellNow { net, .. } | A::SellNowReturn { net, .. } | A::SellHalted { net, .. } | A::SellHaltedReturn { net, .. } => Some(net),
        _ => None,
    }
}

/// Кнопки продажи записей — с пределом, который назвал отказ. В тексте вопроса его нет: число там одно, из предпросмотра (sale_question). Ошибок нет.
pub(super) fn fill(core: &Core, all: &mut [ManualRecord]) {
    let shown = lk(&core.inner.net_shown);
    for r in all.iter_mut().filter(|_| !shown.is_empty()) {
        let Some(x) = shown.get(&r.deal_id).and_then(|x| x.least.as_ref()).filter(|x| x.at.0 == r.venue) else { continue };
        r.buttons.iter_mut().filter_map(|b| slot(&mut b.action)).for_each(|net| *net = Some(x.clone()));
    }
}

impl Core {
    /// Вопрос кнопки продажи: оценка — и её предел в самой команде. Оценки нет, а предел уже назвал отказ — он остаётся, и вопрос говорит о нём. Принимает: команду. Возвращает: None — у команды
    /// оценки нет. Ошибки: оценка недоступна, с причиной.
    pub async fn sale_question(&self, action: &mut ManualAction) -> Option<Result<String, String>> {
        let (key, with_return) = action.sale_preview_record()?;
        let asked = Box::pin(self.sale_preview_as(&key, with_return)).await;
        let net = slot(action);
        Some(match asked {
            Ok((text, now)) => {
                if let Some(net) = net {
                    *net = now;
                }
                Ok(text)
            }
            Err(e) => {
                let deal = super::sale_price::record_deal(self, &key);
                let unit = deal.as_ref().and_then(|d| d.cash.as_ref()).map(|c| c.unit.as_str());
                let had = net.and_then(|x| x.as_ref()).zip(unit).map(|(x, unit)| words(x, unit));
                Err(had.map_or(e.clone(), |t| format!("{e}. Раньше показано: {t}")))
            }
        })
    }
}

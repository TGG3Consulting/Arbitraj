//! Файл: core/shown_net.rs
//! Что делает: решение 770, П7.3, часть 2 — «Продать», когда за валюту возврата R монету на DEX не продать (пути нет, домой R не уедет, её ордер отклонён), а за валюту сети D — можно. Предпросмотр, запрос цены
//! и отказ кнопки показывают D: сколько останется по худшей цене ордера после пути домой и почему не R. Показанное число помнится; нажатие «Продать» или «Продать и перегнать» продаёт за D не хуже него
//! (sell_for.rs Limit::Shown). Числа нет (ничего не показывали, бот перезапущен) — за D не продают: отказ сам его покажет, и следующее нажатие — уже по нему.
//! Это предел одной продажи, без прежних; остаток после части — не хуже той же доли. R к нажатию снова продаётся — продают за неё, как в плане.
//! Кто вызывает: sale_preview.rs, sale_price.rs (look, seen), manual_outcome.rs (after), manual.rs, manual_halted.rs, manual_price_exec.rs (agree), manual_feed.rs (ask). От чего зависит: sell_for.rs (offer, agree),
//! engine.rs. Память — в процессе. Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualRecord, VenueId};
use crate::notify::human as hu;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Что человек видел.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    at: VenueId,
    qty: Decimal,
    /// Выручка этой продажи по худшей цене ордера и её путь домой, в валюте сети.
    before: Decimal,
    way: Decimal,
    unit: String,
    why: String,
}

impl Shown {
    /// «за USDC не продать: …; продажа — за USDT, не меньше 89.95 USDT после пути домой». Ошибок нет.
    fn words(&self) -> String {
        format!("{}; продажа — за {}, не меньше {} после пути домой", self.why, self.unit, hu::amount(self.before - self.way, &self.unit))
    }
}

/// За R не продать — посчитать D, запомнить и отдать слова для человека. None — продажа идёт за R или сделка не такая. Принимает: ядро, сделку с количеством, которое продадут. Ошибок нет.
pub async fn look(core: &Core, deal: &Deal) -> Option<String> {
    let found = Box::pin(super::sell_for::offer(core, deal)).await;
    let Some((before, way, why)) = found else {
        lk(&core.inner.net_shown).remove(&deal.id);
        return None;
    };
    let unit = deal.cash.as_ref()?.unit.clone();
    let x = Shown { at: deal.at.clone(), qty: deal.qty, before, way, unit, why };
    let text = x.words();
    // Сделки, которых человек больше не ждёт, — из памяти.
    let waits: std::collections::HashSet<String> = lk(&core.inner.deals).values().filter(|d| waits(d.step)).map(|d| d.id.clone()).collect();
    let mut all = lk(&core.inner.net_shown);
    all.retain(|id, _| waits.contains(id));
    all.insert(deal.id.clone(), x);
    Some(text)
}

fn waits(step: Step) -> bool {
    matches!(step, Step::Halted | Step::WaitingHuman)
}

/// Показывали ли D по этой сделке там, где монета сейчас. Ошибок нет.
pub fn seen(core: &Core, deal: &Deal) -> bool {
    lk(&core.inner.net_shown).get(&deal.id).is_some_and(|x| x.at == deal.at)
}

/// Кнопка нажата: прежние отказы забыты, показанное число — её предел; одно нажатие — одно число. Ошибок нет.
pub(super) fn agree(core: &Core, deal: &mut Deal) {
    deal.sale_for = Default::default();
    if let Some(x) = lk(&core.inner.net_shown).remove(&deal.id).filter(|x| x.at == deal.at) {
        super::sell_for::agree(deal, (x.before, x.way, x.qty));
    }
}

/// Кнопка не продала, и сделка снова ждёт человека: что предложить — к её отказу. Пусто — нечего. Ошибок нет.
pub(super) async fn after(core: &Core, deal: &Deal) -> String {
    let now = lk(&core.inner.deals).get(&deal.id).is_some_and(|d| waits(d.step));
    if !now || deal.qty <= Decimal::ZERO {
        return String::new();
    }
    look(core, deal).await.map_or(String::new(), |t| format!(". {t} — нажмите «Продать сейчас» ещё раз"))
}

/// Вопрос кнопок продажи — с показанным числом. Ошибок нет.
pub(super) fn ask(core: &Core, all: &mut [ManualRecord]) {
    let shown = lk(&core.inner.net_shown);
    if shown.is_empty() {
        return;
    }
    for r in all {
        let Some(x) = shown.get(&r.deal_id).filter(|x| x.at.0 == r.venue) else { continue };
        for b in r.buttons.iter_mut().filter(|b| matches!(b.code.as_str(), "sell_now" | "sell_ret")) {
            b.confirm.push_str(&format!(" {}.", x.words()));
        }
    }
}

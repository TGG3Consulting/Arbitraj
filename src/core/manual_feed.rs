//! Файл: core/manual_feed.rs
//! Что делает: записи экрана «Ручное управление» с их кнопками (решение 156): алерты застрявших монет, монеты
//! «Беру на себя», остановленные сделки, «USDT не вернулись» (решение 163, manual_usdt.rs). Кнопки, команды ядра, вопросы подтверждения и недоступность — ровно как
//! на экране (ui/src/pages/Manual.svelte рисует кнопки из этих же записей), поэтому Telegram (notify/mirror*.rs)
//! получает те же кнопки и те же команды, второй логики нет.
//! Кто вызывает: manual_return.rs (Core::manual → GET /api/manual), notify (Core::manual_records).
//! От чего зависит: core/types/manual_feed.rs, manual_rows.rs (алерты и «Беру на себя»), manual_usdt.rs, deal.rs, engine.rs,
//! settlement_convert_record.rs (остановка «конверсия круга не прошла»).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualAction as A, ManualHolding, ManualRecord, RecordKind, StuckAlert};

use crate::notify::human::{Msg, STOP, usd};

use super::deal::Deal;
use super::engine::{Core, lk};
use super::manual_rows::{alert_record_sized, btn, holding_record, sold};
use super::usdt_return_state::UsdtReturn;

/// Последняя запись хронологии сделки без «Предварительный убыток» и «В итог дня» — причина остановки.
pub(crate) fn last_note(d: &Deal) -> String {
    d.timeline
        .iter()
        .rev()
        .map(|(_, x)| x)
        .find(|x| !x.starts_with("Предварительный убыток") && !x.starts_with("В итог дня"))
        .cloned()
        .unwrap_or_default()
}

/// Запись остановленной сделки: «Продать сейчас», «Продать и перегнать», «Продано вручную»; недоступность —
/// как на экране: монет нет — обе продажи недоступны. Решение 235: монеты на площадке покупки — «Продать и перегнать»
/// доступна (лучшая площадка может быть другой; продано здесь — перегон USDT не нужен).
/// unit — монета площадки, где монеты сделки (quote_unit::of), для вопроса «Продано вручную».
pub fn halted_record(d: &Deal, unit: &str) -> ManualRecord {
    // Решение владельца 30.11.2026 (T-SETTLE-IOC): конверсия круга не прошла — своя запись с тремя кнопками, без продаж
    // монеты (settlement_convert_record.rs).
    if let Some(miss) = super::settlement_convert_miss::marked(d) {
        return super::settlement_convert_record::record(d, &miss, last_note(d));
    }
    let (t, v, buy) = (&d.direction.asset.ticker, &d.at.0, &d.direction.buy_on.0);
    // Решение 413 (шестое ревью, Б-1, С-2): остаток «не присвоено» — отдельной строкой; с ним «Продать сейчас» доступна
    // (решит его по факту), «Продано вручную» — за количество с остатком (остаток к человеку).
    let rest = super::credit_fact::rest(d).unwrap_or_default();
    let empty = (d.qty <= Decimal::ZERO && rest <= Decimal::ZERO)
        .then(|| "монет в сделке нет — закройте её «Продано вручную»".to_string());
    let full = last_note(d);
    // Решение 236: выручка продаж бота — видна в записи (ввод «Продано вручную» к ней прибавляется).
    let mut text =
        Msg::new(STOP, "Сделка остановлена — ждёт разбора").card(super::deal_card::card(d));
    // Решение 514: цифры проблемной карточки — общий источник (manual_rows.rs problem_figures); котировки продажи у
    // остановленной сделки в записи нет — «не известна».
    text = super::manual_rows::problem_figures(text, d.invested, d.provisional_usd, None);
    if d.proceeds > Decimal::ZERO {
        text = text.kv("Выручка бота", usd(d.proceeds));
    }
    if rest > Decimal::ZERO {
        text = text.kv(
            "Не присвоено",
            format!(
                "{rest} {t} — не подтверждено фактом; решится в тихий момент счёта или кнопкой"
            ),
        );
    }
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::Halted, &d.id),
        kind: RecordKind::Halted,
        object_id: d.id.clone(),
        deal_id: d.id.clone(),
        venue: v.clone(),
        text: text.reason(&full).id(&d.id).render(),
        reason: crate::notify::reason::short(&full),
        reason_full: full.clone(),
        holders: Vec::new(),
        buttons: vec![
            btn(
                "sell_now",
                "Продать сейчас",
                A::SellHalted {
                    deal_id: d.id.clone(),
                },
                format!(
                    "Продать {t} сделки {} на {v} по рынку сейчас? Количество — по реальному балансу, порог убытка не проверяется.",
                    d.id
                ),
                empty.clone(),
                false,
            ),
            btn(
                "sell_ret",
                "Продать и перегнать",
                A::SellHaltedReturn {
                    deal_id: d.id.clone(),
                },
                format!(
                    "Найти площадку, где {t} сделки {} даст больше всего USDT после всех затрат перевода (или продать здесь, на {v}), перегнать туда, продать по рынку и вернуть выручку на {buy}? Порог убытка не проверяется.",
                    d.id
                ),
                empty,
                false,
            ),
            sold(&d.id, t, d.qty + rest, d.proceeds, unit),
        ],
    }
}

impl Core {
    /// Все записи экрана «Ручное управление» с кнопками: алерты, «Беру на себя», остановленные сделки, «USDT не
    /// вернулись» — в порядке
    /// таблиц экрана; внутри вида — по времени (старые сверху), остановленные — как Core::halted. Ошибок нет.
    pub fn manual_records(&self) -> Vec<ManualRecord> {
        // Решение 514: сделка алерта — из той же записи (alerts хранит (алерт, сделка)); в inner.deals застрявшей сделки
        // может не быть — тогда «Вложено» и «В итоге дня» пропали бы (живой случай 08.12, Poloniex, «Попыток: 3»).
        let alert_deal: std::collections::HashMap<String, (Decimal, Option<Decimal>)> =
            lk(&self.inner.alerts)
                .values()
                .map(|(a, d)| (a.id.clone(), (d.invested, d.provisional_usd)))
                .collect();
        let mut alerts: Vec<StuckAlert> = lk(&self.inner.alerts)
            .values()
            .filter(|(a, _)| a.visible())
            .map(|(a, _)| a.clone())
            .collect();
        alerts.sort_by_key(|a| a.at);
        let mut holdings: Vec<ManualHolding> = lk(&self.inner.holdings)
            .values()
            .map(|(h, _)| h.clone())
            .collect();
        holdings.sort_by_key(|h| h.taken_at);
        // Решение 236: выручка продаж бота в сделке записи — в вопрос «Продано вручную».
        let bot = |id: &str| {
            lk(&self.inner.deals)
                .get(id)
                .map_or(Decimal::ZERO, |d| d.proceeds)
        };
        // Аудит Base/Ethereum: выручка человека — в монете площадки, где монеты (quote_unit.rs).
        let unit = |v: &crate::core::types::VenueId| super::quote_unit::of(self, v);
        let mut v: Vec<ManualRecord> = alerts
            .iter()
            .map(|a| {
                // Решение 514: «Вложено», «В итоге дня», «Прибыль/убыток сейчас» — из сделки алерта.
                let inv = lk(&self.inner.deals)
                    .get(&a.deal_id)
                    .map(|d| (d.invested, d.provisional_usd))
                    .or_else(|| alert_deal.get(&a.id).copied());
                alert_record_sized(a, bot(&a.deal_id), &unit(&a.venue), inv)
            })
            .collect();
        v.extend(
            holdings
                .iter()
                .map(|h| holding_record(h, bot(&h.deal_id), &unit(&h.venue))),
        );
        v.extend(self.halted().iter().map(|d| halted_record(d, &unit(&d.at))));
        // Решение 163: «USDT не вернулись» — после остановленных (порядок таблиц экрана).
        // Решение 227: запись на каждую часть возврата «не вернулись».
        v.extend(
            self.usdt_not_returned()
                .iter()
                .flat_map(|d| super::manual_usdt::usdt_records(self, d)),
        );
        // Решение 518: деньги сделки с неизвестным итогом внутреннего перевода или вывода (книга денег сделки).
        v.extend(super::fund_book_rows::records());
        v
    }

    /// Закрытые сделки, чьи USDT не вернулись (таблица «USDT не вернулись — ждут перегона»), старые сверху. Решение 227:
    /// сделка попадает, если хотя бы одна часть возврата «не вернулись». Ошибок нет.
    pub fn usdt_not_returned(&self) -> Vec<Deal> {
        let mut v: Vec<Deal> = lk(&self.inner.deals)
            .values()
            .filter(|d| {
                super::usdt_return_parts::all(d)
                    .iter()
                    .any(|p| matches!(p, UsdtReturn::NotReturned { .. }))
            })
            .cloned()
            .collect();
        v.sort_by_key(|d| d.updated_at);
        v
    }
}

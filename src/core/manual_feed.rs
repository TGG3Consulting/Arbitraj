//! Файл: core/manual_feed.rs
//! Что делает: записи экрана «Ручное управление» с их кнопками (решение 156): алерты застрявших монет, монеты
//! «Беру на себя», остановленные сделки, «USDT не вернулись» (решение 163, manual_cash.rs). Кнопки, команды ядра, вопросы подтверждения и недоступность — ровно как
//! на экране (ui/src/pages/Manual.svelte рисует кнопки из этих же записей), поэтому Telegram (notify/mirror*.rs)
//! получает те же кнопки и те же команды, второй логики нет.
//! Кто вызывает: manual_return.rs (Core::manual → GET /api/manual), notify (Core::manual_records).
//! От чего зависит: core/types/manual_feed.rs, manual_rows.rs (алерты и «Беру на себя»), manual_cash.rs, deal.rs, engine.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{ManualAction as A, ManualHolding, ManualRecord, RecordKind, StuckAlert};

use crate::notify::human::{Msg, STOP, usd};

use super::deal::Deal;
use super::engine::{Core, lk};
use super::manual_own::sold_text::Ask;
use super::manual_rows::{alert_record_sized, btn, holding_record_ask};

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
    let q = super::manual_own::claim::coins(d);
    halted_record_ask(d, &Ask::plain(&d.id, &d.direction.asset.ticker, q, &d.at, d.proceeds, unit))
}

/// Как halted_record; решение 587 — вопрос «Продано вручную» с числами ядра (manual_own/sold_text.rs). Ошибок нет.
pub fn halted_record_ask(d: &Deal, ask: &Ask) -> ManualRecord {
    let (t, v, buy) = (&d.direction.asset.ticker, &d.at.0, &d.direction.buy_on.0);
    // Решение 413 (шестое ревью, Б-1, С-2): остаток «не присвоено» — отдельной строкой; с ним «Продать сейчас» доступна
    // (решит его по факту), «Продано вручную» — за количество с остатком (остаток к человеку).
    let rest = super::credit_fact::rest(d).unwrap_or_default();
    // Решение 770 (критик П8.1, О1): продано, а K валюты нет — выручка уже записана, ждёт перевода в валюту сети.
    let wait = super::proceeds_wait::sums(d);
    let empty = (d.qty <= Decimal::ZERO && rest <= Decimal::ZERO)
        .then(|| match &wait {
            Some(_) => match &ask.advice {
                Some(a) => format!("монеты проданы, но K сам не придёт: {a} — тогда сделка закроется сама"),
                None => "монеты проданы — сделка закроется сама, когда появится K".to_string(),
            },
            None => "монет в сделке нет — закройте её «Продано вручную»".to_string(),
        })
        .or_else(|| super::manual_own::stop_book::blocked(&d.id));
    let full = last_note(d);
    // Решение 236: выручка продаж бота — видна в записи (ввод «Продано вручную» к ней прибавляется).
    let mut text =
        Msg::new(STOP, "Сделка остановлена — ждёт разбора").card(super::deal_card::card(d));
    // Решение 514: цифры проблемной карточки — общий источник (manual_rows.rs problem_figures); котировки продажи у
    // остановленной сделки в записи нет — «не известна».
    text = super::manual_rows::problem_figures(text, d.invested, d.provisional_usd, None);
    if d.proceeds > Decimal::ZERO {
        // Решение 770: учёт — в валюте сети.
        text = text.kv("Выручка бота", d.cash.as_ref().map_or_else(|| usd(d.proceeds), |c| crate::notify::human::amount(d.proceeds, &c.unit)));
    }
    if let Some(sums) = &wait {
        text = text.kv("Выручка записана, ждём K", sums);
    }
    // Критик правок П8.1, Н2, и П5.2, М2: список валют убран, K взять неоткуда — без человека итога не будет.
    if let Some(a) = &ask.advice {
        text = text.kv("K сам не придёт", a);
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
        buttons: [vec![
            btn(
                "sell_now",
                "Продать сейчас",
                A::SellHalted {
                    deal_id: d.id.clone(),
                    net: None,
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
                    net: None,
                },
                format!(
                    "Найти площадку, где {t} сделки {} даст больше всего USDT после всех затрат перевода (или продать здесь, на {v}), перегнать туда, продать по рынку и вернуть выручку на {buy}? Порог убытка не проверяется.",
                    d.id
                ),
                empty,
                false,
            ),
        ], ask.buttons()].concat(),
    }
}

impl Core {
    /// Все записи экрана «Ручное управление» с кнопками: алерты, «Беру на себя», остановленные сделки, «USDT не
    /// вернулись» — в порядке
    /// таблиц экрана; внутри вида — по времени (старые сверху), остановленные — как Core::halted. Ошибок нет.
    pub fn manual_records(&self) -> Vec<ManualRecord> {
        // Решение 514: сделка алерта — из той же записи (alerts хранит (алерт, сделка)); в inner.deals застрявшей сделки
        // может не быть — тогда «Вложено» и «В итоге дня» пропали бы (живой случай 08.12, Poloniex, «Попыток: 3»).
        let mut alerts: Vec<(StuckAlert, Deal)> =
            lk(&self.inner.alerts).values().filter(|(a, _)| a.visible()).cloned().collect();
        alerts.sort_by_key(|(a, _)| a.at);
        let mut holdings: Vec<(ManualHolding, Deal)> = lk(&self.inner.holdings).values().cloned().collect();
        holdings.sort_by_key(|(h, _)| h.taken_at);
        // Решения 236, 587: сделка записи — из учёта (её нет — копия записи): что продал бот, остаток, куда уйдут деньги.
        let live = |d: Deal| lk(&self.inner.deals).get(&d.id).cloned().unwrap_or(d);
        let mut v: Vec<ManualRecord> = alerts
            .into_iter()
            .map(|(a, d)| {
                // Решение 514: «Вложено», «В итоге дня», «Прибыль/убыток сейчас» — из сделки алерта.
                let d = live(d);
                alert_record_sized(&a, &Ask::of(self, &d), Some((d.invested, d.provisional_usd)))
            })
            .collect();
        v.extend(holdings.into_iter().map(|(h, d)| holding_record_ask(&h, &Ask::of(self, &live(d)))));
        v.extend(self.halted().iter().map(|d| halted_record_ask(d, &Ask::of(self, d))));
        // Решение 163: «USDT не вернулись» — после остановленных (порядок таблиц экрана).
        // Решение 227: запись на каждую часть возврата «не вернулись».
        v.extend(
            self.usdt_not_returned()
                .iter()
                .flat_map(|d| super::manual_cash::usdt_records(self, d)),
        );
        // Решение 770: обмен выручки, чей исход бот не узнал.
        v.extend(super::cash_swap::records(self));
        // Решение 577: деньги сделки с неизвестным итогом внутреннего перевода или вывода (книга денег сделки).
        v.extend(super::fund_book_rows::records());
        // Решение 611: переводы USDT вне сделки с неизвестным исходом.
        v.extend(super::cash_transfer::row::records(self));
        // Решение 621: переводы сделок дольше нормы — «Прекратить ожидание».
        v.extend(super::manual_own::stop_row::records());
        // Решение 588: частичные покупки, ждущие разбора другой сделки.
        v.extend(super::manual_own::partial_row::records(self));
        // Решение 770: за валюту возврата не продать — предел, который назвал отказ, едет в команде кнопки.
        super::shown_net::fill(self, &mut v);
        v
    }

    /// Закрытые сделки, чьи USDT не вернулись (таблица «USDT не вернулись — ждут перегона»), старые сверху. Решение 227:
    /// сделка попадает, если хотя бы одна часть возврата «не вернулись». Ошибок нет.
    pub fn usdt_not_returned(&self) -> Vec<Deal> {
        let mut v: Vec<Deal> = lk(&self.inner.deals)
            .values()
            .filter(|d| {
                super::cash_return_parts::all(d)
                    .iter()
                    .any(|p| p.human().is_some())
            })
            .cloned()
            .collect();
        v.sort_by_key(|d| d.updated_at);
        v
    }
}

//! Денежный снимок проблемной записи. Единицы и знак берутся из учёта сделки, форматирование — только для вывода.
use crate::core::cash_return_state::{self as st, UsdtReturn};
use crate::core::deal::Deal;
use crate::core::types::StuckAlert;
use crate::notify::human;
use crate::settings::{read::At, store::Store};
use rust_decimal::Decimal;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Incident {
    pub key: String,
    pub deal: String,
    pub order: Decimal,
    pub loss_usdt: Option<Decimal>,
    pub loss_pct: Option<Decimal>,
    pub text: String,
    /// Решение 514: предварительный итог дня сделки (Deal::provisional_usd) — строка «В итоге дня» дежурному.
    #[serde(default)]
    pub day: Option<Decimal>,
    /// Решение 497 (spec-T Д, Р13.8): копия нового алерта «Неудачных» (routes.rs DUTY_COPY) — тот же текст без кнопок;
    /// пороги не применяются, нужен только непустой telegram.duty_chat_ids.
    #[serde(default)]
    pub relay: bool,
    /// Решение 751: убыток — худший случай: биржа показала не весь стакан, невидимое посчитано нулём.
    #[serde(default)]
    pub worst: bool,
}

fn percent(amount: Decimal, invested: Decimal) -> Option<Decimal> {
    amount
        .checked_div(invested)?
        .checked_mul(Decimal::ONE_HUNDRED)
}

impl Incident {
    fn new(d: &Deal, key: String, title: &str, why: &str, loss: Option<Decimal>) -> Self {
        let text = human::Msg::new(human::STOP, title)
            .card(crate::core::deal_card::card(d))
            .reason(why)
            .id(&d.id)
            .render();
        Self {
            key,
            deal: d.id.clone(),
            order: d.invested,
            loss_usdt: loss,
            loss_pct: loss.and_then(|v| percent(v, d.invested)),
            text,
            day: d.provisional_usd,
            relay: false,
            worst: false,
        }
    }

    /// Решение 497 (spec-T Д): копия алерта «Неудачных» дежурному. Принимает: ключ, текст. Ошибок нет.
    pub fn relay(key: String, text: String) -> Self {
        Self {
            key,
            deal: String::new(),
            order: Decimal::ZERO,
            loss_usdt: None,
            loss_pct: None,
            text,
            day: None,
            relay: true,
            worst: false,
        }
    }

    pub fn alert(a: &StuckAlert, d: &Deal) -> Self {
        let mut i = Self::new(
            d,
            format!("a.{}", a.id),
            "Дежурному: застрявшая монета",
            a.reason.as_deref().unwrap_or("Ждёт решения"),
            a.loss_usdt,
        );
        // Решение 751: процента у записи нет, а сумма есть — биржа показала не весь стакан, сумма — худший случай (невидимое = 0):
        // порог дежурного проверяется по ней, в тексте — «не хуже».
        i.worst = a.loss_pct.is_none() && a.loss_usdt.is_some();
        i.loss_pct = a.loss_pct.or(i.loss_pct.filter(|_| i.worst));
        i
    }

    pub fn halted(d: &Deal) -> Self {
        let loss = d.duty_halted_pnl_usdt.map(|pnl| -pnl);
        let prefix = crate::core::deal_book::end_prefix(crate::core::deal::Step::Halted);
        let stop = d.timeline.iter().rev().find(|(_, text)| {
            text.starts_with(&prefix) || text.starts_with(crate::core::ledger_load::INTERRUPTED)
        });
        let transition = stop.map_or(&d.started_at, |(at, _)| at);
        let why = stop
            .map(|(_, text)| text.clone())
            .unwrap_or_else(|| crate::core::manual_feed::last_note(d));
        Self::new(
            d,
            format!("d.{}@{transition}", d.id),
            "Дежурному: сделка остановлена",
            &why,
            loss,
        )
    }

    /// Часть возврата ждёт человека (UsdtReturn::human); закончена или справится бот — пустая причина. Ошибок нет.
    pub fn usdt(d: &Deal, part: &UsdtReturn) -> Self {
        let own = part.human();
        let (at, why, amount) = own.map_or((part.venue(), "", part.amount()), |x| (x.at, x.why, x.amount));
        let key = crate::core::cash_return_parts::key(d, part.spot());
        // Аудит USDT/USDC (29.11.2026): монета выручки части (USDC у base_dex), как в записи хронологии. Решение 770: названа в части — она.
        let named = own.and_then(|x| x.cur).map(str::to_string);
        let unit = named.unwrap_or_else(|| crate::core::proceeds_ledger::unit_of(d, at));
        let reason = format!(
            "{} на {}. {why}",
            human::amount(amount, &unit),
            human::venue(&at.0)
        );
        let maybe = st::doubt::maybe_sent(part);
        let marker = st::not_returned_text(&d.id, amount, at, st::Why { text: why, maybe }, &unit);
        let transition = d
            .timeline
            .iter()
            .rev()
            .find(|(_, note)| note == &marker)
            .map(|(time, _)| time)
            .unwrap_or(&d.started_at);
        Self::new(
            d,
            format!("u.{key}@{transition}"),
            "Дежурному: выручка не вернулась",
            &reason,
            own.and_then(|x| x.result).map(|pnl| -pnl),
        )
    }

    pub fn message(&self) -> String {
        if self.relay {
            return self.text.clone();
        }
        // Решение 514: «Вложено» и «В итоге дня» — те же слова, что в карточках «Ручного управления» (по ним
        // срабатывает внешний бот звонков трейдеров); «Размер ордера» заменён «Вложено» — одна строка.
        let day = self
            .day
            .map(human::signed_usd)
            .unwrap_or_else(|| "—".into());
        let mut text = format!(
            "{}\nВложено: {}\nВ итоге дня: {day}",
            self.text,
            human::usd(self.order)
        );
        let loss = self.loss_usdt.or_else(|| {
            self.loss_pct?
                .checked_div(Decimal::ONE_HUNDRED)?
                .checked_mul(self.order)
        });
        if let Some(loss) = loss {
            let head = if self.worst { "весь стакан не виден, не хуже " } else { "" };
            text.push_str(&format!(
                "\nИтог на момент проблемы: {head}{}",
                human::signed_usd(-loss)
            ));
            if let Some(pct) = self.loss_pct {
                text.push_str(&format!(" ({:+}%)", (-pct).round_dp(4)));
            }
        } else {
            text.push_str("\nИтог на момент проблемы: неизвестен");
        }
        text
    }
}

#[derive(Default)]
pub(super) struct Thresholds {
    pub pct: Option<Decimal>,
    pub usd: Option<Decimal>,
    pub order: Option<Decimal>,
}

impl Thresholds {
    pub fn read(settings: &Store) -> Self {
        let get = |k| {
            settings
                .decimal(k, At::default())
                .ok()
                .filter(|v| *v >= Decimal::ZERO)
        };
        Self {
            pct: get("telegram.duty_loss_pct"),
            usd: get("telegram.duty_loss_usdt"),
            order: get("telegram.duty_order_size_usdt"),
        }
    }

    pub fn configured(&self, settings: &Store) -> bool {
        (self.pct.is_some() || self.usd.is_some() || self.order.is_some())
            && settings
                .list("telegram.duty_chat_ids", At::default())
                .is_ok_and(|c| !c.is_empty())
    }

    pub fn qualifies(&self, i: &Incident) -> bool {
        if self.order.is_some_and(|minimum| i.order >= minimum) {
            return true;
        }
        let exceeds = |loss: Option<Decimal>, limit: Option<Decimal>| {
            loss.zip(limit)
                .is_some_and(|(v, t)| v > Decimal::ZERO && v >= t)
        };
        if exceeds(i.loss_pct, self.pct) {
            return true;
        }
        match i.loss_usdt {
            Some(usd) => exceeds(Some(usd), self.usd),
            // Ранее хранился только точный процент deal.loss_pct_if. Для границы 1 USDT из 3 сравниваем
            // два процента в исходной арифметике; умножение округлённой трети обратно даёт число ниже 1.
            None => exceeds(
                i.loss_pct,
                self.usd.and_then(|limit| percent(limit, i.order)),
            ),
        }
    }
}

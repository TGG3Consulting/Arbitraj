//! Файл: core/manual_own/sold_text.rs
//! Что делает: решение 587 (п. 7) — тексты «Продано вручную»: кнопка с вопросом и подтверждением (экран и Telegram берут
//! одну запись), строка хронологии, ответ кнопке. Числа считают те же функции,
//! что и сам перегон (cash_return_parts.rs amount_at, cash_return_deal.rs wanted и return_block), — текст и перевод не
//! расходятся (их считает sold_back.rs). Решение 236 (живой случай 20261108142947740PIT): человек вводит только свою выручку — вопрос называет,
//! сколько продал бот и какой остаток у человека.
//! Кто вызывает: manual_rows.rs, manual_feed.rs (кнопка), manual_halted.rs (хронология, ответ).
//! От чего зависит: sold_back.rs, claim.rs (coins), proceeds_wait.rs (sums), quote_unit.rs, net_cash.rs, notify/human.rs, types.
//! Настройки: нет (через sold_back.rs).

use rust_decimal::Decimal;

use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::{ManualAction, ManualButton, VenueId};
use crate::notify::human as hu;

use super::sold_back::{Back, own_words, plan, states, sums};

/// Данные вопроса «Продано вручную» по одной записи экрана.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    deal_id: String,
    ticker: String,
    /// Остаток монет у человека (с «не присвоено»).
    qty: Decimal,
    /// Площадка, где монеты, и валюта ввода.
    at: VenueId,
    unit: String,
    /// Решение 770: валюта ввода — в команду (None — у сделки она одна); в ней ли спрашивает первая кнопка.
    cur: Option<String>,
    first: bool,
    /// Валюта сети: в ней учёт — выручка бота, вложенное, итог. У сделки в одной валюте — та же, что ввод.
    net: String,
    /// Тот же вопрос о прочих валютах, в которых человек мог продать.
    also: Vec<Ask>,
    /// Сколько монет и на сколько продал бот.
    bot: (Decimal, Decimal),
    back: Option<Back>,
    /// Исход продажи бота не выяснен (None — выяснен): может ли бот спросить ещё раз и площадка той продажи.
    unsure: Option<(Again, String)>,
    /// Решение 621: перевода не дождались — `at` это получатель, деньги бот сам не везёт.
    late: bool,
    /// Решение 770: продано, а K валюты нет — записанная выручка (proceeds_wait.rs sums).
    waits: Option<String>,
    /// K сам не придёт: что сделать (proceeds_wait.rs advice).
    pub(in crate::core) advice: Option<String>,
}

/// Спросит ли бот площадку перед закрытием (late_ask.rs).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Again {
    Asks,
    /// Сроки risk.outcome_* не заданы.
    NoTerms,
    /// Искать нечем: у площадки нет поиска ордера по своему ID (htx, kraken, coinex, poloniex, phemex, binance, kyberswap)
    /// или запись о нём не сохранена (подпись — late_sale.rs).
    NoSearch,
    /// Монеты уже на другой площадке: ответ о той продаже — не про этот остаток.
    Moved,
}

impl Ask {
    /// Вопрос без сделки в учёте (только сама запись): куда уйдут деньги, не сказано. Принимает: id сделки, тикер,
    /// количество, площадку, выручку бота, монету площадки. Ошибок нет.
    pub fn plain(id: &str, ticker: &str, qty: Decimal, at: &VenueId, bot: Decimal, unit: &str) -> Self {
        let bot = (Decimal::ZERO, bot);
        let (deal_id, ticker, unit): (String, String, String) = (id.into(), ticker.into(), unit.into());
        Self { deal_id, ticker, qty, at: at.clone(), net: unit.clone(), unit, cur: None, first: true, also: vec![], bot, back: None, unsure: None, late: false, waits: None, advice: None }
    }

    /// Вопрос по сделке: числа — те же функции, что у перегона. Перевода не дождались (решение 621) — площадка вопроса та же, куда
    /// sold.rs запишет деньги: получатель. Принимает: ядро, сделку. Ошибок нет.
    pub fn of(core: &Core, d: &Deal) -> Self {
        Self::of_cur(core, d, None)
    }

    /// То же о выручке в валюте `cur` (None — в той, за которую сделка продаёт сама). Ошибок нет.
    pub fn of_cur(core: &Core, d: &Deal, cur: Option<String>) -> Self {
        let late = super::stop_book::place_of(d);
        let there = late.map(|at| Deal { at, ..d.clone() });
        let x = there.as_ref().unwrap_or(d);
        let first = super::human_sale::asked(x, &x.at);
        let make = |cur: Option<String>| {
            let mut a = Self::here(core, x, cur);
            (a.late, a.first) = (there.is_some(), a.cur == first);
            a
        };
        let mut a = make(cur.or_else(|| first.clone()));
        // Выручка ждёт K — вводить нечего ни в какой валюте.
        if a.waits.is_none() {
            a.also = super::human_sale::others(core, x, &x.at).into_iter().map(|c| make(Some(c))).filter(|b| b.cur != a.cur).collect();
        }
        a
    }

    fn here(core: &Core, d: &Deal, cur: Option<String>) -> Self {
        let qty = super::claim::coins(d);
        let unit = cur.clone().unwrap_or_else(|| crate::core::quote_unit::of(core, &d.at));
        let mut a = Self::plain(&d.id, &d.direction.asset.ticker, qty, &d.at, d.proceeds, &unit);
        a.cur = cur;
        if let Some(c) = &d.cash {
            a.net = c.unit.clone();
        }
        a.bot.0 = d.sells.iter().map(|r| r.filled_qty).sum();
        a.back = Some(plan(core, d, qty, &unit));
        a.waits = crate::core::proceeds_wait::sums(d);
        a.advice = crate::core::proceeds_wait::advice(core, d);
        a.unsure = d.sale_unsure.then(|| {
            let q = d.unsure_ask.as_ref();
            let sold = q.map_or(&d.at, |q| &q.req.venue);
            let again = match crate::core::outcome_resolve::cfg(core, sold) {
                _ if q.is_none() => Again::NoSearch,
                _ if *sold != d.at => Again::Moved,
                Some(_) => Again::Asks,
                None => Again::NoTerms,
            };
            (again, hu::venue(&sold.0))
        });
        a
    }

    /// Все кнопки «Продано вручную»: по одной на валюту, в которой человек мог продать; валюта одна — одна. Ошибок нет.
    pub fn buttons(&self) -> Vec<ManualButton> {
        std::iter::once(self).chain(&self.also).map(Ask::button).collect()
    }

    /// Кнопка «Продано вручную»: вопрос с вводом и подтверждение (метка `{usdt}` ровно одна). Ошибок нет.
    pub fn button(&self) -> ManualButton {
        let (id, t, q, v, u) = (&self.deal_id, &self.ticker, self.qty.normalize(), &hu::venue(&self.at.0), &self.unit);
        let bot = if self.bot.1 > Decimal::ZERO {
            format!("{} — уже в учёте", self.bot_words())
        } else {
            "Бот монет этой сделки не продавал".to_string()
        };
        let moved = format!("\nПродали на другой площадке — сначала переведите деньги на {v}");
        let tail = match &self.back {
            Some(Back::Goes { .. }) if self.late => {
                format!("{moved}: «Перегнать» возьмёт введённую сумму с {v}.\nСам бот ваш ввод не повезёт — после закрытия нажмите «Перегнать».")
            }
            Some(Back::Stays(text)) if self.late => format!("{moved}.\n{text}."),
            Some(Back::Goes { to, own, share, swap }) => {
                let own = own_words(own);
                let max = hu::amount(*share, &self.net);
                let what = swap.as_ref().map_or_else(|| format!("вернёт на {to}"), |cur| format!("обменяет на {cur} и оставит на {to}"));
                format!("\nПродали не на {v} — сначала переведите деньги на {v}.\nДальше бот сам {what}: {own}ваш ввод. Если проверить ввод по рынку нельзя и он больше {max} (вложено в остаток) — перевод по кнопке «Перегнать».")
            }
            Some(Back::Stays(text)) => format!("\n{text}."),
            None => String::new(),
        };
        let done = match &self.back {
            Some(Back::Goes { .. }) if self.late => format!(" Деньги должны быть на {v}: дальше — кнопка «Перегнать»."),
            Some(Back::Goes { to, swap: Some(cur), .. }) => format!(" Бот обменяет эту сумму на {cur} на {to}."),
            Some(Back::Goes { to, own, .. }) if !own.is_empty() => {
                format!(" Бот вернёт на {to} эту сумму и {} своей выручки.", sums(own))
            }
            Some(Back::Goes { to, .. }) => format!(" Бот вернёт на {to} эту сумму."),
            Some(Back::Stays(text)) => format!(" {text}."),
            None => String::new(),
        };
        let (unsure, warn) = match &self.unsure {
            Some((again, s)) => {
                let words = self.unsure_words().map(|w| w.1).unwrap_or_default();
                let again = match again {
                    Again::Asks => format!(" Перед закрытием бот ещё раз спросит {v}."),
                    Again::NoTerms => format!(" Сроки выяснения (risk.outcome_poll_s, risk.outcome_max_s) не заданы — сам бот этого уже не узнает, проверьте на {v}."),
                    Again::NoSearch => format!(" Найти этот ордер на {v} бот не может (у {v} нет поиска ордера по своему ID, или запись о нём не сохранилась) — сам он этого уже не узнает, проверьте на {v}."),
                    Again::Moved => format!(" Та продажа была на {s}, а монеты уже на {v} — спрашивать {s} бот не будет, проверьте на {s} сами."),
                };
                (format!(" {words}.{again}"), format!(" {words}."))
            }
            None => Default::default(),
        };
        let input = match &self.waits {
            Some(sums) => {
                let how = self.advice.as_ref().map(|a| format!(" Сам K не придёт: {a}.")).unwrap_or_default();
                format!("Сделка {id}. Бот продал все монеты, выручка {sums} уже записана. Ждём K валюты — сделка закроется сама, когда он появится.{how}\nВводить нечего: принимается только 0.")
            }
            None => format!(
                "Сделка {id}. {bot}.{unsure} Остаток {q} {t} на {v} — вам.\nВведите, сколько {u} вы получили на {v} только за эти {q} {t} (0 — ничего). Выручку бота не вводите.{tail}"
            ),
        };
        ManualButton {
            code: if self.first { "sold_man".into() } else { format!("sold_man.{u}") },
            title: if self.also.is_empty() && self.first { "Продано вручную".into() } else { format!("Продано вручную за {u}") },
            action: ManualAction::SoldManually { deal_id: id.clone(), usdt: String::new(), at: Some(self.at.clone()), cur: self.cur.clone() },
            confirm: format!("Закрыть сделку {id}? Вы продали {q} {t} на {v} за {{usdt}} {u}.{warn}{done}"),
            input: Some(input),
            disabled: None,
            quiet: true,
            second: None,
        }
    }

    /// Невыясненная продажа: (площадка, «Исход продажи бота на V ещё не выяснен, в ваш итог не входит»). Ошибок нет.
    fn unsure_words(&self) -> Option<(&str, String)> {
        let at = self.unsure.as_ref()?.1.as_str();
        Some((at, format!("Исход продажи бота на {at} ещё не выяснен, в ваш итог не входит")))
    }

    /// «Бот продал N CAKE на X USDT» (количество неизвестно — без него). Ошибок нет.
    fn bot_words(&self) -> String {
        let (n, x) = (self.bot.0, hu::amount(self.bot.1, &self.net));
        if n > Decimal::ZERO {
            format!("Бот продал {} {} на {x}", hu::qty(n), self.ticker)
        } else {
            format!("Бот уже продал часть монет на {x}")
        }
    }

    /// Строка хронологии закрытия. Принимает: кто, ввод, вся выручка сделки, подтверждён ли ввод, вложено в остаток.
    pub fn note(&self, who: &str, got: Decimal, total: Decimal, hold: bool, share: Decimal) -> String {
        let (n, x, u, net) = (self.bot.0, self.bot.1, &self.unit, &self.net);
        let sure = if hold { "ввод подтверждён" } else { "ввод не подтверждён" };
        let unsure = self.unsure_words().map(|(_, w)| format!(". {w}")).unwrap_or_default();
        format!(
            "Продано вручную ({who}): бот {n} {t} на {x} {net}; остаток {} {t} — человек на {} за {got} {u} (ввод); всего {total} {net}; {sure}, вложено в остаток {} {net}; газ и комиссия ручной продажи в итог не входят{unsure}",
            self.qty.normalize(),
            hu::venue(&self.at.0),
            share.round_dp(4),
            t = self.ticker
        )
    }

    /// Ответ кнопке: числа сделки и что на деле с возвратом (части — из учёта). Принимает: ядро, закрытую сделку, ввод.
    pub fn answer(&self, core: &Core, d: &Deal, got: Decimal) -> String {
        let (u, unit) = (&self.unit, crate::core::net_cash::label_deal(core, d, &d.direction.buy_on));
        let parts = lk(&core.inner.deals).get(&d.id).map(|x| states(x, u)).unwrap_or_default();
        let money = match (parts.is_empty(), &self.back) {
            (false, _) => parts,
            (true, Some(Back::Stays(text))) => text.clone(),
            (true, _) => "возвращать нечего".into(),
        };
        // Решение 770: итог — в валюте сети; ввод в другой валюте — и в ней тоже.
        let net = &self.net;
        let worth = crate::core::deal_cash::value_in(d, &self.at, self.cur.as_deref(), got).ok().filter(|_| u != net);
        let worth = worth.map(|x| format!(" (по K сделки — {} {net})", x.round_dp(4).normalize())).unwrap_or_default();
        let unsure = self.unsure_words();
        let unsure = unsure.map(|(at, w)| format!(". {w} — проверьте на {at}, бот этого больше не отследит")).unwrap_or_default();
        format!(
            "Сделка {} закрыта: ваша выручка {got} {u}{worth} + выручка бота {} {net} − вложено {} − затраты {} = итог {} {unit}. {money}{unsure}",
            d.id,
            self.bot.1,
            d.invested.round_dp(4),
            d.spent.round_dp(4),
            d.result_usd.unwrap_or_default().round_dp(4)
        )
    }
}

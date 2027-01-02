//! Файл: core/cash_return_job.rs
//! Что делает: запуск перегона выручки закрытой сделки на площадку покупки (решение 138) — отдельная задача класса Trade
//! (путь сделки, решение 61), итог — в состояние сделки (cash_return_state.rs): вернулись / не вернулись (сбой, исход
//! неизвестен). Задача оборвалась до итога (паника) — страховка «USDT не вернулись» из Drop. Решение 163: сбой, при
//! котором вывод точно не ушёл, и заданы повторы (usdt.return_retry_s, usdt.return_retries_max) — повторы
//! (cash_return_retry.rs); тогда сбой первой попытки не извещается usdt.relay_failed — итог известит повтор.
//! Решение 227: Job — одна ЧАСТЬ возврата (площадка выручки); у сделки с продажами на нескольких площадках — по Job на
//! часть, итог каждой — в её состояние.
//! Решение 394 (ревью 3 t179, Б1): Job общего возврата группы докупки выше максимума вывода несёт куски (pieces) —
//! они уходят по очереди в этой же задаче и одной части учёта (cash_return_pieces.rs); без кусков — как раньше.
//! Решение 731: вывод закрыт биржей до известного срока — повторы заданы: сразу «ждёт повтора» без потраченной попытки (переживает
//! перезапуск), не заданы — ждём здесь.
//! Решение 770: основная валюта биржи — не та, в которой получена выручка (cash_return_drift.rs): первая попытка не отправляется, «ждёт
//! повтора» (и куски) или «не вернулись».
//! Решение 770, П6.4: впереди обмен или маршрута ещё нет (First) — вывод начнёт cash_swap или cash_return_unasked.rs; пометка «вывода не просили» снимается здесь, отдельной записью.
//! Возврата путём денежного круга нет (решение 03.12.2026, шаг 4, часть 1): каждая часть — прямой перегон.
//! Кто вызывает: core/cash_return_deal.rs (prepare создаёт Job), core/ledger.rs (finish запускает после сохранения),
//! coin_group_flush.rs (start_recorded — общий возврат группы).
//! От чего зависит: cash_return.rs (relay, relay_try), cash_return_retry.rs, cash_return_state.rs, gateway/urgency.rs.
//! Настройки: через cash_return.rs (usdt_return.*), через cash_return_retry.rs (usdt.return_retry_s, usdt.return_retries_max).

use rust_decimal::Decimal;

use crate::core::types::{ChainId, DexAccountId, VenueId};
use crate::gateway::urgency::{self, Urgency};

use super::cash_return::Who;
use super::cash_return_parts::Spot;
use super::cash_return_state as st;
use super::engine::{Core, lk};
use super::manual_own::human_sale;

/// Начатый возврат: запускается после того, как закрытая сделка сохранена в учёте (иначе итог перегона мог бы
/// записаться в старую копию сделки раньше закрытия).
pub struct Job {
    pub(super) deal: String,
    pub(super) amount: Decimal,
    /// Место части: площадка, где лежат деньги, и номер.
    pub(super) from: Spot,
    pub(super) to: VenueId,
    pub(super) acc: Option<DexAccountId>,
    /// Решение 394 (ревью 3, Б1): куски общего возврата группы по очереди (сумма = amount); пусто — один вывод.
    pub(super) pieces: Vec<Decimal>,
    /// Решение 394 (ревью 4, Н8): метка попытки в ID вывода кусков («» — шаг закрытия, «m<мс>» — «Перегнать»).
    pub(super) tag: String,
    /// Решение 533: сеть монеты сделки — сеть денег биржа ↔ биржа (cex_net.rs; старая база её не читает).
    pub(super) coin: Option<ChainId>,
    /// Решение 770: валюта, в которой часть едет сама (cash_return_drift.rs own). None — основной валютой биржи, как раньше.
    pub(super) cur: Option<String>,
    pub(super) first: First,
    /// Решение 770: место задачи, которая ведёт часть до вывода (cash_return_unasked.rs): с ним пометка «вывода не просили» обязана стоять.
    pub(super) lead: Option<super::cash_return_twin::Lead>,
    pub(super) who: Who,
}

/// Решение 770: что у части впереди вывода.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum First {
    Nothing,
    /// Обмен (cash_swap): вывод полученного начнёт он.
    Swap,
    /// Маршрут: сейчас его не нашлось (cash_return_unasked.rs).
    Route,
}

impl Job {
    /// Решение 587: перегон — только если записи сделок в базе; база не приняла (`refused` — её ошибка) — перевода нет.
    /// Принимает: ядро, ошибку записи. Ошибок нет.
    pub(super) async fn start_recorded(self, core: &Core, refused: Option<&str>) {
        let Some(e) = refused else {
            return self.start(core);
        };
        let why = human_sale::no_record(e);
        self.refused(core, &why).await;
    }

    /// Решение 611: перевод не начат, база не приняла запись — как сбой любой попытки: повторы usdt.return_retry_*, не заданы
    /// — «не вернулись» со страховкой. Кусками не повторяем (повтор шлёт сумму одним выводом). Ошибок нет.
    pub(super) async fn refused(self, core: &Core, why: &str) {
        // Решение 770: обмен базу спросит сам — перед каждым ордером.
        if self.first != First::Nothing {
            return self.start(core);
        }
        if self.pieces.len() > 1 {
            return st::mark_not_returned(core, &self.deal, self.amount, &self.from, st::Why::unsent(why)).await;
        }
        self.refuse(core, super::cash_return_drift::Verdict::Wait(why.to_string())).await;
    }

    /// Решение 770: можно ли отправлять часть в нынешней основной валюте биржи (cash_return_drift.rs). Нельзя — состояние части уже
    /// поставлено: «ждёт повтора» (и куски: продолжатся сами, cash_return_retry.rs) или «не вернулись». Возвращает: true — нельзя. Ошибок нет.
    async fn held(&self, core: &Core) -> bool {
        self.refuse(core, super::cash_return_drift::verdict(core, &self.deal, &self.from).await).await
    }

    /// При каком состоянии части отказ до вывода её меняет. Ошибок нет.
    fn now(&self) -> st::If {
        if self.lead.is_some() { st::If::Unasked } else { st::If::Any }
    }

    /// Страховка до просьбы о выводе. Ошибок нет.
    fn guard(&self, core: &Core) -> Guard {
        let mut guard = Guard::new(core, &self.deal, self.amount, &self.from);
        guard.now = self.now();
        guard
    }

    /// Вывода не будет: «ждёт повтора» или «не вернулись». Часть, чьего вывода ещё не просили, человек мог закрыть сам, пока её проверяли, — его ответ остаётся. Возвращает: false — уходит. Ошибок нет.
    async fn refuse(&self, core: &Core, what: super::cash_return_drift::Verdict) -> bool {
        use super::cash_return_drift::{Verdict, stop};
        let now = self.now();
        match what {
            Verdict::Go => return false,
            Verdict::Wait(why) => wait(core, &self.deal, self.amount, (&self.from, &self.to), &why, now).await,
            Verdict::Never(cur, why) => stop(core, &self.deal, self.amount, &self.from, cur, &why, now).await,
        }
        true
    }

    /// Решение 770: сейчас попросим вывод — пометка «вывода не просили» (впереди был обмен) снимается отдельной записью. База её не приняла — вывода нет: после перезапуска
    /// он ушёл бы второй раз. Пометки нет — ничего, записи нет. Возвращает: false — пометка обязана быть, а её нет: вывод уже просит другой. Страховка `guard` меняется вместе с пометкой: снята — деньги могут уйти. Ошибки:
    /// ответ базы.
    async fn asking(&self, core: &Core, guard: &mut Guard) -> Result<bool, String> {
        let mark = |on: bool| {
            let mut deals = lk(&core.inner.deals);
            let part = deals.get_mut(&self.deal).and_then(|d| super::cash_return_parts::edit(d, &self.from, |p| p.mark_unasked(on)));
            part.unwrap_or(false)
        };
        if !mark(false) {
            return Ok(self.lead.is_none());
        }
        guard.now = st::If::Any;
        let Some(e) = super::ledger::save_now(core, &self.deal).await else { return Ok(true) };
        mark(true);
        guard.now = self.now();
        Err(human_sale::no_record(&e))
    }

    /// То же до ответа базы «записано»: деньги на месте, вывода не просили — ждать можно сколько угодно, повторы usdt.return_retry_* тут ни при чём. Возвращает: false — отправлять
    /// нельзя: стало нельзя, пока ждали (held), или вывод уже просит другой. Ошибок нет.
    async fn asked(&self, core: &Core, guard: &mut Guard) -> bool {
        let mut told = false;
        loop {
            let why = match self.asking(core, guard).await {
                Ok(ours) => return ours,
                Err(why) => why,
            };
            if !std::mem::replace(&mut told, true) {
                // Уведомления о сбое записи базы у бота нет: причина — в хронологию сделки, экран её видит и без базы.
                super::cash_return_attempt::note(core, &self.deal, &format!("Возврат стоит: {why}; бот повторит сам")).await;
            }
            super::cash_swap::pause(core, &self.from.at).await;
            if Box::pin(self.held(core)).await {
                return false;
            }
        }
    }

    /// Решение 770: бот не шлёт сумму, которую получатель может не зачислить (cash_return.rs little). Куски равны (coin_group_flush.rs pieces): судим по первому. Проверка — до
    /// снятия пометки «вывода не просили». None — уходит. Ошибок нет.
    fn little(&self, core: &Core) -> Option<String> {
        let cargo = super::cash_return::Cargo { own: super::cex_net::Own::Coin(self.coin.as_ref()), cur: self.cur.as_deref() };
        let sum = self.pieces.first().copied().unwrap_or(self.amount);
        Some(self.who).filter(|w| *w == Who::Bot).and_then(|_| super::cash_return::little(core, (&self.from.at, &self.to), sum, cargo))
    }

    /// Решение 731: вывод закрыт, а повторы заданы и части с вводом человека нет — причина для «ждёт повтора». None — попытка идёт. Ошибок нет.
    fn shut(&self, core: &Core) -> Option<String> {
        super::cash_return_retry::plan(core, &self.from.at)?;
        let why = super::withdraw_closed_cash::refusal(core, &self.from.at)?;
        // Часть с вводом «Продано вручную» сам бот не повторяет (решение 587) — она ждёт на месте.
        let main = human_sale::main_of(core, &self.from.at);
        let free = |d: &super::deal::Deal| d.human_sales.iter().all(|h| h.venue != self.from.at) || !human_sale::holder(d, &self.from, &main);
        let own = lk(&core.inner.deals).get(&self.deal).is_some_and(free);
        own.then_some(why)
    }

    /// Запускает перегон отдельной задачей класса Trade. Итог — в состояние сделки; задача оборвалась (паника) —
    /// страховка. Принимает: ядро. Ошибок нет.
    pub fn start(self, core: &Core) {
        match self.first {
            First::Nothing => {}
            First::Swap => return super::cash_swap::start(core, &self.deal, &self.from),
            First::Route => return super::cash_return_unasked::received(core, &self.deal, &self.from),
        }
        let c = core.clone();
        tokio::spawn(urgency::scope(Urgency::Trade, async move {
            let mut guard = self.guard(&c);
            // Решение 770: уходит только та валюта, в которой получена выручка.
            if Box::pin(self.held(&c)).await {
                guard.done = true;
                return;
            }
            if let Some(why) = self.little(&c) {
                guard.done = true;
                self.refuse(&c, super::cash_return_drift::Verdict::Never(None, why)).await;
                return;
            }
            // Решение 394 (ревью 3, Б1): куски — по очереди, одна часть учёта (cash_return_pieces.rs).
            if self.pieces.len() > 1 {
                if !Box::pin(self.asked(&c, &mut guard)).await {
                    guard.done = true;
                    return;
                }
                return Box::pin(super::cash_return_pieces::run(&c, &self, &mut guard)).await;
            }
            let id = super::relay_owner::relay_id(&self.deal, self.from.no, "u");
            let acc = self.acc.as_ref();
            // Решение 163: повторы заданы — сбой первой попытки известит итог повторов, а не usdt.relay_failed.
            let way = (&self.from, &self.to);
            let cargo = super::cash_return::Cargo { own: super::cex_net::Own::Coin(self.coin.as_ref()), cur: self.cur.as_deref() };
            if let Some(why) = self.shut(&c) {
                guard.done = true;
                return self.refused(&c, &why).await;
            }
            super::withdraw_closed_cash::opened(&c, &self.from.at, &format!("Возврат USDT {id}")).await;
            // Пока ждали конца закрытия вывода, основную валюту могли сменить.
            if Box::pin(self.held(&c)).await {
                guard.done = true;
                return;
            }
            if !Box::pin(self.asked(&c, &mut guard)).await {
                guard.done = true;
                return;
            }
            let res = if super::cash_return_retry::plan(&c, &self.from.at).is_some() {
                super::cash_return::relay_try(&c, &id, &self.from.at, &self.to, acc, self.amount, cargo, self.who)
                    .await
            } else {
                super::cash_return::relay(&c, &id, &self.from.at, &self.to, acc, self.amount, cargo, self.who)
                    .await
            };
            guard.done = true;
            match res {
                Ok(r) => {
                    // Решение 236: затраты возврата (ушло − зачислено + газ) — в итог сделки (cash_return_state::set).
                    let note = format!(
                        "{} вернулись: {} {} → {}, зачислено {}{}",
                        self.cur.as_deref().unwrap_or("USDT"),
                        self.amount,
                        self.from.at.0,
                        self.to.0,
                        r.credited,
                        r.tail(&self.cur.clone().unwrap_or_else(|| super::quote_unit::of(&c, &self.from.at)))
                    );
                    super::cash_return_came::came(&c, &self.deal, way, self.amount, &r, &note).await;
                }
                // Решение 163: исход неизвестен, вывод мог уйти, повторов нет — «не вернулись» (cash_return_retry::fail).
                Err(e) => {
                    if super::cash_return_retry::fail(&c, &self.deal, self.amount, way, 0, &e).await
                    {
                        super::cash_return_retry::schedule(&c, &self.deal, &self.from);
                    }
                }
            }
        }));
    }
}

/// Перевод не начат: часть «ждёт повтора» с причиной, повторы usdt.return_retry_*; не заданы — «не вернулись» со страховкой.
/// Принимает: ядро, сделку, сумму части, откуда и куда, причину. Ошибок нет.
pub(super) async fn wait(core: &Core, deal: &str, amount: Decimal, way: (&Spot, &VenueId), why: &str, now: st::If) {
    let e = super::op_error::OpError::from(why.to_string());
    if super::cash_return_retry::fail_if(core, deal, amount, way, 0, &e, now).await {
        super::cash_return_retry::schedule(core, deal, way.0);
    }
}

/// Страховка на случай, если задача перегона оборвалась (паника) до итога: «не вернулись» на amount (у кусков —
/// остаток, cash_return_pieces.rs). Ошибок нет.
pub(super) struct Guard {
    core: Core,
    deal: String,
    pub(super) amount: Decimal,
    from: Spot,
    /// Решение 770: до вывода части, которую ведёт cash_return_unasked.rs, — If::Unasked: человек мог закрыть её сам.
    now: st::If,
    pub(super) done: bool,
}

impl Guard {
    /// Страховка попытки. Принимает: ядро, сделку, сумму части, её место. Ошибок нет.
    pub(super) fn new(core: &Core, deal: &str, amount: Decimal, from: &Spot) -> Self {
        Self { core: core.clone(), deal: deal.to_string(), amount, from: from.clone(), now: st::If::Any, done: false }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let Ok(h) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (c, d, a, f, now) = (
            self.core.clone(),
            self.deal.clone(),
            self.amount,
            self.from.clone(),
            self.now,
        );
        h.spawn(async move {
            let why =
                "задача перегона оборвалась до итога — проверьте обе площадки, перевод мог уйти";
            st::lost(&c, &d, a, f, st::Why::maybe(why), now).await;
        });
    }
}

#[cfg(test)]
#[path = "cash_return_job_tests.rs"]
mod tests;

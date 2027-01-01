//! Файл: core/deal.rs
//! Что делает: сделка ядра — план (расчёт кандидата) и факт по шагам: покупка → перевод → продажа,
//! застрявшая монета, итог. Сделка ведёт учёт: где сейчас монеты бота, сколько вложено, что потрачено.
//! Кто вызывает: executor.rs, transfers.rs, stuck.rs, manual.rs, ledger.rs (хранение и экран «Сделки»).
//! От чего зависит: core/types, costs.rs (план).
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::types::{ChainId, Direction, TradeResult, Transfer, VenueId};

mod range;
pub use range::RangeMarks;

/// Шаг сделки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// Предпроверка и покупка на A.
    Buying,
    /// Вывод с A и ожидание зачисления.
    Transfer,
    /// Продажа на площадке, где сейчас монеты.
    Selling,
    /// Застрявшая монета: идёт режим решения 37.
    Stuck,
    /// Ждёт решения человека (алерт «Порог убытка»).
    WaitingHuman,
    /// Сделка закрыта: монет у бота не осталось.
    Closed,
    /// Остановлена при отклонении или сбое — монеты (если есть) остаются на площадке, нужна проверка.
    Halted,
    /// Монеты забрал человек («Беру на себя»).
    TakenOver,
}

/// Сделка.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deal {
    pub id: String,
    pub direction: Direction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_asset: Option<Box<crate::core::types::Asset>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_route: Option<Box<super::recovery_route::Route>>,
    /// План — расчёт кандидата (costs::Calc в JSON), как он был в момент решения.
    pub plan: Value,
    pub plan_profit_usd: Decimal,
    pub step: Step,
    /// Где сейчас монеты бота и сколько их.
    pub at: VenueId,
    pub qty: Decimal,
    /// Вложено USDT (покупка + затраты, уже оплаченные в USDT).
    pub invested: Decimal,
    /// Получено USDT от продаж (в единице учёта; продажа в другой монете — по курсу конверсии, proceeds_ledger.rs).
    pub proceeds: Decimal,
    /// Затраты в USDT вне цены (комиссии продажи, газ, вывод) — по факту, сколько известно.
    pub spent: Decimal,
    /// Confirmed costs recovered independently of the interrupted trade task; bound to the signed transaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_costs: Option<Box<super::channel_cost_recovery::Applied>>,
    pub buy: Option<TradeResult>,
    pub transfers: Vec<Transfer>,
    pub sells: Vec<TradeResult>,
    /// Пыль (решение 66): остаток после продажи меньше шага количества или минимума ордера биржи — продать нельзя,
    /// остаётся на балансе площадки; его стоимость уже в затратах расчёта (StepRemainder). Сделку не держит.
    #[serde(default)]
    pub dust: Decimal,
    /// Сколько раз монету перегоняли (режим «Перегон»).
    pub relays: u64,
    /// Решение 101: после продажи выручку USDT перегнать на площадку покупки (кнопка «Продать и перегнать»),
    /// независимо от usdt_return.mode.
    #[serde(default)]
    pub return_usdt: bool,
    /// Решение 110: сколько раз продажа не ушла в сеть (предел — stuck.unsent_retries_max, дальше — алерт человеку).
    #[serde(default)]
    pub unsent_retries: u32,
    /// Решение 229: цепочку повторов продажи начал случай решения 229 (продажа не попала в блок, а отмена подтверждена;
    /// отказ до отправки после кнопки человека) — исчерпание повторов ведёт к продаже здесь по порогу
    /// stuck.relay_max_loss_pct (sell_unsent.rs → relay_here.rs), а не сразу к человеку.
    #[serde(default)]
    pub unsent_here: bool,
    /// Решение 496: сколько раз продажа выхода этой сделки на площадке DEX не вошла в блок и была отменена
    /// (подтверждённая отмена). Номер ступени цены газа повторной продажи (gateway/exit_scope.rs rung_scope). Растёт
    /// только в sell.rs на исходе cancel_confirmed; обнуляется любой исполненной продажей (в том числе частичной) и
    /// кнопками — там же, где unsent_retries. Старые записи без поля — 0; прежняя сборка поле не читает.
    #[serde(default)]
    pub exit_misses: u32,
    /// Решение 496 (только память): начало цепочки ожидания остановленной очереди кошелька продажей (core/queue_wait.rs);
    /// предел — send.queue_max_wait_s от первого отказа QueueHalted цепочки.
    #[serde(skip)]
    pub queue_wait_since: Option<std::time::Instant>,
    /// Решение 497 Q4 (только память): худшая цена отказанной предпроверкой продажи; повтор ждёт другой (sell_unsent.rs).
    #[serde(skip)]
    pub refused_worst: Option<rust_decimal::Decimal>,
    /// Решение 770 (только память): за что продаём на DEX — по плану или за валюту сети, и отказы по валютам (sell_for.rs).
    #[serde(skip)]
    pub sale_for: super::sell_for::SaleFor,
    /// Решение 496 (только память): идёт последняя попытка продажи после ожидания очереди; ещё отказ QueueHalted — алерт человеку.
    #[serde(skip)]
    pub queue_last_try: bool,
    /// Решение 496 (только память): ожидание один раз увидело очередь не остановленной (К6) — попытка без queue_last_try сделана.
    #[serde(skip)]
    pub queue_not_halted: bool,
    /// Решение 670: продажа ждёт строителя блоков Ethereum (closed_wait.rs), ничего не подписано; после перезапуска бот продолжает её.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub builder_wait: bool,
    /// Решение 685: вывод с площадки закрыт по частоте — выбирали ли выход заново и до какого времени сделка ждёт (withdraw_closed.rs).
    /// За жизнь сделки не сбрасывается: ожидание одно. В коробке, как range; старая сборка поле не читает.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdraw_closed: Option<Box<super::withdraw_closed::Mark>>,
    /// Решение 268: отметки ветки «цена ордера вне диапазона биржи» по площадкам (RangeMarks). В коробке и None, пока
    /// отметок нет: сделка лежит по значению во всех задачах её пути — поле занимает один указатель (глубина стека).
    /// Читать и ставить — range_market / range_stuck / mark_range_* / clear_range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<Box<RangeMarks>>,
    /// Итог сделки, USDT (когда закрыта): выручка − вложено − затраты − затраты возврата USDT (return_cost_usd).
    pub result_usd: Option<Decimal>,
    /// Решение 236: затраты возврата выручки USDT, уже вычтенные из result_usd, — по частям «вернулись»: отправлено −
    /// зачислено + газ/комиссия не в USDT (deal_return_cost.rs). None — ещё не считались (старая запись: считаются при
    /// загрузке в памяти).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_cost_usd: Option<Decimal>,
    /// Решение 236: уведомление deal.closed ждёт конца возврата USDT (факт — с его затратами); текст — причина
    /// закрытия. None — не ждёт (отправлено или возврата нет).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_notice: Option<String>,
    /// Предварительный убыток, учтённый в итоге дня (решение 53, daily.rs): Halted или «Беру на себя»;
    /// None — не учитывался или уже заменён фактом.
    #[serde(default)]
    pub provisional_usd: Option<Decimal>,
    /// Подтверждённый котировкой PnL при остановке. Повторная оценка дневного риска его не меняет.
    /// None — исходная цена неизвестна или это запись до введения снимка.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duty_halted_pnl_usdt: Option<Decimal>,
    /// Решение 132: счёт (кошелёк) DEX сделки — по маппингу на момент открытия; все шаги сделки идут им, даже если
    /// маппинг потом поменяли. None — без DEX (биржа ↔ биржа) или сделка до решения 132 (тогда — кошелёк переноса).
    #[serde(default)]
    pub dex_account: Option<crate::core::types::DexAccountId>,
    /// Решение 138: возврат выручки USDT на площадку покупки после закрытия (cash_return_deal.rs): идёт / вернулись /
    /// не вернулись. None — возврат не нужен (продано на площадке покупки, режим «отдельно») или сделка до решения 138.
    #[serde(default)]
    pub usdt_return: Option<super::cash_return_state::UsdtReturn>,
    /// Решение 227: остальные части возврата — выручка продаж на других площадках (cash_return_parts.rs); пусто — одна часть.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usdt_return_parts: Vec<super::cash_return_state::UsdtReturn>,
    /// Решение 405: принятые площадкой выводы перегонов USDT (cash_accepted.rs) — резерв не стоит поверх списанных денег.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usdt_accepted: Vec<super::cash_accepted::Accepted>,
    /// Решение 611: части, чей прошлый перевод мог уйти (cash_return_state/doubt.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usdt_doubt: Vec<super::cash_return_state::doubt::Doubt>,
    /// Решение 138: путь закрытия, на котором возврата по решению нет (например «Продано вручную», решение 100), —
    /// причина; при закрытии вместо перегона — страховка «USDT не вернулись». None — обычный путь.
    #[serde(default)]
    pub usdt_return_skip: Option<String>,
    /// Решение 587: «Продано вручную» — что продал человек (manual_own/human_sale.rs): входит в часть своей площадки.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub human_sales: Vec<super::manual_own::human_sale::HumanSale>,
    /// Решение 227 (дополнение): площадки, отказавшие в выводе в этой сделке (WithdrawRejected / InvalidAddress /
    /// WithdrawLocked, withdraw_refused.rs) — «Перегон» с них больше не выбирается. Пусто — отказов не было.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdraw_refused: Vec<VenueId>,
    /// Решение 695: после отказа первого вывода монеты нашлись, и выход выбран ещё раз — это вторая и последняя попытка вывода автоматом
    /// (withdraw_recovery/go.rs ставит, withdraw_refused.rs mark_at читает).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdraw_retried: bool,
    /// Решение 695: эта вторая попытка не состоялась без отказа площадки (частота запросов, нет адреса): автоматом больше не выводим. Кнопкам
    /// человека не мешает — они смотрят только withdraw_refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdraw_spent: bool,
    /// Решение 695: снимка до покупки больше нет, поле всегда пустое и в базу не пишется; его присваивает executor.rs (сторож 521).
    #[serde(skip)]
    pub(super) withdrawal_balance_before: Option<super::withdraw_recovery::Balances>,
    /// Решение 177: алерт, с которого человек запустил продажу («Продать сейчас», «Продать и перегнать»); тот же отказ —
    /// эта запись обновляется (core/manual_repeat.rs), а не ставится новая. None — продажа не с алерта.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert_was: Option<crate::core::types::StuckAlert>,
    /// Решение 257: статьи затрат по факту (вид и USDT; сумма = spent у сделок после решения) — core/deal_book.rs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cost_items: Vec<super::deal_book::CostItem>,
    /// Решение 257: начисления этой сделки в итог дня бота (день UTC, факт / оценка, сумма) — core/deal_book.rs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub day_book: Vec<super::deal_book::DayEntry>,
    /// Решение 588: «Беру на себя» ждущей частичной покупки — без цены монеты оценка по цене покупки (taken_value.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub taken_unpriced: bool,
    /// Хронология: время и что случилось — для экрана «Сделки».
    pub timeline: Vec<(DateTime<Utc>, String)>,
    /// Решение 245, дополнение п. 2 (Тигран 09.11: согласовано): момент решения о сделке — время расчёта кандидата,
    /// прошедшего пороги прибыли (Calc.at вердикта Accept, по которому исполнитель запущен: executor.rs). Длительность
    /// сделки для «успели бы» (deal_time.rs) — от него. None — сделка до дополнения или не с пути кандидата (цикл
    /// DEX ↔ DEX, ручные действия): берётся started_at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<DateTime<Utc>>,
    /// Решение 394 (t179, докупка — записка 269): группа докупки (deal_group.rs). None — сделка без докупки
    /// (exec.top_up выключена): запись и API — как раньше.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Box<super::deal_group::DealGroup>>,
    /// Решение 413 (t198): зачисление перевода сделки на биржу — запись депозита (верхняя граница) и подтверждённое
    /// фактом баланса количество (credit_fact.rs). None — получатель DEX, сделка без перевода или до решения 413.
    /// В коробке: сделка лежит по значению во всех задачах её пути (глубина стека, решение 389).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<Box<super::credit_fact::CreditFact>>,
    /// Решение 413 (повторное ревью t198, С-1): куда идёт перевод монет сделки на шаге «перевод» (получатель) —
    /// чтобы распределение долей на счёте получателя знало сделку в пути, а на счёте отправителя — нет. Ставится перед
    /// выводом (executor.rs, relay.rs, manual_relay.rs), снимается при зачислении (fills.rs transfer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transit_to: Option<VenueId>,
    /// Решение 413 (повторное ревью, Б-3): факт счёта биржи не прочитан и сделка уже раз уходила из-за этого в режим
    /// застрявшей монеты — следующий раз алерт человеку (remain_fact.rs). Только в памяти.
    #[serde(skip)]
    pub fact_unread: bool,
    /// Решение 413 (повторное ревью, мелкое): факт счёта прочитан при этом шаге, количестве и площадке — второй вход в
    /// продажу подряд не читает его снова (sell_fact.rs). Любое изменение шага, количества или площадки — читать.
    /// Только в памяти.
    #[serde(skip)]
    pub fact_fresh: Option<Box<(Step, Decimal, VenueId)>>,
    /// Решение 681: «Перегон» не отправился, и выход уже один раз выбран заново (return_again.rs) — второго раза до
    /// состоявшегося перегона нет. Только в памяти, только у задачи сделки.
    #[serde(skip)]
    pub reselected: bool,
    /// Решение 682: перегон уже один раз пересчитан из-за новой нашей сделки на той же цели (return_again.rs) — второго
    /// раза у этой задачи нет. Только в памяти, только у задачи сделки.
    #[serde(skip)]
    pub recounted: bool,
    /// Решение 464 (t238, ревью): включатель log.step_timing, прочитанный один раз на сделку (executor.rs) — им же
    /// пользуется замер ордера продажи (sell.rs). Только в памяти (после перезапуска — выключен).
    #[serde(skip)]
    pub step_timing: bool,
    /// Решение 413 (С-7): продажа кончилась «исход неизвестен» — счёт (биржа, монета) «неясно» (credit_lock::unsure), её
    /// монеты — не «подтверждённые» у других. Снимается продажей или прочитанным фактом. Переживает перезапуск.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sale_unsure: bool,
    /// Решение 587: чем найти эту продажу — пока стоит sale_unsure (manual_own/late_sale.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsure_ask: Option<Box<super::manual_own::late_sale::Query>>,
    /// Решение 587: закрыта продажей, найденной при вводе человека, — запись в базу раньше перегона (human_sale.rs ready).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late_sold: bool,
    /// Решение арбитра 29.11.2026 (аудит USDT/USDC): выручка на площадках, чья котируемая монета не единица учёта
    /// (base_dex — USDC), — сырые суммы по площадке; в proceeds — их USDT по курсу конверсии (proceeds_ledger.rs).
    /// Пусто — все продажи в единице учёта (BSC), запись как раньше.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cash_parts: Vec<super::proceeds_ledger::CashPart>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Решение 770: снимок валют и K на входе (deal_cash.rs). None — валюта одна, запись как раньше. В коробке: сделка
    /// лежит по значению во всех задачах её пути (глубина стека, решение 389).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cash: Option<Box<super::deal_cash::DealCash>>,
    /// Решение 770: комиссии, которых нет в итоге: монета не названа площадкой или нет K (deal_cash.rs uncounted). Не пусто — итог неточный.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncounted: Vec<String>,
    /// Решение 770: сеть денег сделки на старой базе (пакет П0.4). None — прежнее правило сети.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cash_net: Option<ChainId>,
}

impl Deal {
    /// For attribution at the destination, an in-flight transfer uses the selected network.
    pub fn asset_at(&self, venue: &VenueId) -> &crate::core::types::Asset {
        if let Some(route) = &self.relay_route
            && &route.to == venue
            && self.transit_to.as_ref() == Some(venue)
        {
            return &route.asset;
        }
        self.held_asset()
    }

    pub fn held_asset(&self) -> &crate::core::types::Asset {
        self.position_asset
            .as_deref()
            .unwrap_or(&self.direction.asset)
    }

    /// Новая сделка по плану. Принимает: id, направление, план, плановую прибыль. Ошибок нет.
    pub fn new(id: String, direction: Direction, plan: Value, plan_profit_usd: Decimal) -> Self {
        let now = Utc::now();
        Deal {
            id,
            at: direction.buy_on.clone(),
            direction,
            position_asset: None,
            relay_route: None,
            plan,
            plan_profit_usd,
            step: Step::Buying,
            qty: Decimal::ZERO,
            invested: Decimal::ZERO,
            proceeds: Decimal::ZERO,
            spent: Decimal::ZERO,
            buy: None,
            channel_costs: None,
            transfers: vec![],
            sells: vec![],
            dust: Decimal::ZERO,
            relays: 0,
            return_usdt: false,
            unsent_retries: 0,
            unsent_here: false,
            exit_misses: 0,
            queue_wait_since: None,
            refused_worst: None,
            sale_for: Default::default(),
            queue_last_try: false,
            queue_not_halted: false,
            builder_wait: false,
            withdraw_closed: None,
            range: None,
            result_usd: None,
            return_cost_usd: None,
            closed_notice: None,
            provisional_usd: None,
            duty_halted_pnl_usdt: None,
            dex_account: None,
            usdt_return: None,
            usdt_return_parts: vec![],
            usdt_accepted: vec![],
            usdt_doubt: vec![],
            usdt_return_skip: None,
            human_sales: vec![],
            withdraw_refused: vec![],
            withdraw_retried: false,
            withdraw_spent: false,
            withdrawal_balance_before: None,
            alert_was: None,
            cost_items: vec![],
            day_book: vec![],
            taken_unpriced: false,
            timeline: vec![],
            decided_at: None,
            group: None,
            credit: None,
            transit_to: None,
            fact_unread: false,
            reselected: false,
            recounted: false,
            fact_fresh: None,
            step_timing: false,
            sale_unsure: false,
            unsure_ask: None,
            late_sold: false,
            cash_parts: vec![],
            started_at: now,
            updated_at: now,
            cash: None,
            uncounted: vec![],
            cash_net: None,
        }
    }

    /// Запись в хронологию. Принимает: текст. Ошибок нет.
    pub fn note(&mut self, text: impl Into<String>) {
        self.updated_at = Utc::now();
        self.timeline.push((self.updated_at, text.into()));
    }

    /// Итог, если продать сейчас за `value` USDT (чистыми): выручка + value − вложено − потрачено.
    pub fn result_if(&self, value: Decimal) -> Decimal {
        self.proceeds + value - self.invested - self.spent
    }

    /// Убыток в процентах от вложенного, если продать за `value` (положительный — убыток).
    pub fn loss_pct_if(&self, value: Decimal) -> Decimal {
        if self.invested.is_zero() {
            return Decimal::ZERO;
        }
        -self.result_if(value) / self.invested * Decimal::ONE_HUNDRED
    }

    /// Решение 268: биржи, где рыночный ордер после отказа «цена вне диапазона» уже отправлялся. Ошибок нет.
    pub fn range_market(&self) -> &[VenueId] {
        self.range.as_ref().map_or(&[], |r| r.market.as_slice())
    }

    /// Решение 268: биржи, где из-за отказа «цена вне диапазона» уже уходили в режим застрявшей монеты. Ошибок нет.
    pub fn range_stuck(&self) -> &[VenueId] {
        self.range.as_ref().map_or(&[], |r| r.stuck.as_slice())
    }

    /// Решение 268: отметка «рыночный ордер отправлен» на площадке. Ошибок нет.
    pub fn mark_range_market(&mut self, v: VenueId) {
        self.range
            .get_or_insert_with(Default::default)
            .market
            .push(v);
    }

    /// Решение 268: отметка «из-за коридора ушли в режим застрявшей монеты» на площадке. Ошибок нет.
    pub fn mark_range_stuck(&mut self, v: VenueId) {
        self.range
            .get_or_insert_with(Default::default)
            .stuck
            .push(v);
    }

    /// Решение 268: очистить отметки — новое нажатие кнопки человека (manual.rs, manual_halted.rs). Ошибок нет.
    pub fn clear_range(&mut self) {
        self.range = None;
    }

    /// Открыта ли сделка (у бота есть её монеты или идёт шаг).
    pub fn is_open(&self) -> bool {
        !matches!(self.step, Step::Closed | Step::Halted | Step::TakenOver)
    }
}

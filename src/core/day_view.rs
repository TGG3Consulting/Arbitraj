//! Файл: core/day_view.rs
//! Что делает: итог дня для плашки режима и экрана «Управление» (решения 53, 152, 153, 173): дата, всего, фактическая
//! часть и оценка позиций, неразобранные оценки сделок (и какие из них без цены — худший случай), сброс лимита дня
//! и состояние лимита (сколько из скольких, превышен ли) — всей системы и по каждой паре «площадка × тип направления»
//! (решение 258, было — по площадке, решение 173: у пары свой итог, свой лимит, своя пауза; пара — core/day_pair.rs).
//! Значения ведёт core/daily.rs; лимиты — core/daily_limit.rs, daily_venue_limit.rs; решение 414 — просадка от пика
//! (core/drawdown*.rs): состояние пар и вид для экрана.
//! Решение 534: в новой базе — и итог по сетям (NetDay, core/daily_net.rs), в валюте каждой сети.
//! Кто вызывает: core/risk.rs (поле Risk.day), core/daily.rs, core/daily_limit.rs, core/daily_venue.rs.
//! От чего зависит: chrono, rust_decimal.
//! Настройки: нет (лимиты — risk.max_daily_loss_usd по паре и risk.max_daily_loss_total_usd; читают
//! daily_venue_limit.rs и daily_limit.rs).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Отметка «Сбросить лимит дня» (решение 153): с этого момента лимит считает только изменения итога дня после неё.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LimitReset {
    /// Время нажатия.
    pub at: DateTime<Utc>,
    /// Итог дня (факт + оценки сегодняшних позиций) в момент сброса, USDT.
    pub base_usd: Decimal,
    /// Кто сбросил (интерфейс).
    pub by: String,
    /// Решение 667: из них итог кругов DEX ↔ DEX (circle_total.rs). None — отметка пары или запись до 667.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circles_usd: Option<Decimal>,
}

/// Состояние лимита дня — считается при каждом пересчёте: всей системы (risk.max_daily_loss_total_usd,
/// daily_limit.rs) или пары «площадка × тип направления» (risk.max_daily_loss_usd, daily_venue_limit.rs).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LimitView {
    /// Лимит, USDT.
    pub max_usd: Decimal,
    /// Убыток, который считает лимит: −(итог дня − итог в момент сброса); без сброса — −итог дня. Не меньше 0.
    pub loss_usd: Decimal,
    /// Лимит достигнут (loss_usd ≥ max_usd).
    pub exceeded: bool,
}

impl LimitView {
    /// Что делает: состояние лимита: убыток = −(итог − итог в момент сброса этого дня); без сброса — −итог.
    /// Принимает: лимит, отметку сброса (действует только в день `date`), день, итог. Ошибок нет.
    pub fn of(
        max: Decimal,
        reset: Option<&LimitReset>,
        date: NaiveDate,
        result: Decimal,
    ) -> LimitView {
        let base = reset
            .filter(|r| r.at.date_naive() == date)
            .map_or(Decimal::ZERO, |r| r.base_usd);
        let loss = base - result;
        LimitView {
            max_usd: max,
            loss_usd: loss.max(Decimal::ZERO),
            exceeded: loss >= max,
        }
    }
}

/// Итог дня для экрана «Управление».
#[derive(Debug, Clone, Serialize)]
pub struct DayView {
    #[serde(skip)]
    pub(super) channel_cost_entries: BTreeMap<String, super::channel_cost_recovery::DayCost>,
    pub date: NaiveDate,
    /// Всего за день: факт + оценки позиций (остановленных и «Беру на себя»), учтённых сегодня.
    pub result_usd: Decimal,
    /// Фактическая часть (закрытые сделки и коррекции разборов в этот день).
    pub final_usd: Decimal,
    /// Оценка позиций, учтённых сегодня (решение 152: стоимость монет по рынку − вложено; без цены — худший случай).
    pub provisional_usd: Decimal,
    /// Все неразобранные оценки: сделка → (сумма, день учёта).
    pub provisional: BTreeMap<String, (Decimal, NaiveDate)>,
    /// Сделки, у которых цены не было — в оценке худший случай (вся вложенная сумма).
    pub unpriced: BTreeSet<String>,
    /// Решение 770: остановленные сделки, чья сумма ждёт K валюты: в итог дня и просадку не входят, пока K нет.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub waits_k: BTreeSet<String>,
    /// Сброс общего лимита дня сегодня (решение 153); None — не сбрасывался.
    pub limit_reset: Option<LimitReset>,
    /// Общий лимит дня всей системы (решение 173: risk.max_daily_loss_total_usd — «Стоп» всей системы);
    /// None — не задан, общего стопа по убытку нет.
    pub limit: Option<LimitView>,
    /// Решение 258: итог дня по парам «площадка × тип направления» (ключ — id пары, core/day_pair.rs: «bingx:cex_dex»,
    /// «bingx:dex_cex», «bingx:cex_cex», «dex_dex»). Сделка — ровно у одной пары; сумма по парам = общий итог дня.
    pub pairs: BTreeMap<String, PairDay>,
    /// Решение 258: пара неразобранной оценки (сделка → id пары).
    pub deal_pairs: BTreeMap<String, String>,
    /// Решение 414: состояние просадки пар (слепок, баланс, пик — core/drawdown.rs) — из книги дня; на экран идёт вид
    /// PairDay.draw.
    #[serde(skip)]
    pub draw: BTreeMap<String, super::drawdown::DrawState>,
    /// Решение 414: запрошенные и ещё не снятые слепки пар (на экран — PairDay.draw_want).
    #[serde(skip)]
    pub draw_want: BTreeMap<String, super::drawdown::Want>,
    /// Решение 414: плановые затраты возврата USDT пар при последнем пересчёте (drawdown_ledger.rs pending).
    #[serde(skip)]
    pub draw_pending: BTreeMap<String, Decimal>,
    /// Решение 534: итог дня по сетям (новая база; core/daily_net.rs) — в валюте каждой сети, не складываются. Старая
    /// база — пусто (в интерфейс не уходит).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub nets: BTreeMap<String, NetDay>,
    /// Решение 534: отметки «Сбросить лимит дня» сетей сегодня (из книги дня, Book.net_resets).
    #[serde(skip)]
    pub net_resets: BTreeMap<String, LimitReset>,
}

/// Решение 534: итог дня одной сети и её лимит (risk.max_daily_loss_total_usd: вкладка сети → вся система).
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct NetDay {
    /// Валюта сети (dex.net_currency); не задана — подпись «валюта сети не задана».
    pub currency: String,
    /// Всего: факт + оценки позиций сделок сети, учтённых сегодня (в валюте сети).
    pub result_usd: Decimal,
    /// Факт закрытых сегодня сделок сети.
    pub final_usd: Decimal,
    /// Оценка позиций сделок сети, учтённых сегодня.
    pub provisional_usd: Decimal,
    /// Сброс лимита дня сети сегодня (общий «Сбросить лимит дня»); None — не сбрасывался.
    pub limit_reset: Option<LimitReset>,
    /// Лимит дня сети; None — не задан.
    pub limit: Option<LimitView>,
    /// Сеть остановлена по своему лимиту дня (причина; сетей в процессе несколько); None — нет.
    pub stopped: Option<String>,
}

/// Итог дня одной пары «площадка × тип направления» (решение 258) и её лимит.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct PairDay {
    /// Биржа пары (id); None — «DEX ↔ DEX» (один набор на все циклы).
    pub venue: Option<String>,
    /// Тип направления: cex_dex, dex_cex, cex_cex, dex_dex (settings/venue_dir.rs DirKind::key).
    pub kind: String,
    /// Подпись для человека: «BingX → DEX», «DEX → BingX», «BingX → биржа», «DEX ↔ DEX» (day_pair::label).
    pub label: String,
    /// Всего: факт + оценки позиций её сделок, учтённых сегодня.
    pub result_usd: Decimal,
    /// Факт закрытых сегодня сделок этой пары.
    pub final_usd: Decimal,
    /// Оценка позиций её сделок, учтённых сегодня.
    pub provisional_usd: Decimal,
    /// Сброс лимита дня этой пары сегодня; None — не сбрасывался.
    pub limit_reset: Option<LimitReset>,
    /// Лимит пары (risk.max_daily_loss_usd: пара → площадка → вся система); None — не задан.
    pub limit: Option<LimitView>,
    /// Пара на паузе по убытку дня (Risk.pair_paused).
    pub paused: bool,
    /// Решение 414: пара считается по просадке от пика (задан risk.drawdown_pct или risk.drawdown_max_usd); тогда
    /// `limit` (старый лимит дня) не действует и не заполняется.
    pub draw_on: bool,
    /// Решение 414: просадка от пика (слепок, пик, теоретический баланс, предел); None — слепка ещё не было или пара по
    /// старому лимиту.
    pub draw: Option<super::drawdown::DrawView>,
    /// Решение 414: новый слепок запрошен и ещё не снят (кто, когда, почему не снят).
    pub draw_want: Option<super::drawdown::Want>,
    /// Решение 414 (ревью t199, С3): пауза пары поставлена просадкой (Risk.draw_paused); false при paused — пауза
    /// старого лимита дня risk.max_daily_loss_usd (до перехода направления на просадку).
    pub draw_paused: bool,
}

impl Default for DayView {
    fn default() -> Self {
        DayView {
            channel_cost_entries: Default::default(),
            date: Utc::now().date_naive(),
            result_usd: Decimal::ZERO,
            final_usd: Decimal::ZERO,
            provisional_usd: Decimal::ZERO,
            provisional: Default::default(),
            unpriced: Default::default(),
            waits_k: Default::default(),
            limit_reset: None,
            limit: None,
            pairs: BTreeMap::new(),
            deal_pairs: BTreeMap::new(),
            draw: BTreeMap::new(),
            draw_want: BTreeMap::new(),
            draw_pending: BTreeMap::new(),
            nets: BTreeMap::new(),
            net_resets: BTreeMap::new(),
        }
    }
}

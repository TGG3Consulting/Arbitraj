//! Файл: core/risk.rs
//! Что делает: стоп-условия и управление (шаг 6 ТЗ, экран «Управление»): режим системы (старт, стоп,
//! пауза), пауза площадки после N ошибок подряд, карантин монеты, остановка по убытку за день,
//! пауза площадки при расхождении сверки (решение 221: Risk.reconcile_venues). Торговля не включается, пока не заданы
//! все настройки групп money.* и risk.* (решение 15); risk.max_errors_in_row — и у площадки продажи B (решение 118, Я-10).
//! Карантин — по адресу контракта (quarantine.rs, решение 118).
//! Лимит убытка за день — по паре «площадка × тип направления» (daily_venue_limit.rs, решение 258: пауза только этого
//! направления этой биржи — Risk.pair_paused, отдельно от пауз площадки) и общий «Стоп» (daily_limit.rs,
//! risk.max_daily_loss_total_usd; решения 53, 152, 153). Вход (can_open): пауза по убытку дня проверяется только у пары
//! этой сделки (day_pair.rs; «DEX ↔ DEX» — пауза циклов); ВСЕ ПРОЧИЕ паузы площадки (Risk.venue_paused: ошибки подряд,
//! правило, исход неизвестен, лимит вывода, сверка, человек) — на всю площадку, у обеих площадок сделки, как раньше.
//! Необязательные настройки (optional) не требуются для включения торговли. Решение 225: кто поставил паузу (софт — Risk.venue_auto / Risk.mode_auto,
//! auto_pause.rs); софтовую снимает сам бот (auto_resume.rs, day_roll.rs), человек — сбрасывает отметку.
//! Решение 230: пауза кошелька DEX от сверки (Risk.wallet_paused, wallet_pause.rs) — отказ направлениям этого кошелька.
//! Решение 249: направление биржа → биржа, запрещённое venue.cex_cex / venue.cex_cex_deny (cex_link.rs), — отказ.
//! Кто вызывает: executor.rs (перед сделкой и при ошибках), daily_limit.rs (стоп по лимиту дня), transfers.rs
//! (карантин), api (команды управления через методы Core).
//! От чего зависит: engine.rs, settings (catalog, read), view.rs, wallet_queue_gate.rs (очередь кошелька, решение 231 п. 4).
//! Решение 432: запуск/остановка по сети — Risk.chain_off (chain_run.rs): сеть направления остановлена — отказ входу.
//! Решение 414: у пары с заданными risk.drawdown_pct / risk.drawdown_max_usd лимит — просадка от пика (drawdown*.rs),
//! пауза — тем же Risk.pair_paused с отметкой Risk.draw_paused.
//! Настройки: risk.max_errors_in_row (по площадке), risk.max_daily_loss_usd (у пары сделки: пара → площадка → вся
//! система, day_pair.rs), risk.drawdown_pct, risk.drawdown_max_usd, risk.max_daily_loss_total_usd (необязательна), все
//! обязательные money.* и risk.*.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rust_decimal::Decimal;

use serde::{Deserialize, Serialize};

use crate::core::types::{Direction, VenueId};
use crate::settings::read::At;

pub use super::day_view::DayView;
use super::engine::{Core, lk};
use super::view::CoreEvent;

/// Режим системы.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Новые сделки не открываются; после запуска система в этом режиме до команды «Старт».
    Stopped,
    Running,
    /// Новые сделки не открываются, идущие доводятся до конца.
    Paused,
}

/// Состояние риска — для экрана «Управление».
#[derive(Debug, Clone, Serialize)]
pub struct Risk {
    pub mode: Mode,
    /// Почему система не в работе (кто или что остановил).
    pub reason: Option<String>,
    /// Паузы площадки (ошибки подряд, правило, исход неизвестен, лимит вывода, сверка, человек): новые сделки с её
    /// участием не начинаются. Паузы по убытку дня здесь нет (решение 258) — она по паре, Risk.pair_paused.
    pub venue_paused: HashMap<VenueId, String>,
    pub errors_in_row: HashMap<VenueId, u64>,
    /// Монеты в карантине — все их направления на паузе до ручного снятия. Ключ — адрес контракта (решение 118,
    /// quarantine.rs); в интерфейс — списком.
    #[serde(serialize_with = "super::quarantine::serialize")]
    pub quarantine: super::quarantine::Map,
    /// Итог дня (решения 53, 152, daily.rs): дата, всего, из них факт и оценка позиций; лимит дня (daily_limit.rs).
    pub day: DayView,
    /// Система остановлена именно по общему лимиту дня (daily_limit.rs); любая смена режима снимает отметку.
    pub daily_stop: bool,
    /// Решение 221: площадки, паузу которых (venue_paused) поставила сверка балансов — reconcile_pause.rs снимет её
    /// сама, когда по площадке расхождений нет. Человек или другой модуль поставил или снял паузу площадки — отметка
    /// снимается (forget_reconcile), такую паузу снимает только человек.
    #[serde(skip)]
    pub reconcile_venues: HashSet<VenueId>,
    /// Решение 667: площадка → время отметки паузы, под которой есть ещё сверка или нечитаемый баланс (circle_gate.rs keep).
    #[serde(skip)]
    pub not_only_errors: HashMap<VenueId, chrono::DateTime<chrono::Utc>>,
    /// Решение 258: пары «площадка × тип направления» на паузе по убытку дня (id пары, day_pair.rs → причина): новые
    /// сделки этого направления этой биржи не начинаются, остальные торгуют; «dex_dex» — пауза циклов DEX ↔ DEX (было
    /// cycle_paused). Снимает «Снять паузу» пары или площадки, «Сбросить лимит дня» (пара, площадка, общий), новый день.
    pub pair_paused: BTreeMap<String, String>,
    /// Решение 258: убыток пары для лимита при прошлом пересчёте — пауза ставится при переходе через лимит или при росте
    /// убытка (daily_venue_limit.rs). Новый день — с нуля.
    #[serde(skip)]
    pub loss_seen: BTreeMap<String, Decimal>,
    /// Решение 414: пары, чья пауза в pair_paused поставлена просадкой от пика (drawdown_limit.rs) — новый день её не
    /// снимает (снимет новый слепок, drawdown_snap.rs); «Снять паузу» снимает и отметку.
    pub draw_paused: BTreeSet<String>,
    /// Решение 414: просадка пары при прошлом пересчёте — повторная пауза только при росте (drawdown_limit.rs).
    #[serde(skip)]
    pub draw_seen: BTreeMap<String, Decimal>,
    /// Решение 414 (финальное ревью t199): предел, при котором замечена просадка draw_seen — его снижение тоже «рост»
    /// (пауза сразу), смена настроек других направлений замеченное не трогает.
    #[serde(skip)]
    pub draw_seen_limit: BTreeMap<String, Decimal>,
    /// Решение 225: паузы площадок, поставленные софтом (вид, когда) — их снимает сам бот (auto_resume.rs). Нет записи —
    /// пауза человека или другого модуля. «Снять паузу» человеком снимает отметку.
    pub venue_auto: HashMap<VenueId, super::auto_pause::VenueMark>,
    /// Решение 225: «Стоп» системы поставлен софтом (общий лимит дня, правило «стоп всё») — режим до него; любая смена
    /// режима (risk::set_mode) снимает отметку.
    pub mode_auto: Option<super::auto_pause::ModeMark>,
    /// Решение 231: открытые «исход неизвестен» по площадкам (outcome_open.rs) — паузу Outcome бот снимает, когда все
    /// выяснены им самим. «Снять паузу» человеком снимает учёт.
    #[serde(skip)]
    pub outcome_open: HashMap<VenueId, super::outcome_open::Open>,
    /// Решение 562 (самоснятие, судья §9): переводы, поставившие паузу «запись депозита не разобрана», по площадке
    /// получателя (deposit_unread_open.rs). Опустело — пауза DepositUnread снимается. «Снять паузу» человеком снимает
    /// учёт. Только в памяти (как пауза).
    #[serde(skip)]
    pub deposit_unread: HashMap<VenueId, super::deposit_unread_open::Open>,
    /// Решение 230: кошельки DEX на паузе от сверки балансов (id кошелька → кто и почему, wallet_pause.rs): новые
    /// сделки этим кошельком (маппинг, решение 132) не начинаются, остальные кошельки торгуют. Ставит и сама снимает
    /// сверка (reconcile_wallet.rs), вручную — «Снять паузу» кошелька.
    pub wallet_paused: BTreeMap<String, super::wallet_pause::WalletPause>,
    /// Решение 496: кошельки DEX на паузе «исход транзакции неизвестен» (ключ — wallet_pause::key; учёт —
    /// wallet_outcome.rs). Хранится отдельно от паузы сверки; в снимке для интерфейса показывается в wallet_paused
    /// поверх неё (snapshot). Только память.
    #[serde(skip)]
    pub wallet_outcome: BTreeMap<String, super::wallet_outcome::WalletOpen>,
    /// Решение 497 (W1): ошибок записи состояния кошелька подряд (ключ — wallet_pause::key; core/wallet_persist.rs).
    /// Показывается на экране «Управление» (снимок риска).
    pub wallet_persist: BTreeMap<String, u64>,
    /// Решение 432: сети, остановленные человеком (id сети → причина; chain_run.rs) — новые сделки направлений этой сети
    /// не начинаются, идущие доводятся. Одна сеть площадок DEX — всегда пусто (как раньше).
    pub chain_off: BTreeMap<String, String>,
    /// Решение 432: сети для плашки (chain_run::view, заполняет snapshot); одна сеть — пусто, кнопок по сети нет.
    pub chains: Vec<super::chain_run::ChainRun>,
    /// Решение 534: сети, остановленные своим лимитом дня (id сети → причина, та же, что в chain_off; daily_net.rs) —
    /// новый день снимает сам. Старая база и одна сеть — пусто.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub chain_daily: BTreeMap<String, String>,
    /// Решение 536: сети, остановленные правилом шлюза «стоп всё» от ошибки своей площадки DEX (id сети → площадка и
    /// причина, та же, что в chain_off; rules_stop_net.rs) — снимает auto_resume.rs проверкой подключения площадки.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub chain_rule: BTreeMap<String, (VenueId, String)>,
}

impl Default for Risk {
    fn default() -> Self {
        Risk {
            mode: Mode::Stopped,
            reason: Some("система запущена — ждёт команды «Старт»".into()),
            venue_paused: HashMap::new(),
            errors_in_row: HashMap::new(),
            quarantine: HashMap::new(),
            day: DayView::default(),
            daily_stop: false,
            reconcile_venues: HashSet::new(), not_only_errors: HashMap::new(),
            pair_paused: BTreeMap::new(),
            loss_seen: BTreeMap::new(),
            draw_paused: BTreeSet::new(),
            draw_seen: BTreeMap::new(), draw_seen_limit: BTreeMap::new(),
            venue_auto: HashMap::new(),
            mode_auto: None,
            outcome_open: HashMap::new(),
            deposit_unread: HashMap::new(),
            wallet_paused: BTreeMap::new(), wallet_outcome: BTreeMap::new(), wallet_persist: BTreeMap::new(),
            chain_off: BTreeMap::new(),
            chains: Vec::new(),
            chain_daily: BTreeMap::new(),
            chain_rule: BTreeMap::new(),
        }
    }
}

/// Публикует состояние управления в интерфейс. Ошибок нет.
pub fn publish(core: &Core) {
    let r = snapshot(core);
    if let Ok(v) = serde_json::to_value(r) {
        core.inner.live.send(CoreEvent::Control(v));
    }
}

/// Можно ли открыть новую сделку по направлению. Ошибки: текст причины.
pub fn can_open(core: &Core, d: &Direction) -> Result<(), String> {
    // Решение 230: кошелёк направления по текущему маппингу — до блокировки риска (свои замки видов и маппинга).
    can_open_as(core, d, super::dex_account::of_direction_now(core, d))
}

/// Решение 573: can_open кошельком `wallet` (X кошельков «DEX ↔ DEX» — выбранный cycle_wallets.rs). Ошибки: как can_open.
pub fn can_open_as(core: &Core, d: &Direction, wallet: Option<crate::core::types::DexAccountId>) -> Result<(), String> {
    super::risk_ready::settings_ready(core, d)?;
    // Решение 249: биржа → биржа по venue.cex_cex обеих и списку venue.cex_cex_deny биржи покупки (сразу по настройкам,
    // не дожидаясь пересборки справочника).
    super::cex_link::direction_ok(core, d)?;
    // Аудит Base/Ethereum: пауза кошелька — по паре (площадка DEX направления, кошелёк), wallet_pause::key; у DEX ↔ DEX —
    // площадка цикла. Ключ — до блокировки риска (замок видов площадок).
    let wallet_key = wallet.as_ref().and_then(|w| {
        [&d.buy_on, &d.sell_on]
            .into_iter()
            .find(|v| super::daily_venue::is_dex(core, &v.0))
            .map(|v| super::wallet_pause::key(core, v, &w.0))
    });
    // Решение 258: пара сделки (площадка × тип направления) — до блокировки риска (замок видов площадок).
    let pair = super::day_pair::of_direction(core, d);
    // Решение 231 (дополнение, п. 4): очередь кошелька остановлена — «биржа → DEX» не начинается (до замка риска).
    let queue_halt = super::wallet_queue_gate::halted_for(core, d, wallet.as_ref());
    // Решение 432: сеть направления — только когда какая-то сеть остановлена (одна сеть — None, настройки не читаются).
    let chain = super::chain_run::gate_input(core, d);
    let gate = super::circle_gate::of(core, d); // решение 667: отказы биржевой торговли круг не читает
    let r = lk(&core.inner.risk);
    if r.mode != Mode::Running && !gate.past_stop(&r) {
        // Решение 164: режим по-русски («Стоп», «Пауза»), а не внутреннее имя.
        let why = r.reason.iter().filter(|w| !w.is_empty()).map(|w| format!(" — {w}")).collect::<String>();
        return Err(format!(
            "торговля в режиме «{}»{why}",
            super::commands_control::label(r.mode)
        ));
    }
    // Решение 432: сеть направления остановлена человеком — новые сделки её направлений не начинаются.
    if let Some(why) = chain.filter(|c| !gate.past_net(&r, c)).and_then(|c| super::chain_run::refusal(&r, c)) {
        return Err(why);
    }
    for v in [&d.buy_on, &d.sell_on] {
        if let Some(why) = r.venue_paused.get(v).filter(|_| !gate.past_venue(&r, v)) {
            return Err(format!("площадка {} на паузе: {why}", v.0));
        }
    }
    // Решение 496: пауза кошелька «исход транзакции неизвестен» — старше паузы сверки.
    if let Some(o) = wallet_key.as_ref().and_then(|k| r.wallet_outcome.get(k)) {
        return Err(o.pause.refusal());
    }
    // Решение 638-2: паузу «откаты циклов подряд» читают только круги (покупка и продажа на одной площадке DEX).
    if let Some(p) = wallet_key.and_then(|k| super::wallet_causes::seen(r.wallet_paused.get(&k)?, d.buy_on == d.sell_on)) {
        return Err(p.refusal());
    }
    if let Some(why) = queue_halt {
        return Err(why);
    }
    // Решение 258: пауза по убытку дня — только у пары этой сделки (у «DEX ↔ DEX» — пауза циклов, как раньше).
    if let Some(why) = r.pair_paused.get(&pair) {
        return Err(if super::day_pair::venue_of(&pair).is_none() {
            format!("циклы {} на паузе: {why}", super::day_pair::label(&pair))
        } else {
            format!(
                "направление {} на паузе: {why}",
                super::day_pair::label(&pair)
            )
        });
    }
    if let Some(why) = gate.total(&r) {
        return Err(why);
    }
    if let Some(q) = r.quarantine.get(&super::coin_key::CoinKey::of(&d.asset)).filter(|_| !gate.past_coin()) {
        return Err(format!("{} в карантине: {}", q.label, q.reason));
    }
    Ok(())
}

/// Команда управления (интерфейс): режим системы. Возвращает: текст для журнала.
pub fn set_mode(core: &Core, mode: Mode, reason: Option<String>) -> String {
    put_mode(&mut lk(&core.inner.risk), mode, reason.clone());
    publish(core);
    format!(
        "Режим системы: {mode:?}{}",
        reason.map(|r| format!(" — {r}")).unwrap_or_default()
    )
}

/// Смена режима под замком риска (set_mode; решение 432 — и запуск/остановка сети, chain_run.rs). Принимает: состояние
/// риска, режим, причину. Ошибок нет.
pub fn put_mode(r: &mut Risk, mode: Mode, reason: Option<String>) {
    r.mode = mode;
    r.reason = reason;
    r.daily_stop = false;
    // Решение 225: режим сменили — софтовая отметка «Стоп» снята (правило «стоп всё» ставит её после этой смены).
    r.mode_auto = None;
}

/// Ошибка площадки: считает подряд; достигнут risk.max_errors_in_row — пауза площадки.
/// Возвращает: Some(текст) — площадка поставлена на паузу (для уведомления risk.stop).
pub fn on_error(core: &Core, venue: &VenueId) -> Option<String> {
    let max = core.inner.deps.settings.integer(
        "risk.max_errors_in_row",
        At {
            venue: Some(&venue.0),
            coin: None,
        },
    );
    let text = {
        let mut r = lk(&core.inner.risk);
        let n = r.errors_in_row.entry(venue.clone()).or_default();
        *n += 1;
        let n = *n;
        match max {
            Ok(m) if n >= m => {
                let t = format!("{n} ошибок подряд — предел {m}");
                let now = chrono::Utc::now();
                super::auto_pause::pause_venue(
                    &mut r,
                    venue,
                    t.clone(),
                    super::auto_pause::Kind::Errors,
                    now,
                );
                Some(t)
            }
            _ => None,
        }
    };
    publish(core);
    text
}

/// Успешная операция площадки — счётчик ошибок подряд обнуляется.
pub fn on_ok(core: &Core, venue: &VenueId) {
    lk(&core.inner.risk).errors_in_row.remove(venue);
}

/// Снять паузу площадки (интерфейс): все её паузы, в том числе паузы её пар по убытку дня. Ошибок нет.
pub fn resume_venue(core: &Core, venue: &VenueId) {
    let pairs = super::day_pair::of_venue(core, &venue.0);
    let mut r = lk(&core.inner.risk);
    r.venue_paused.remove(venue);
    // Решение 221: паузу снял человек — отметка сверки снята.
    forget_reconcile(&mut r, venue);
    r.errors_in_row.remove(venue);
    // Решения 173, 258: паузы её пар по убытку дня тоже сняты; новая — только если убыток пары вырастет.
    let mut draw = false;
    for p in &pairs {
        r.pair_paused.remove(p);
        // Решение 414: пауза по просадке — тоже; новая — только если просадка вырастет.
        draw |= r.draw_paused.remove(p);
    }
    // Решение 225: паузу снял человек — софтовая отметка снята.
    r.venue_auto.remove(venue);
    // Решение 231: учёт «исход неизвестен» площадки — тоже (человек проверил сам).
    r.outcome_open.remove(venue);
    // Решение 562: учёт переводов паузы «запись депозита не разобрана» — тоже.
    super::deposit_unread_open::forget(&mut r, venue);
    drop(r);
    publish(core);
    // Решение 414 (ревью t199, мелкое 6): снятая пауза по просадке — в учёт (перезапуск её не вернёт).
    if draw {
        super::drawdown_limit::persist(core);
    }
}

/// Решение 258: снять паузу одной пары «площадка × тип направления» по убытку дня (интерфейс, Telegram); паузы
/// площадки и других пар не трогает; новая — только если убыток пары вырастет. Принимает: ядро, id пары.
/// Возвращает: true — пауза была. Ошибок нет.
pub fn resume_pair(core: &Core, pair: &str) -> bool {
    let (was, draw) = {
        let mut r = lk(&core.inner.risk);
        // Решение 414: пауза по просадке — тоже; новая — только если просадка вырастет.
        let draw = r.draw_paused.remove(pair);
        (r.pair_paused.remove(pair).is_some(), draw)
    };
    publish(core);
    // Решение 414 (ревью t199, мелкое 6): снятая пауза по просадке — в учёт (перезапуск её не вернёт).
    if draw {
        super::drawdown_limit::persist(core);
    }
    was
}

/// Решение 221: паузу площадки поставил или снял не сверка (человек, другой модуль) — отметка «паузу поставила
/// сверка» снимается, автоснятия нет. Вызывать под блокировкой риска. Принимает: состояние риска, площадку.
/// Возвращает: true — отметка стояла (пауза площадки была от сверки). Ошибок нет.
pub fn forget_reconcile(r: &mut Risk, venue: &VenueId) -> bool {
    r.reconcile_venues.remove(venue)
}

// Проверка дневного лимита убытка и «Сбросить лимит дня» — core/daily_limit.rs (решения 53, 152, 153).

/// Состояние для экрана «Управление»; лимиты дня — по текущим настройкам (daily_limit::view, daily_venue_limit::view).
pub fn snapshot(core: &Core) -> Risk {
    let mut r = lk(&core.inner.risk).clone();
    // Решение 496: пауза кошелька «исход неизвестен» — в копии для интерфейса поверх паузы сверки (старший вид).
    let outcome: Vec<_> = r
        .wallet_outcome
        .iter()
        .map(|(k, o)| (k.clone(), o.pause.clone()))
        .collect();
    r.wallet_paused.extend(outcome);
    r.day.limit = super::daily_limit::view(core, &r.day);
    let date = r.day.date;
    let mut draw = BTreeMap::new();
    for p in r.day.pairs.keys() {
        if super::drawdown_cfg::active(core, p) {
            draw.insert(p.clone(), super::drawdown_limit::view_of(core, p, &r.day));
        }
    }
    for (p, x) in r.day.pairs.iter_mut() {
        // Решение 414: пара по просадке от пика — старый лимит дня не действует; иначе — как раньше (решение 258).
        match draw.remove(p) {
            Some(v) => {
                x.draw_on = true;
                x.limit = None;
                x.draw = v;
            }
            None => {
                x.draw_on = false;
                x.draw = None;
                x.limit = super::daily_venue_limit::view(core, p, x, date);
            }
        }
        x.draw_want = r.day.draw_want.get(p).cloned();
        x.paused = r.pair_paused.contains_key(p);
        x.draw_paused = r.draw_paused.contains(p);
    }
    // Решение 432: сети для плашки (одна сеть — пусто).
    r.chains = super::chain_run::view(&r, &super::chain_run::chains(core));
    // Решение 536: выключенная сеть — строка «выключена» (новая база; старая — как раньше).
    super::net_off::mark_view(core, &mut r.chains);
    // Решение 534: итог дня по сетям (новая база; старая — пусто).
    super::daily_net::refresh(core, &mut r);
    r
}

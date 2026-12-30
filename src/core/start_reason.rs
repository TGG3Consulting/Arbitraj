//! Файл: core/start_reason.rs
//! Что делает: решение 147 — точная причина, почему прошедший расчёт кандидат не стал сделкой на входе исполнителя
//! (executor::accepted): направление больше не торгуемо (NotTradable) — что именно у монеты в справочнике в момент
//! старта; по монете уже идёт другое действие (Busy) — какое, если его видно по учёту сделок. Раньше эти отказы были
//! молчаливыми (живой случай: ETH bingx → bsc_dex 04.11.2026 15:08:41 UTC — расчёт «прошёл», сделки нет, причины нигде).
//! Причина уходит в строку «Кандидатов» (поле start) и журнал core.start_refused (candidates.rs).
//! Аудит 28.11.2026 (Base/Ethereum): тексты исключений — со словами сети направления и тикера её расчётной монеты
//! (Words; not_tradable_in), прежний not_tradable — со словами BSC / USDT.
//! Кто вызывает: core/executor.rs (accepted), тесты.
//! От чего зависит: registry.rs (CoinEntry, Presence, Exclusion), deal.rs, coin_key.rs, core/types, chain.rs,
//! settlement_market.rs (ticker).
//! Настройки: нет.

use crate::core::types::{BlockReason, Cash, Direction, VenueId};

use super::coin_key::CoinKey;
use super::deal::Deal;
use super::engine::Core;
use super::registry::{CoinEntry, Exclusion, PairSide, Presence};

/// Слова текстов исключений: сеть площадки и тикер её расчётной монеты (аудит 28.11.2026: раньше всегда «BSC» и «USDT»).
#[derive(Debug, Clone, PartialEq)]
pub struct Words {
    pub net: String,
    pub quote: String,
}

impl Words {
    /// Прежние слова (сеть по умолчанию BSC, USDT) — тексты как до аудита. Ошибок нет.
    pub fn legacy() -> Self {
        Words {
            net: "BSC".into(),
            quote: "USDT".into(),
        }
    }

    /// Что делает: слова для направления: монета сети по умолчанию — прежние; другой сети — id сети (dex.chain) и
    /// venue.quote_asset площадки DEX этой сети (USDC на Base). Не прочитать — прежнее слово. Принимает: ядро,
    /// направление. Ошибок нет.
    /// Решение 531/532: монета без сети в новой базе — «сеть не указана» (net_word), не «BSC».
    pub fn of(core: &Core, d: &Direction) -> Self {
        let mut w = Self::legacy();
        if d.asset.chain.is_none() && core.inner.deps.settings.legacy_base() {
            return w;
        }
        w.net = net_word(core, &d.asset);
        if let Ok(q) = super::chain::dex_of_asset(core, &d.asset)
            .and_then(|dex| super::settlement_market::ticker(core, &dex))
        {
            w.quote = q;
        }
        w
    }
}

/// Что делает: слово сети монеты в текстах (решение 531): своя сеть (Asset.chain); без сети — в старой базе «BSC»
/// (записи без сети — bsc, решение 516 п. 9), в новой — решение 532: сети по умолчанию нет — «сеть не указана».
/// Принимает: ядро, монету. Возвращает: слово. Ошибок нет.
pub fn net_word(core: &Core, a: &crate::core::types::Asset) -> String {
    match &a.chain {
        Some(c) => c.0.clone(),
        None if core.inner.deps.settings.legacy_base() => "BSC".into(),
        None => "сеть не указана".into(),
    }
}

/// Почему направление не торгуемо в момент старта — со словами сети и расчётной монеты направления (Words::of).
/// Принимает: ядро, запись монеты, направление. Возвращает: текст причины. Ошибок нет.
pub fn not_tradable_in(core: &Core, entry: Option<&CoinEntry>, d: &Direction) -> String {
    not_tradable_with(entry, d, &Words::of(core, d))
}

/// Почему направление не торгуемо в момент старта. Принимает: запись монеты в рабочем справочнике (None — монеты в
/// нём нет), направление. Возвращает: текст причины (первая найденная; порядок — как в CoinEntry::directions). Ошибок нет.
/// Слова — прежние (Words::legacy); со словами сети направления — not_tradable_in.
pub fn not_tradable(entry: Option<&CoinEntry>, d: &Direction) -> String {
    not_tradable_with(entry, d, &Words::legacy())
}

fn not_tradable_with(entry: Option<&CoinEntry>, d: &Direction, w: &Words) -> String {
    let Some(c) = entry else {
        return "монеты нет в рабочем справочнике (ушла из справочника за время расчёта)".into();
    };
    if let Some(b) = &c.block {
        if c.waits_check() {
            let why = c
                .wait
                .as_deref()
                .unwrap_or("причина ожидания от DEX не сообщена");
            return format!("налоги не проверены: {why}");
        }
        return format!("в чёрном списке: {}", block_text(&b.reason));
    }
    if let Some(p) = &c.problem {
        return format!("монету нельзя оценить: {p}");
    }
    let a = side(c, (&d.buy_on, &d.buy_cash), "покупки", w, |p, pair| {
        [
            (pair.can_buy, "нельзя купить через API"),
            (p.can_send, "закрыт вывод"),
        ]
    });
    if let Some(why) = a {
        return why;
    }
    let b = side(c, (&d.sell_on, &d.sell_cash), "продажи", w, |p, pair| {
        [
            (p.can_receive, "закрыт ввод (депозит)"),
            (pair.can_sell, "нельзя продать через API"),
        ]
    });
    if let Some(why) = b {
        return why;
    }
    if let (Some(why), Some(pa), Some(pb)) = (&c.cex_cex, c.at(&d.buy_on), c.at(&d.sell_on))
        && pa.info.is_some()
        && pb.info.is_some()
    {
        return format!("биржа ↔ биржа не строится: {why}");
    }
    "направления нет среди рабочих направлений монеты (причина в справочнике не найдена)".into()
}

/// Сторона направления: монеты на площадке нет, присутствие исключено (его исключения), закрыта пара направления (решение 770) или нет
/// нужной роли. Принимает: монету, площадку и валюту пары, «покупки»/«продажи», роли (флаг, текст при false). Возвращает: причину; None — сторона годна.
fn side(
    c: &CoinEntry,
    (venue, cash): (&VenueId, &Cash),
    role: &str,
    w: &Words,
    flags: impl Fn(&Presence, &PairSide) -> [(bool, &'static str); 2],
) -> Option<String> {
    let Some(p) = c.presence.iter().find(|p| &p.venue == venue) else {
        return Some(format!("на площадке {role} {} монеты нет", venue.0));
    };
    if !p.excluded.is_empty() {
        let ex: Vec<String> = p.excluded.iter().map(|e| exclusion_text(e, w)).collect();
        return Some(format!(
            "на площадке {role} {} монета исключена: {}",
            venue.0,
            ex.join("; ")
        ));
    }
    // Решение 770: причина пары направления; без списка валют пара одна и своей причины отдельно от монеты не имеет.
    let name = if let Cash::Named(t) = cash { t.to_string() } else { "основной валюте биржи".into() };
    let Some(pair) = p.pair(cash) else {
        return Some(format!("на площадке {role} {} нет пары к {name}", venue.0));
    };
    if !pair.excluded.is_empty() {
        let ex: Vec<String> = pair.excluded.iter().map(|e| exclusion_text(e, w)).collect();
        return Some(format!("на площадке {role} {} пара к {name} закрыта: {}", venue.0, ex.join("; ")));
    }
    let off: Vec<&str> = flags(p, &pair)
        .iter()
        .filter(|(ok, _)| !ok)
        .map(|(_, t)| *t)
        .collect();
    (!off.is_empty()).then(|| format!("на площадке {role} {}: {}", venue.0, off.join(", ")))
}

/// Текст причины чёрного списка. Ошибок нет.
fn block_text(r: &BlockReason) -> String {
    match r {
        BlockReason::NotChecked => "налоги не проверены".into(),
        BlockReason::CheckFailed { reason } => format!("проверка налогов не прошла: {reason}"),
        BlockReason::TaxAboveLimit { tax, pct, limit } => {
            format!("налог {tax:?} {pct}% выше порога {limit}%")
        }
        BlockReason::Manual { note } => match note {
            Some(n) => format!("ручной чёрный список — {n}"),
            None => "ручной чёрный список (без заметки)".into(),
        },
    }
}

/// Текст исключения присутствия монеты на площадке. Принимает: исключение, слова сети и расчётной монеты. Ошибок нет.
fn exclusion_text(e: &Exclusion, w: &Words) -> String {
    match e {
        Exclusion::NoBscNetwork => format!("нет сети {}", w.net),
        Exclusion::NoContract => "биржа не сообщила адрес контракта".into(),
        Exclusion::NoSpotBook => {
            "стакан не пришёл (пары нет в справочнике пар или подписка не ответила)".into()
        }
        Exclusion::PairNotTrading(s) => format!("пара не торгуется (статус {s})"),
        Exclusion::PairsStale(why) => format!("справочнику пар верить нельзя: {why}"),
        Exclusion::NoApiTrading => "через API нельзя ни купить, ни продать".into(),
        Exclusion::OrderTypeNotAccepted(why) => format!("биржа не примет наш ордер на паре: {why}"),
        Exclusion::NoUsdtAddress => format!("не известен адрес {} в {}", w.quote, w.net),
        Exclusion::NoUsdtPool => format!("нет пула с {}", w.quote),
        Exclusion::NoSettlementToken(why) => {
            format!("расчётный токен сети площадки DEX не подтверждён: {why}")
        }
        Exclusion::PoolsLoading => "состояние пулов ещё не прочитано".into(),
        Exclusion::PoolsExcluded(r) => format!("все пулы исключены: {}", r.join("; ")),
        Exclusion::IntermediateNotConfigured(why) => {
            format!("промежуточные монеты не настроены: {why}")
        }
        Exclusion::TickerConflict(t) => {
            format!("у адреса на бирже несколько тикеров, выбрать нельзя: {t}")
        }
        Exclusion::NativeVsToken(t) => {
            format!("нативная монета и токен обёртки — разные активы: {t}")
        }
        Exclusion::NoChannel(why) => format!("стакан не подписан: {why}"),
        Exclusion::NotInList(t) => format!("{t} убрана из списка валют биржи (venue.quote_list)"),
    }
}

/// Почему по монете занято (замок «одна сделка на монету», решение 118). Открытая сделка по монете в учёте — её id,
/// направление и шаг; нет — общая фраза (замок держит предпроверка другого направления до открытия сделки, цикл
/// DEX ↔ DEX или ручное действие «Продать сейчас» / «Вернуть боту»). Принимает: сделки учёта, направление. Ошибок нет.
pub fn busy<'a>(deals: impl Iterator<Item = &'a Deal>, d: &Direction) -> String {
    let key = CoinKey::of(&d.asset);
    let open = deals
        .filter(|x| x.is_open() && CoinKey::of(&x.direction.asset) == key)
        .max_by_key(|x| x.started_at);
    match open {
        Some(x) if x.direction.buy_on == x.direction.sell_on => format!(
            "по монете идёт цикл DEX ↔ DEX: сделка {} (шаг {:?})",
            x.id, x.step
        ),
        Some(x) => format!(
            "по монете идёт другая сделка {} ({} → {}, шаг {:?})",
            x.id, x.direction.buy_on.0, x.direction.sell_on.0, x.step
        ),
        None => "по монете идёт другое действие: предпроверка сделки другого направления, цикл DEX ↔ DEX или ручное \
                 действие («Продать сейчас», «Вернуть боту»)"
            .into(),
    }
}

//! Файл: core/day_pair.rs
//! Что делает: решение 258 (Тигран 12.11.2026: «Binance DEX и DEX Binance — это тоже разные направления. Их нужно
//! разбить. У каждого свой лимит. И так для всех бирж»; «Каждое направление имеет свой лимит. Все.») — «пара» итога дня
//! и дневного лимита убытка: площадка × тип направления. Правило — то же, что у настроек денег решения 242
//! (core/venue_dir.rs rule; одна функция): биржа → DEX — биржа · cex_dex; DEX → биржа — биржа · dex_cex; биржа → биржа —
//! биржа ПОКУПКИ · cex_cex (Тигран: «лимит распространяется только на биржу в момент покупки, в обратную сторону он не
//! считается»); DEX ↔ DEX — «dex_dex». Аудит Base/Ethereum 28.11.2026 (core/day_pair_cycle.rs): у направления с площадкой
//! DEX другой сети — пара с сетью («bingx:dex_cex@base», «dex_dex@base»), у сети по умолчанию — как раньше. id пары без
//! сети — как id области настроек VenueDir (settings/venue_dir.rs id: «bingx:cex_dex»). Площадка без записи в реестре шлюза (вид неизвестен)
//! считается биржей (как раньше в учёте дня).
//! Лимит пары — risk.max_daily_loss_usd: значение пары → значение площадки → вся система (порядок решения 242,
//! Store::decimal_dir). Площадка второго шага — биржа пары; у «DEX ↔ DEX» — площадка DEX сети пары
//! (day_pair_cycle::dex); значение пары циклов — общая область «dex_dex» (один набор на все циклы, Тигран 09.11).
//! Кто вызывает: daily_venue.rs (учёт дня), daily_venue_limit.rs, daily_limit.rs, daily_migrate.rs, daily_load.rs,
//! daily_commit.rs, day_roll.rs, risk.rs, risk_ready.rs, commands.rs, commands_control.rs, notify (меню),
//! report (rows_text.rs, cap_limits.rs).
//! От чего зависит: core/venue_dir.rs (rule), settings/venue_dir.rs (id, разбор), daily_venue.rs (is_dex),
//! notify/human.rs (имя площадки), day_pair_cycle.rs (сеть в id пары).
//! Настройки: risk.max_daily_loss_usd (max, is_set).

use rust_decimal::Decimal;

use crate::core::types::{Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::GatewayError;
use crate::settings::read::At;
use crate::settings::venue_dir::{DirKind, VenueDir, id, parse_id};

use super::engine::Core;

/// Имя настройки дневного лимита пары.
pub const SETTING: &str = "risk.max_daily_loss_usd";

/// Что делает: пара направления по видам площадок (`dex` — площадка DEX; остальное — биржа). Принимает: направление,
/// признак DEX. Возвращает: id пары; у циклов — «dex_dex» без сети (сеть знает of_direction, подписи — та же «DEX ↔ DEX»).
/// Ошибок нет.
pub fn of_kinds(d: &Direction, dex: impl Fn(&str) -> bool) -> String {
    let k = |v: &str| {
        if dex(v) {
            VenueKind::Dex
        } else {
            VenueKind::Cex
        }
    };
    // rule с известными видами всегда даёт пару (None — только при неизвестном виде, здесь его нет).
    super::venue_dir::rule(d, Some(k(&d.buy_on.0)), Some(k(&d.sell_on.0)))
        .map_or_else(String::new, |vd| id(vd.venue, vd.kind))
}

/// Пара направления по видам площадок реестра шлюза; у направления с площадкой DEX другой сети — с сетью
/// («mexc:dex_cex@base», «dex_dex@base»; day_pair_cycle.rs). Принимает: ядро, направление. Ошибок нет.
pub fn of_direction(core: &Core, d: &Direction) -> String {
    let p = of_kinds(d, |v| super::daily_venue::is_dex(core, v));
    let dex = [&d.buy_on, &d.sell_on]
        .into_iter()
        .find(|v| super::daily_venue::is_dex(core, &v.0));
    match (kind_of(&p), dex) {
        (Some(k), Some(v)) => {
            super::day_pair_cycle::with_chain(p, k, super::day_pair_cycle::tag(core, v).as_ref())
        }
        // Решение 534: в новой базе «биржа → биржа» — пара своей сети (сеть монеты, решение 533): итог и лимиты сетей
        // не смешиваются. Старая база — без сети, как раньше.
        (Some(DirKind::CexCex), None) if super::net_limits::on(core) => {
            super::day_pair_cycle::with_net(p, d.asset.chain.as_ref())
        }
        _ => p,
    }
}

/// Разбор id пары: (биржа — None у циклов, тип). Сеть («@сеть», day_pair_cycle.rs) отбрасывается — остальное как id
/// области настроек (parse_id). Решение 534: «биржа → биржа» с сетью — пара новой базы (в старой такого id не бывает).
/// Ошибок нет.
fn parse(p: &str) -> Option<(Option<&str>, DirKind)> {
    parse_id(super::day_pair_cycle::split(p).0)
}

/// Область настроек пары (без сети: значение одно на все сети — «mexc:dex_cex», «dex_dex»). Принимает: id пары.
/// Ошибок нет.
pub fn venue_dir(p: &str) -> Option<VenueDir<'_>> {
    parse(p).map(|(venue, kind)| VenueDir {
        venue: venue.unwrap_or(""),
        kind,
    })
}

/// Это id пары (а не площадки). Ошибок нет.
pub fn is_pair(p: &str) -> bool {
    parse(p).is_some()
}

/// Биржа пары (None — «DEX ↔ DEX» или не пара). Ошибок нет.
pub fn venue_of(p: &str) -> Option<&str> {
    parse(p).and_then(|(v, _)| v)
}

/// Тип направления пары. Ошибок нет.
pub fn kind_of(p: &str) -> Option<DirKind> {
    parse(p).map(|(_, k)| k)
}

/// Подпись пары для человека: «BingX → DEX», «DEX → BingX», «BingX → биржа», «DEX ↔ DEX» («DEX ↔ DEX (base)» у циклов
/// другой сети). Не пара — имя площадки. Ошибок нет.
pub fn label(p: &str) -> String {
    let n = crate::notify::human::venue;
    let base = match parse(p) {
        Some((Some(v), DirKind::CexToDex)) => format!("{} → DEX", n(v)),
        Some((Some(v), DirKind::DexToCex)) => format!("DEX → {}", n(v)),
        Some((Some(v), DirKind::CexCex)) => format!("{} → биржа", n(v)),
        Some((_, DirKind::DexDex)) => "DEX ↔ DEX".into(),
        _ => return n(p),
    };
    // Аудит Base/Ethereum: пара другой сети — с сетью («DEX → MEXC (base)»).
    match super::day_pair_cycle::chain_of(p) {
        Some(c) => format!("{base} ({c})"),
        None => base,
    }
}

/// Пары площадки: у биржи — три (биржа → DEX, DEX → биржа, биржа → биржа), у DEX — «DEX ↔ DEX» её сети.
/// Принимает: ядро, id площадки. Ошибок нет.
pub fn of_venue(core: &Core, v: &str) -> Vec<String> {
    use super::day_pair_cycle::{tag, with_chain};
    if super::daily_venue::is_dex(core, v) {
        let c = tag(core, &VenueId(v.to_string()));
        return vec![with_chain(
            id(v, DirKind::DexDex),
            DirKind::DexDex,
            c.as_ref(),
        )];
    }
    // Решение 534: в новой базе пары биржи — только по сетям (пары без сети нет; «биржа → биржа» — у каждой сети своя).
    if super::net_limits::on(core) {
        let mut out = Vec::new();
        for c in super::day_pair_cycle::other_chains(core) {
            for k in [DirKind::CexToDex, DirKind::DexToCex, DirKind::CexCex] {
                out.push(super::day_pair_cycle::with_net(id(v, k), Some(&c)));
            }
        }
        return out;
    }
    let mut out: Vec<String> = [DirKind::CexToDex, DirKind::DexToCex, DirKind::CexCex]
        .into_iter()
        .map(|k| id(v, k))
        .collect();
    // Аудит Base/Ethereum: биржа ↔ DEX другой сети — свои пары.
    for c in super::day_pair_cycle::other_chains(core) {
        for k in [DirKind::CexToDex, DirKind::DexToCex] {
            out.push(with_chain(id(v, k), k, Some(&c)));
        }
    }
    out
}

/// Все пары реестра шлюза (биржи — по три и пары с DEX других сетей, DEX — «DEX ↔ DEX» своей сети). Ошибок нет.
pub fn all(core: &Core) -> Vec<String> {
    let kinds = super::engine::rd(&core.inner.kinds).clone();
    let mut out: Vec<String> = Vec::new();
    for (v, _) in &kinds {
        for p in of_venue(core, &v.0) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Площадка пары: биржа пары; у «DEX ↔ DEX» — площадка DEX сети пары (второй шаг чтения лимита, журнал и
/// уведомления; day_pair_cycle::dex). Ошибок нет.
pub fn venue_or_dex(core: &Core, p: &str) -> Option<String> {
    match venue_of(p) {
        Some(v) => Some(v.to_string()),
        None if is_pair(p) => {
            super::day_pair_cycle::dex(core, super::day_pair_cycle::chain_of(p)).map(|v| v.0)
        }
        None => None,
    }
}

/// Что делает: лимит убытка дня пары — значение пары → площадки → (решение 534, новая база: вкладка сети пары) → вся
/// система (Store::decimal_net; старая база — ровно decimal_dir). Принимает: ядро, id пары. Ошибки: NotConfigured — не
/// задан нигде; Internal — неверный вид.
pub fn max(core: &Core, p: &str) -> Result<Decimal, GatewayError> {
    let v = venue_or_dex(core, p);
    let vd = venue_dir(p);
    let at = At {
        venue: v.as_deref(),
        coin: None,
    };
    core.inner
        .deps
        .settings
        .decimal_net(SETTING, vd, at, || super::net_limits::of_pair(core, p))
}

/// Задан ли лимит пары (в том же порядке, что max). Принимает: ядро, id пары. Ошибок нет.
pub fn is_set(core: &Core, p: &str) -> bool {
    let v = venue_or_dex(core, p);
    let vd = venue_dir(p);
    core.inner
        .deps
        .settings
        .resolve_net(SETTING, vd, v.as_deref(), || {
            super::net_limits::of_pair(core, p)
        })
        .is_some()
}

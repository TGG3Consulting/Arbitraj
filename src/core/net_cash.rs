//! Файл: core/net_cash.rs
//! Что делает: валюта сети в ядре (решение 530, шаг 5 плана сетей; решение 516 п. 4) — вместо зашитой валюты учёта
//! (бывший evm_profiles::LEDGER_QUOTE). Сеть = площадка DEX (core/chain.rs); валюта — её dex.net_currency
//! (settings/net_currency.rs). Сеть денег направления — cash_chain.rs (сторона DEX — сеть монеты; биржа ↔ биржа —
//! сеть монеты, у сделки — of_deal: Deal.cash_net, cex_net.rs, решения 533, 770). Ни одна сеть не особенная: списков сетей и валют нет.
//! Не задана — бот этой сети не торгует: ворота направления (gate) отказывают с причиной и один раз за запуск шлют
//! net.currency_unset в Telegram; другие сети работают. venue.quote_asset площадки направления ≠ валюте сети — отказ
//! (конвертаций нет, решение 516).
//! Кто вызывает: dirctx.rs (gate), cycle_plan.rs, cycle_dry.rs и все бывшие места LEDGER_QUOTE ядра.
//! От чего зависит: chain.rs (dexes, dex_of), cash_chain.rs (сеть денег), settings/net_currency.rs, engine.rs.
//! Настройки: dex.net_currency [площадка DEX] — только чтение.

use crate::core::types::{ChainId, Direction, VenueId};
use crate::settings::net_currency;
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, lk};

/// Что делает: площадка DEX сети `tag` (None — сеть по умолчанию). Площадок DEX в реестре шлюза нет (процесс без
/// адаптера DEX, ядро на записанных данных) — сеть задаётся своей вкладкой настроек: площадка с dex.net_currency
/// (сеть `tag` — с её dex.chain); такая площадка должна быть одна. Принимает: ядро, сеть.
/// Ошибки: как у chain::dex_of; без реестра — площадки с валютой сети нет или их несколько; новая база и сеть не
/// указана (решение 532, chain_rec::no_net).
pub fn dex_of_tag(core: &Core, tag: Option<&ChainId>) -> Result<VenueId, String> {
    let s = &core.inner.deps.settings;
    let dex = super::chain::dexes(core);
    if !dex.is_empty() {
        return super::chain::dex_of(s, &dex, tag);
    }
    // Решение 532: новая база — валюты «сети по умолчанию» нет, запись без сети не берёт единственную вкладку молча.
    if tag.is_none() && !super::chain_rec::legacy(s) {
        return Err(super::chain_rec::no_net());
    }
    let mut own: Vec<VenueId> = s
        .all()
        .into_iter()
        .filter_map(|(n, sc, _)| match sc {
            crate::settings::scope::Scope::Venue(v) if n == net_currency::KEY => Some(VenueId(v)),
            _ => None,
        })
        .filter(|v| tag.is_none_or(|c| super::chain::chain_at(s, v).is_ok_and(|x| &x == c)))
        .collect();
    own.sort_by(|a, b| a.0.cmp(&b.0));
    own.dedup();
    match own.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(
            "площадок DEX нет — валюта сети не задана ни у одной сети (dex.net_currency)".into(),
        ),
        _ => Err(format!(
            "площадок DEX в реестре нет, а валюта сети задана у нескольких ({}) — сеть не выбрать",
            own.iter()
                .map(|v| v.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Что делает: валюта сети `tag`. Принимает: ядро, сеть (None — сеть по умолчанию). Возвращает: тикер.
/// Ошибки: сети нет (chain::dex_of) или валюта не задана.
pub fn of_tag(core: &Core, tag: Option<&ChainId>) -> Result<String, String> {
    let dex = dex_of_tag(core, tag)?;
    net_currency::of(&core.inner.deps.settings, &dex.0)
}

/// Что делает: валюта сети площадки: у DEX — своя; у биржи (решение 533): старая база — валюта сети по умолчанию (как
/// раньше), новая — её venue.quote_asset, если это валюта сети процесса (cex_net::cash_of; своей вкладки сети у биржи
/// нет). Принимает: ядро, площадку. Ошибки: как у of_tag / cex_net::cash_of.
pub fn of_venue(core: &Core, v: &VenueId) -> Result<String, String> {
    // Своя валюта есть только у площадки DEX (настройка .dex_venue()); заданная — площадка DEX, даже вне реестра.
    let own = net_currency::of(&core.inner.deps.settings, &v.0);
    if own.is_ok() || super::daily_venue::is_dex(core, &v.0) {
        return own;
    }
    if super::chain_rec::legacy(&core.inner.deps.settings) {
        return of_tag(core, None);
    }
    super::cex_net::cash_of(core, v)
}

/// Что делает: валюта сети направления (сеть денег — cash_chain::of_dir). Принимает: ядро, направление.
/// Ошибки: как у of_tag и cash_chain::of_dir.
pub fn of_dir(core: &Core, d: &Direction) -> Result<String, String> {
    of_tag(core, super::cash_chain::of_dir(core, d)?.as_ref())
}

/// Что делает: валюта денег сделки на площадке `at` (решение 770): DEX — её валюта сети; биржа — валюта сети денег сделки
/// (cash_chain::of_deal), а не сети по умолчанию, как у of_venue на старой базе.
/// Принимает: ядро, сделку, площадку. Ошибки: как у of_venue и of_tag.
pub fn of_deal(core: &Core, d: &Deal, at: &VenueId) -> Result<String, String> {
    if super::daily_venue::is_dex(core, &at.0) {
        return of_venue(core, at);
    }
    of_tag(core, super::cash_chain::of_deal(core, d)?.as_ref())
}

/// Что делает: ворота направления — валюта сети задана и совпадает с валютой площадок (venue.quote_asset `quote`).
/// Не задана — одно уведомление net.currency_unset на сеть за запуск. Принимает: ядро, направление, сеть его денег
/// (cash_chain::of_dir, у идущей сделки — of_deal), валюту площадок. Возвращает: валюту сети. Ошибки: текст причины
/// отказа; биржа ↔ биржа (решение 770, С7) — в какой сети какая валюта не принимается.
pub fn gate(core: &Core, d: &Direction, tag: Option<&ChainId>, quote: &str) -> Result<String, String> {
    let dex = dex_of_tag(core, tag)?;
    let net = of_cycle(core, &dex)?;
    if net != quote {
        let is_dex = |v: &VenueId| super::daily_venue::is_dex(core, &v.0);
        if let Some(c) = tag
            && !is_dex(&d.buy_on)
            && !is_dex(&d.sell_on)
        {
            return Err(format!(
                "биржа ↔ биржа, сеть {c}: {quote} не принимается — деньги сделки идут по сети монеты, валюта этой сети {net}; \
                 конвертаций нет (решения 516, 770)"
            ));
        }
        return Err(format!(
            "валюта площадок {quote} ≠ валюте сети {net} ({}) — конвертаций нет (решения 516, 530)",
            dex.0
        ));
    }
    Ok(net)
}

/// Что делает: валюта сети денег направления, у биржи которого задан список валют (решение 770): валюты пар с ней не сверяются — как вернётся выручка,
/// решает маршрут (cash_route.rs). Не задана — уведомление (как gate). Принимает: ядро, сеть. Ошибки: текст причины.
pub fn of_route(core: &Core, tag: Option<&ChainId>) -> Result<String, String> {
    of_cycle(core, &dex_of_tag(core, tag)?)
}

/// Что делает: валюта сети площадки DEX для цикла DEX ↔ DEX; не задана — уведомление (как gate).
/// Принимает: ядро, площадку DEX. Ошибки: текст причины.
pub fn of_cycle(core: &Core, dex: &VenueId) -> Result<String, String> {
    net_currency::of(&core.inner.deps.settings, &dex.0).inspect_err(|_| warn_unset(core, dex))
}

/// Что делает: одно уведомление «валюта сети не задана» за запуск на сеть (журнал + Telegram), фоном.
/// Принимает: ядро, площадку DEX. Ошибок нет; вне рантайма tokio — без отправки (отказ остаётся).
fn warn_unset(core: &Core, dex: &VenueId) {
    if !lk(&core.inner.net_cash_warned).insert(dex.clone()) {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let core = core.clone();
    let dex = dex.clone();
    rt.spawn(async move {
        let t = net_currency::unset(&dex.0);
        let deps = &core.inner.deps;
        deps.log(Level::Warn, "core.net_cash", Some(&dex.0), &t, None)
            .await;
        let tg = crate::notify::human::Msg::new(
            crate::notify::human::STOP,
            "Не задана валюта сети — сеть не торгует",
        )
        .line(t)
        .todo("задать dex.net_currency на вкладке сети")
        .render();
        deps.notify("net.currency_unset", Some(&dex.0), &tg).await;
    });
}

/// Что делает: подпись валюты сети направления для текстов (хронология, журнал): валюта сети, не задана — «валюта сети
/// не задана». Принимает: ядро, направление. Ошибок нет.
pub fn label_dir(core: &Core, d: &Direction) -> String {
    of_dir(core, d).unwrap_or_else(|_| UNSET_LABEL.into())
}

/// Что делает: подпись валюты сети площадки для текстов (как label_dir). Принимает: ядро, площадку. Ошибок нет.
pub fn label_venue(core: &Core, v: &VenueId) -> String {
    of_venue(core, v).unwrap_or_else(|_| UNSET_LABEL.into())
}

/// Что делает: подпись валюты денег сделки на площадке (of_deal). Принимает: ядро, сделку, площадку. Ошибок нет.
pub fn label_deal(core: &Core, d: &Deal, at: &VenueId) -> String {
    of_deal(core, d, at).unwrap_or_else(|_| UNSET_LABEL.into())
}

/// Подпись суммы, когда валюта сети не задана (сеть тогда не торгует — такие тексты только у старых записей).
pub const UNSET_LABEL: &str = "(валюта сети не задана)";

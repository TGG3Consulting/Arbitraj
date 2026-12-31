//! Файл: core/dirctx.rs
//! Что делает: всё, что нужно расчёту направления и не зависит от объёма: площадки и их данные о сети
//! BSC, сеть для вывода и депозита, котируемые монеты, адрес USDT, σ на B, время в пути T, k, h,
//! режим возврата USDT, налог перевода при выводе с биржи (решение 118), минимумы вывода и минимальный депозит, правила пар бирж (шаг количества, минимальная и
//! максимальная сумма ордера — решение 66). Собирается один раз на кандидата.
//! Время в пути — transit.rs (решение 50); σ — по окну profit.sigma_window_min (решение 49, vol.rs).
//! Решение 237: build_decided — контекст на момент решения о входе с σ и T из плана сделки (core/frozen.rs take).
//! Решение 240 (reserve.rs): build — σ с проверкой profit.sigma_min_changes и границей profit.sigma_floor_per_s [B],
//! доля закрытия разницы profit.closure_share [B]; build_decided — σ из плана, доля и все настройки контекста — из копии
//! настроек на момент входа (решение 239, Decided.settings); build_held (частичная покупка, сделка уже идёт) — как до
//! решения 240: σ ряда без проверки и границы, без доли.
//! Кто вызывает: core/profit.rs, card_max.rs, uncapped.rs (кандидаты) — build; partial.rs — build_held; frozen.rs —
//! build_decided.
//! От чего зависит: engine.rs, registry.rs, cash_chain.rs (сеть USDT и сеть возврата у B — правило route_asset), vol.rs, reserve.rs, settings, deposit_min_ask.rs (решение 387: минимум депозита B неизвестен — запрос сразу).
//! Правила пар и свежесть справочника сетей — dirctx_venue.rs (venue.networks_stale_s).
//! Решение 391 (t177): σ плана входа — sigma_plan.rs (reserve.rs sigma_now; при profit.sigma_min_changes и заданной
//! границе profit.sigma_floor_per_s [B] — σ = max(σ ряда, граница) вместо отказа).
//! Решения 358, 364 (только журнал): план входа всегда несёт сравнение σ (reserve_check.rs), решение не меняется.
//! Решение 242: profit.price_move_k и profit.closure_share — сначала площадка + тип направления (core/venue_dir.rs);
//! дополнение п. 2 (Тигран 09.11): у profit.price_move_k монета сильнее пары (монета → пара → вся система).
//! Решение 770: cash_rate.rs unit — валюта сети и один снимок курсов на весь расчёт (DirCtx.unit); stops — у пары во второй валюте есть K.
//! Список валют задан хоть у одной биржи направления — валюты пар с валютой сети D не сверяются: как вернётся выручка, решает cash_route.rs, раньше
//! поиска сети вывода (DirCtx.cash). Деньги расчёта — D, `usdt_b` — вывод валюты возврата, приведённый к D. Списка нет — всё прежнее.
//! Настройки: venue.quote_asset, profit.price_move_k (можно по монете), profit.liquidity_share_h (по B),
//! profit.sigma_window_min, usdt_return.mode (+ transit.rs), profit.closure_share, profit.sigma_floor_per_s,
//! profit.sigma_min_changes (reserve.rs).

use rust_decimal::Decimal;

use crate::core::types::{Asset, CoinNetworkInfo, Direction, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::events::SpotPairState;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::cash_route::{Route, Routes};
use super::costs_types::CashPlan;
use super::deal::Deal;
use super::dirctx_venue as venue;
use super::engine::{Core, lk, rd};
use super::registry::Presence;
use super::size::Fail;

/// Неизменная часть расчёта направления.
pub struct DirCtx {
    pub dir: Direction,
    /// Биржевые и сетевые единицы направления в момент расчёта. Объёмы ордеров остаются локальными.
    pub units_b_per_a: super::settlement_unit::UnitRatio,
    pub a: Presence,
    pub b: Presence,
    /// Название сети BSC для вывода с A и для депозита на B (у DEX — сеть биржи-напарника).
    pub net_a: String,
    pub net_b: String,
    /// Котируемые монеты A и B (первая — A).
    pub quote: Vec<String>,
    /// USDT направления — для возврата USDT: у направлений с DEX — в сети монеты, биржа ↔ биржа — в сети возврата
    /// (cash_chain.rs, как у перегона route_asset: старая база — сеть по умолчанию, новая — сеть монеты, решение 533).
    pub usdt: Asset,
    /// Включённые биржи — откуда брать цену BNB.
    pub cex: Vec<VenueId>,
    /// σ продажи на B за секунду; решение 240 — с границей profit.sigma_floor_per_s (reserve.rs sigma_now).
    pub sigma: Decimal,
    pub transit_s: Decimal,
    pub k: Decimal,
    /// Решение 240: доля закрытия разницы profit.closure_share [B]; None — не задана (запас как раньше).
    pub closure_share: Option<Decimal>,
    /// Решение 390 (t176): доля выручки после базовой части запаса e^(−k·σ·√T) — reserve.rs keep_of(k, σ, transit_s),
    /// один раз при сборке; её берут расчёт (costs.rs) и отсев (bound_in.rs). None — √T не вычисляется.
    pub keep: Option<Decimal>,
    /// Решения 358, 364: сравнение σ только для журнала (у плана входа — всегда); None — не план входа. На решение не
    /// влияет.
    /// Box — значение не растит DirCtx, который держат будущие пути расчёта и предпроверки (стек).
    pub sigma_check: Option<std::sync::Arc<super::reserve_check::Input>>,
    pub h: Decimal,
    pub return_per_trade: bool,
    /// Правила спот-пары биржи на A и на B (решение 66); у DEX — None.
    pub pair_a: Option<SpotPairState>,
    pub pair_b: Option<SpotPairState>,
    /// Сеть BSC котируемой монеты B у биржи B (комиссия вывода — для возврата USDT без запроса к бирже, решение 66);
    /// у DEX — None. Решение 770: есть маршруты — вывод валюты возврата с самой низкой комиссией, в валюте сети.
    pub usdt_b: Option<CoinNetworkInfo>,
    /// Решение 770: маршруты возврата выручки, меньше обменов — раньше (cash_route.rs). None — списка валют нет или возврат не в каждой сделке.
    pub cash: Option<Routes>,
    /// Налог перевода монеты при выводе с биржи A, % (решение 118, Я-3, transfer_tax.rs); у DEX на A — None (налог
    /// даёт шлюз DEX в стоимости перевода).
    pub transfer_tax: Option<Decimal>,
    /// Решение 380: наибольший объём продажи на B, который можно проверить симуляцией продажи до покупки (DEX B без
    /// монет у кошелька и без источника на весь объём) — больший объём расчёт отвергает (precheck_dex_cut.rs
    /// sell_max_ok). None — предела нет (всегда, кроме пересчёта предпроверки precheck_dex_cut.rs replan).
    pub sell_max: Option<Decimal>,
    /// Решение 392 (t180): ценовой коридор лимитного ордера биржи A (покупка) и B (продажа), прочитанный перед покупкой
    /// (core/price_band.rs read) — худшая цена плана не выходит за него (costs.rs → price_band::check). None — коридора
    /// нет или он не прочитан (всегда, кроме пересчёта предпроверки). Box — не растит DirCtx (стек).
    pub band_a: Option<Box<crate::gateway::price_band::PriceBand>>,
    pub band_b: Option<Box<crate::gateway::price_band::PriceBand>>,
    /// Решение 770: валюта сети и курсы бирж этого расчёта; None — списка валют нет ни у одной биржи, K не нужен. Правила пар и коридор выше —
    /// в валюте своей пары: с ней их и сверяют.
    pub unit: Option<crate::core::types::Unit>,
}

/// Решение 240: момент сборки контекста — от него зависят σ, доля закрытия и хранилище настроек.
enum Moment<'a> {
    /// План входа (кандидат, пересчёт перед покупкой): σ с проверкой и границей, доля — живые настройки.
    Entry,
    /// Сделка уже идёт (частичная покупка): как до решения 240 — σ ряда, без доли; сеть денег — самой сделки.
    Held(&'a Deal),
    /// Момент решения о входе: σ и T плана, настройки — копия на этот момент (решения 237, 239).
    Decided {
        sigma: Decimal,
        transit_s: Decimal,
        units: super::settlement_unit::UnitRatio,
        settings: &'a Store,
        /// Деньги плана: курсы и маршрут возврата.
        cash: Option<&'a CashPlan>,
    },
}

impl DirCtx {
    /// Собирает контекст для плана входа. Ошибки: текст причины (монеты или площадки нет в справочнике, не задана
    /// настройка, σ ещё не измерена (решение 240: и ненулевых изменений цены меньше profit.sigma_min_changes), нет сети
    /// BSC ни у одной стороны, нет адреса USDT).
    pub fn build(core: &Core, dir: &Direction) -> Result<DirCtx, String> {
        Self::build_with(core, dir, Moment::Entry)
    }

    /// Решение 240: контекст для сделки, которая уже идёт (частичная покупка, partial.rs) — как до решения 240: σ ряда
    /// без проверки profit.sigma_min_changes и границы, без доли закрытия. Решение 770: деньги — по сети этой сделки
    /// (cash_chain::of_deal): сделку прежней сборки отказ новой сети не задевает. Ошибки: как у build.
    pub fn build_held(core: &Core, deal: &Deal) -> Result<DirCtx, String> {
        Self::build_with(core, &deal.direction, Moment::Held(deal))
    }

    /// Решение 237: контекст на момент решения о входе (core/frozen.rs take) — σ и время в пути T берутся из плана
    /// сделки (те же, что у плана входа), а не измеряются заново; всё прочее — как у build, в тот же момент.
    /// Решение 240: настройки (k, h, доля закрытия и прочие) — из копии на момент входа `settings` (решение 239).
    /// Решение 770: курсы и маршрут возврата — плана (`cash`), а не свежие: K мог смениться после решения.
    /// Принимает: ядро, направление, σ и T плана, единицы, копию настроек, деньги плана. Ошибки: как у build (кроме σ и T).
    pub fn build_decided(
        core: &Core,
        dir: &Direction,
        sigma: Decimal,
        transit_s: Decimal,
        units: super::settlement_unit::UnitRatio,
        settings: &Store,
        cash: Option<&CashPlan>,
    ) -> Result<DirCtx, String> {
        Self::build_with(
            core,
            dir,
            Moment::Decided {
                sigma,
                transit_s,
                units,
                settings,
                cash,
            },
        )
    }

    /// Сборка контекста на момент `at_m` (см. Moment). Ошибки: как у build.
    fn build_with(core: &Core, dir: &Direction, at_m: Moment) -> Result<DirCtx, String> {
        let units_b_per_a = match &at_m {
            Moment::Decided { units, .. } => *units,
            _ => super::settlement_unit::ratio(core, dir)?,
        };
        let s = match &at_m {
            Moment::Decided { settings, .. } => *settings,
            _ => &core.inner.deps.settings,
        };
        let coins = rd(&core.inner.coins);
        // Решение 131: по карте места, без прохода справочника.
        let entry = super::ticker_index::find(core, &coins, &dir.asset)
            .ok_or("монеты нет в справочнике")?;
        // Решение 770: площадка — если годна пара направления; у идущей сделки — и если её валюту убрали из списка.
        let held = matches!(at_m, Moment::Held(_));
        let side = |v: &VenueId, c: &crate::core::types::Cash| entry.at(v).filter(|p| p.is_open(c) || (held && p.serves(c)));
        let a = side(&dir.buy_on, &dir.buy_cash).ok_or("A нет у монеты")?.clone();
        let b = side(&dir.sell_on, &dir.sell_cash).ok_or("B нет у монеты")?.clone();
        // Живой бот 29.11.2026 (сборка 8e2672253, зависание 14:17:26): блокировка справочника монет держалась до конца
        // сборки, а ниже cash_chain::return_net → transfers::network берёт её чтение повторно. std RwLock при ждущем
        // писателе (rebuild) не даёт повторное чтение — все рабочие потоки встали. Справочник дальше не нужен: a и b —
        // копии, entry ниже не используется.
        drop(coins);
        // Решение 387: минимум депозита B неизвестен — расчёт откажет (check_deposit); сведения монеты у B
        // запрашиваются сразу (deposit_min_ask.rs, очередь биржи), следующий тик — уже с минимумом.
        if b.info.as_ref().is_some_and(|i| i.deposit_min.is_none()) {
            super::deposit_min_ask::ask(core, &dir.sell_on, &b.ticker);
        }
        // Решение 108: у каждой площадки своё название сети BSC; у DEX (нет сети в справочнике) — своя
        // venue.bsc_network, и только потом название другой стороны.
        // Решение 430: своё имя сети — для сети направления (transfers::own_name: биржа — venue.<сеть>_network сети
        // монеты; монета без сети — старая база venue.bsc_network, новая — имени нет, решение 533).
        let own = |v: &VenueId| super::transfers::own_name(core, v, dir.asset.chain.as_ref());
        let net_a = a
            .network
            .clone()
            .or_else(|| own(&dir.buy_on))
            .or(b.network.clone());
        let net_b = b
            .network
            .clone()
            .or_else(|| own(&dir.sell_on))
            .or(a.network.clone());
        let (Some(net_a), Some(net_b)) = (net_a, net_b) else {
            // Аудит rest_02, п. 9: сеть направления (монета без сети — сеть по умолчанию), не «BSC».
            let net = super::chain::of_core(core, &dir.asset)
                .map_or_else(|e| format!("монеты ({e})"), |c| c.to_string());
            return Err(format!("ни у одной стороны нет сети {net} биржи"));
        };

        // Решение 770: после отката на прежнюю сборку основную валюту биржи сменили — новых сделок нет, пока её не вернут.
        if matches!(at_m, Moment::Entry)
            && let Some(why) = [&dir.buy_on, &dir.sell_on].into_iter().find_map(|v| crate::settings::venue_quotes::drift(s, &v.0))
        {
            return Err(why);
        }
        // Решение 770: есть список валют — валюты сторон могут быть разными, возврат — по маршруту.
        let routed = super::cash_route::applies(s, dir);
        let base = |v: &VenueId| crate::settings::venue_quotes::base(s, at(v)).map_err(|e| e.message);
        let mains = if routed { None } else { Some((base(&dir.buy_on)?, base(&dir.sell_on)?)) };
        if mains.as_ref().is_some_and(|(qa, qb)| qa != qb) {
            // Решение 516: конвертаций между валютами нет — разные валюты сторон не торгуются.
            return Err(
                "Разные валюты площадок — конвертаций между валютами нет (решение 516)".into(),
            );
        }
        // Живой бот 29.11.2026 (сборка 087153750): биржа ↔ биржа по монете Base отказывала «нет USDT в сети base» —
        // USDT брался в сети монеты, а возврат биржа → биржа идёт в сети перевода (cash_chain.rs, как route_asset;
        // решение 533). Решение 770: и на старой базе — сеть монеты; у сделки, которая уже идёт, — её сеть.
        let usdt_chain = match &at_m {
            Moment::Held(deal) => super::cash_chain::of_deal(core, deal)?,
            _ => super::cash_chain::of_dir(core, dir)?,
        };
        // Решение 530: валюта сети денег задана и равна валюте площадок; не задана — сеть не торгует.
        let net = match &mains {
            Some((qa, _)) => super::net_cash::gate(core, dir, usdt_chain.as_ref(), qa)?,
            None => super::net_cash::of_route(core, usdt_chain.as_ref())?,
        };
        let own = routed.then(|| super::cash_route::names(core, s, dir, &net)).transpose()?;
        // Решение 770: один снимок курсов на весь расчёт. Идущая сделка — по курсам входа, решение о входе — по курсам плана.
        let second = !dir.buy_cash.is_base() || !dir.sell_cash.is_base();
        let unit = match &at_m {
            Moment::Decided { cash: Some(plan), .. } => Some(plan.unit.clone()),
            Moment::Decided { .. } if own.is_none() => None,
            Moment::Held(deal) if deal.cash.is_some() => super::cash_rate::unit_of_deal(core, deal),
            _ => super::cash_rate::unit(core, &net, second),
        };
        // К8: пара во второй валюте без K не торгуется; паре к основной валюте он не нужен — её проверка на этом кончается.
        // Со списком проверяется и пара к основной валюте: она бывает не валютой сети.
        let foreign = own.as_ref().is_some_and(|(buy, sell)| *buy != net || *sell != net);
        if matches!(at_m, Moment::Entry)
            && (second || foreign)
            && let Some(u) = &unit
            && let Some(why) = [(&dir.buy_on, &a.ticker, &dir.buy_cash), (&dir.sell_on, &b.ticker, &dir.sell_cash)]
                .into_iter()
                .filter(|(v, _, c)| !c.is_base() || (foreign && !super::daily_venue::is_dex(core, &v.0)))
                .find_map(|(v, t, c)| super::cash_rate::stops(u, v, t, c))
        {
            return Err(why);
        }
        let named = |e: String| if usdt_chain.is_some() { format!("{net}: {e}") } else { e };
        let usdt = super::registry_chains::usdt_of(core, usdt_chain.as_ref()).map_err(named)?;
        let cex: Vec<VenueId> = rd(&core.inner.kinds)
            .iter()
            .filter(|(v, k)| *k == VenueKind::Cex && super::registry_sync::enabled(core, v))
            .map(|(v, _)| v.clone())
            .collect();
        let sigma = sigma_at(core, s, dir, &at_m)?;
        let coin = super::coin_key::scope_id(&dir.asset);
        let coin_at = At {
            venue: None,
            coin: Some(&coin),
        };
        // Решение 242: k и доля закрытия — площадки и типа направления (venue_dir.rs), иначе прежняя цепочка;
        // дополнение п. 2: у k значение монеты сильнее пары.
        let vd = super::venue_dir::of(core, dir);
        let k = s
            .decimal_coin_dir("profit.price_move_k", vd, coin_at)
            .map_err(|e| e.message)?;
        let h = s
            .decimal("profit.liquidity_share_h", at(&dir.sell_on))
            .map_err(|e| e.message)?;
        if h.is_zero() {
            return Err("profit.liquidity_share_h = 0: глубину B использовать нельзя".into());
        }
        let mode = s
            .text("usdt_return.mode", At::default())
            .map_err(|e| e.message)?;
        // Решение 770 (О14): маршрут возврата — раньше сети вывода. Решение о входе: маршрут — из плана; в плане его нет — деньги едут прямо, в валюте сети: тот же
        // возврат, что без списка, другие маршруты не ищутся. Так же у идущей сделки, если годного маршрута нет.
        let cash = match (&own, &at_m) {
            (Some(_), Moment::Decided { cash: Some(CashPlan { route: Some(r), .. }), .. }) if cx_return(&mode) => Some(Routes::of(vec![Route::clone(r)])),
            (Some(_), Moment::Decided { .. }) if cx_return(&mode) => {
                if foreign {
                    return Err("в плане нет маршрута возврата, а деньги сделки — не в валюте сети".into());
                }
                None
            }
            (Some((buy, sell)), _) if cx_return(&mode) => {
                let money = super::cash_route::Money { buy, sell, d: &net, chain: usdt_chain.as_ref() };
                let unit = unit.as_ref().ok_or("курсы валют бирж не собраны")?;
                match super::cash_route::find(core, dir, &money, unit) {
                    Ok(all) => Some(Routes::of(all)),
                    Err(why) if matches!(at_m, Moment::Entry) || foreign => return Err(why),
                    Err(_) => None,
                }
            }
            _ => None,
        };
        if cx_return(&mode) && dir.asset.chain.is_some() && cash.is_none() {
            let buy_dex = super::daily_venue::is_dex(core, &dir.buy_on.0);
            let sell_dex = super::daily_venue::is_dex(core, &dir.sell_on.0);
            let cash = || Asset {
                chain: dir.asset.chain.clone(),
                ticker: net.clone(),
                contract: Some(usdt),
            };
            if buy_dex != sell_dex {
                let cex = if buy_dex { &dir.sell_on } else { &dir.buy_on };
                super::net_ready::direct_cash(core, cex, &cash(), buy_dex)?;
            } else if !buy_dex && matches!(at_m, Moment::Entry) {
                // Решение 770 (С5: знать до сделки): выручка поедет B → A по сети монеты — B её выводит, A принимает.
                let cash = cash();
                for (cex, out) in [(&dir.sell_on, true), (&dir.buy_on, false)] {
                    super::net_ready::direct_cash(core, cex, &cash, out).map_err(|e| {
                        format!("биржа ↔ биржа, возврат {net} {} → {}: {e}", dir.sell_on.0, dir.buy_on.0)
                    })?;
                }
            }
        }
        let transit_s = match &at_m {
            Moment::Decided { transit_s, .. } => *transit_s,
            _ => super::transit::seconds(core, dir)?,
        };
        // Решение 358 (только журнал): σ на горизонте T рядом со σ плана — только у плана входа.
        let sigma_check = match &at_m {
            Moment::Entry => Some(super::reserve_check::capture(
                core, s, dir, sigma, transit_s, k,
            )),
            _ => None,
        };
        // Решение 240: доля закрытия разницы — не у сделки, которая уже идёт.
        let closure_share = match at_m {
            Moment::Held(_) => None,
            _ => super::reserve::closure_share(s, dir, vd)?,
        };
        // Решение 211: пара площадки — по её тикеру монеты (Presence::ticker).
        let pair_a = match at_m {
            Moment::Held(_) => None,
            _ => venue::pair_rules(core, &dir.buy_on, &a.ticker, &dir.buy_cash)?,
        };
        let pair_b = venue::pair_rules(core, &dir.sell_on, &b.ticker, &dir.sell_cash)?;
        // Решение 66: комиссии вывода и возврата — из последнего справочника сетей ядра (не из копии в справочнике
        // монет); справочник старше venue.networks_stale_s — сделки нет.
        let latest = |p: &Presence, v: &VenueId, n: &str| -> Result<Option<_>, String> {
            match p.info {
                None => Ok(None),
                Some(_) => venue::network(core, v, &dir.asset, n)
                    .ok_or(format!(
                        "{}: сети {n} у {} нет в справочнике сетей",
                        v.0, p.ticker
                    ))
                    .and_then(|i| venue::fresh(core, &i).map(|_| Some(i))),
            }
        };
        let mut a = a;
        a.info = latest(&a, &dir.buy_on, &net_a)?;
        let mut b = b;
        b.info = latest(&b, &dir.sell_on, &net_b)?;
        // Решение 118 (Я-3): налог перевода при выводе с биржи; не измерен — расчёта нет (причина в тексте).
        let transfer_tax = match a.info {
            Some(_) => Some(super::transfer_tax::pct(
                core,
                &dir.sell_on,
                &dir.asset,
                super::transfer_tax::Carry::Deal,
            )?),
            None => None,
        };
        let usdt_b = if let (Some(routes), Some(u)) = (&cash, &unit) {
            super::cash_route::out_in_net(routes, u)
        } else if cx_return(&mode) && b.info.is_some() {
            // Сеть возврата USDT у B — та же, которой пойдёт перегон (cash_chain::return_net; BSC — net_b, как раньше).
            let cash = Asset {
                chain: usdt_chain.clone(),
                ticker: net.clone(),
                contract: Some(usdt),
            };
            let net_r = super::cash_chain::return_net(core, dir, &cash, &net_b)?;
            Some(
                venue::quote_network(core, &dir.sell_on, &net, &net_r)
                    .ok_or(format!(
                        "{}: сети {net_r} у {net} нет в справочнике сетей",
                        dir.sell_on.0
                    ))
                    .and_then(|i| venue::fresh(core, &i).map(|_| i))?,
            )
        } else {
            None
        };
        // Решение 770: продажа на DEX за валюту возврата — контекст спрашивает цену за неё; в плане направление прежнее (cash_route_sale.rs homed).
        let (dir, unit) = super::cash_route_sale::into(dir, cash.as_ref(), unit);
        Ok(DirCtx {
            dir,
            units_b_per_a,
            a,
            b,
            net_a,
            net_b,
            quote: vec![net.clone(), net.clone()],
            usdt: Asset {
                chain: usdt_chain,
                ticker: net,
                contract: Some(usdt),
            },
            cex,
            sigma,
            transit_s,
            k,
            h,
            closure_share,
            keep: super::reserve::keep_of(k, sigma, transit_s),
            sigma_check,
            return_per_trade: cx_return(&mode),
            pair_a,
            pair_b,
            usdt_b,
            cash,
            transfer_tax,
            sell_max: None,
            band_a: None,
            band_b: None,
            unit,
        })
    }

    /// Минимум и максимум вывода A (из API биржи). У DEX ограничений нет.
    /// Ошибки: TooSmall — меньше минимума, TooLarge — больше максимума (вид — для подбора объёма, решение 66).
    pub fn check_withdraw(&self, qty: Decimal) -> Result<(), Fail> {
        let Some(i) = &self.a.info else { return Ok(()) };
        if let Some(min) = i.withdraw_min
            && qty < min
        {
            return Err(Fail::TooSmall(format!("вывод {qty} меньше минимума {min}")));
        }
        if let Some(max) = i.withdraw_max
            && !max.is_zero()
            && qty > max
        {
            return Err(Fail::TooLarge(format!(
                "вывод {qty} больше максимума {max}"
            )));
        }
        Ok(())
    }
}

/// σ продажи на B за секунду на момент сборки: ряд этого направления (напарник A, решение 118); решение 237 — у плана
/// сделки своя; решение 240 — у плана входа с проверкой и границей (reserve.rs).
/// Принимает: ядро, настройки, направление, момент.
/// Ошибки: текст «σ ещё не измерена» и прочие отказы sigma_plan.rs / vol.rs; не задано окно.
fn sigma_at(core: &Core, s: &Store, dir: &Direction, at_m: &Moment) -> Result<Decimal, String> {
    Ok(match at_m {
        Moment::Decided { sigma, .. } => *sigma,
        // Решение 391 (t177): неподвижная цена при заданной границе — σ = граница, а не отказ (sigma_plan.rs).
        Moment::Entry => {
            super::sigma_plan::entry_shared(&core.inner.vol, s, dir, chrono::Utc::now())?
        }
        Moment::Held(_) => {
            let window = s
                .integer("profit.sigma_window_min", At::default())
                .map_err(|e| e.message)?;
            lk(&core.inner.vol).sigma(
                &dir.sell_on,
                &dir.asset,
                &dir.sell_cash,
                Side::Sell,
                &dir.buy_on,
                window,
                chrono::Utc::now(),
            )?
        }
    })
}

/// Возврат USDT в каждой сделке (варианты usdt_return.mode — per_trade / separate, settings/catalog/trade.rs).
fn cx_return(mode: &str) -> bool {
    mode == "per_trade"
}

/// Область настройки «площадка». Принимает: площадку. Возвращает: At для чтения настроек.
fn at(v: &VenueId) -> At<'_> {
    At {
        venue: Some(&v.0),
        coin: None,
    }
}

#[cfg(test)]
#[path = "dirctx_sigma_tests.rs"]
mod sigma_tests;

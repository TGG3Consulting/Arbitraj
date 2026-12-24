//! Файл: core/rebuild.rs
//! Что делает: пересборка справочника монет и направлений (registry.rs) вместе с чёрным списком
//! (blacklist.rs) — по «толчку»: новый справочник сетей, новый пул или стакан, проверка монеты или
//! крючка, изменение настроек монет, налогов, крючков и площадок, а при неудавшейся подписке площадки — изменение
//! любой настройки. Толчки подряд сливаются.
//! Решение 129: сборка — на снимках рынка и сетей вне их блокировок; неизменный справочник не публикуется заново.
//! Решение 131: неподвижные монеты (без адреса контракта) — только при смене их входов (coin_book.rs).
//! Уведомляет о входе и выходе монеты из чёрного списка и об исключении пула по крючку.
//! Кто вызывает: core/engine.rs (запускает задачи run и watch_settings).
//! От чего зависит: engine.rs, registry.rs, place_attach.rs (subscribe::sync + прикрепление Площадки DEX, решение 579), coin_account_fill.rs (ключ счёта биржи, решение 416), blacklist.rs, subscribe.rs, net_chain.rs (affects), chain.rs (dexes), episode_run.rs (закрыть эпизоды пропавших направлений), deposit_warm.rs (толчок прогрева адресов, решение 316), quote_switch.rs (смена валюты биржи — подписка заново, решение 542), unit_symbols.rs (толчок чтения символов, решение 561), ticker_units_typo.rs (опечатки venue.ticker_units, решение 622), settings.
//! Настройки: venue.enabled, venue.quote_asset, venue.bsc_network, venue.symbols_stale_s (по площадке); coin.*, tax.*, hooks.* — через blacklist.rs.

use std::collections::HashMap;
use std::sync::Arc;

use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;

use super::coin_book::{CoinBook, InertKey};
use super::engine::{Core, lk, rd, wr};
use super::registry::{self, Exclusion};
use super::registry_build::{Networks, Part};
use super::view::CoreEvent;

/// Задача пересборки: ждёт толчка и пересобирает. Работает, пока жива система.
pub async fn run(core: Core) {
    loop {
        core.inner.kick_rebuild.notified().await;
        rebuild(&core).await;
    }
}

/// Настройки, от которых зависит справочник: их изменение — всегда толчок пересборки.
/// Имена своих сетей биржи (venue.bsc_network и gateway/own_nets.rs OTHER — Arbitrum, Base, Ethereum; решения 431, 585
/// п. 431 (з)) — не здесь, а в retry_on через own_nets::affects: новая сеть = одна правка в own_nets.rs.
const REGISTRY: [&str; 12] = [
    "coin.",
    "cex_cex.",
    "tax.",
    "hooks.",
    "venue.enabled",
    // Решение 214: биржа ↔ биржа у площадки.
    "venue.cex_cex",
    "venue.quote_asset",
    "venue.symbols_stale_s",
    "dex.intermediate_",
    "dex.settlement_contract",
    // Решение 181: монеты для цены затрат — в подписке биржи (subscribe.rs).
    "venue.price_assets",
    // Решение 622: опечатка в тикере строки видна сразу (ticker_units_typo.rs).
    "venue.ticker_units",
];

/// Задача: изменение настроек справочника — толчок пересборки. Пока подписка какой-то площадки не удалась
/// (sub_state.rs), толчок даёт изменение любой настройки: адаптер мог упасть на любой своей (например
/// bsc.node_http_rps), и после того как её задали, подписка возвращается сама, без перезапуска.
pub async fn watch_settings(core: Core) {
    let mut w = core.inner.deps.watch(&[]);
    while let Some(c) = w.next().await {
        // Нативная монета ↔ обёртка (решение 62, native.rs): справочник сетей бирж — перечитать сразу.
        super::coin_book::on_setting(&c.name);
        // Решение 196: биржу включили — поднять поток, если молчит; выключили — держать до закрытия сделок.
        super::feed_live::on_setting(&core, &c);
        // Решение 536: сеть выключили / включили (venue.enabled площадки DEX) — журнал core.net_off и плашка.
        super::net_off::on_setting(&core, &c);
        // Решение 542: сменили venue.quote_asset биржи — подписка заново (справочник пар новой валюты), до толчка ниже.
        super::quote_switch::on_setting(&core, &c);
        // Решения 431, 489: имена своих сетей биржи (own_nets.rs) и площадки DEX сетей в игре (net_chain::affects) — тоже.
        if super::native::affects(&c.name)
            || crate::gateway::own_nets::affects(&c.name)
            || super::net_chain::affects(&core, &c)
        {
            super::net_kick::kick(&core);
        }
        if retry_on(&c.name, lk(&core.inner.subs).any_failed()) {
            core.request_rebuild();
        }
    }
}

/// Нужна ли пересборка после изменения настройки `name`: настройка справочника или есть неудавшаяся подписка.
/// Ошибок нет.
pub fn retry_on(name: &str, any_failed: bool) -> bool {
    any_failed
        || REGISTRY.iter().any(|p| name.starts_with(p))
        || crate::gateway::own_nets::affects(name)
}

/// Пересобирает справочник и чёрный список, публикует итог, обновляет подписки площадок.
/// Ошибок нет: причины отсева видны в самом справочнике.
pub async fn rebuild(core: &Core) {
    let inner = &core.inner;
    let s = &inner.deps.settings;
    // Решение 536: биржа только выключенной сети (net_off.rs live) — как выключенная; виды — копией (live берёт замок
    // видов сам).
    let all = rd(&inner.kinds).clone();
    let venues: Vec<(VenueId, VenueKind)> = all
        .into_iter()
        .filter(|(v, _)| super::net_off::live(core, v))
        .collect();
    let mut quote = HashMap::new();
    let mut bsc = HashMap::new();
    for (v, _) in venues.iter().filter(|(_, k)| *k == VenueKind::Cex) {
        let at = At {
            venue: Some(&v.0),
            coin: None,
        };
        if let Ok(q) = s.text("venue.quote_asset", at) {
            quote.insert(v.clone(), q);
        }
        if let Ok(n) = s.text("venue.bsc_network", at) {
            bsc.insert(v.clone(), n);
        }
    }
    // Решение 129: снимки рынка и сетей — блокировки держатся только на копию (сети — указатели за Arc, рынок — без
    // уровней стаканов); сборка справочника идёт без них, тик пишет в рынок не дожидаясь пересборки.
    let nets: Networks = rd(&inner.networks).clone();
    let market = crate::market_rd!(inner.market).registry_view();
    // Решение 530: адрес валюты сети по умолчанию; валюта не задана — адреса нет, сеть не торгует.
    let usdt = super::net_cash::of_tag(core, None)
        .and_then(|cur| registry::usdt_address(&nets, &quote, &cur));
    let usdt_at = usdt.as_ref().ok().copied();
    let prev = rd(&inner.coins).clone();
    // Решение 131: неподвижные монеты (без адреса контракта ни у одной биржи — coin_book.rs) собираются заново только
    // при смене их входов: справочника сетей, названий сети BSC, котируемой монеты, площадок, ручного чёрного списка.
    let key = InertKey::new(&venues, &nets, &quote, &bsc);
    use super::rebuild_build::build;
    let (inert, inert_new) = match &prev.inert_key {
        Some(k) if k.same(&key) => (prev.inert.clone(), false),
        _ => {
            let mut v = build(
                core,
                &venues,
                &quote,
                &bsc,
                usdt_at,
                &nets,
                &market,
                Part::Inert,
            );
            for ch in super::rebuild_blacklist::apply_blacklist(core, &market, &mut v) {
                super::rebuild_report::report_block(core, ch).await;
            }
            (Arc::new(v), true)
        }
    };
    let mut coins = build(
        core,
        &venues,
        &quote,
        &bsc,
        usdt_at,
        &nets,
        &market,
        Part::Live,
    );
    // Решение 211 (ревью В9): тикеры монет по адресу — запасное чтение настроек по старому тикеру. Ставится ДО чёрного
    // списка, отчётов и миграции (второе ревью 211, п.4): они читают coin.blocked и прочее уже с этой картой.
    let names = super::coin_alias_sync::aliases(coins.iter().chain(inert.iter()));
    inner.deps.settings.coin_aliases().set(names);
    super::ticker_units_typo::check(core, &venues, &nets, &coins, &inert).await;
    let changes = super::rebuild_blacklist::apply_blacklist(core, &market, &mut coins);
    for ch in changes {
        super::rebuild_report::report_block(core, ch).await;
    }
    super::rebuild_report::report_pools(core, &coins).await;
    super::rebuild_report::report_check_done(core, &coins).await;
    // Решение 211: настройки монет со старого ключа по тикеру — на адрес, когда справочники сетей всех бирж получены.
    let nets_all = venues
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .all(|(v, _)| nets.contains_key(v));
    super::coin_scope_migrate::run(core, &coins, nets_all).await;
    let live_dirs: std::collections::HashSet<_> =
        coins.iter().flat_map(|c| c.shown_directions()).collect();
    let directions = live_dirs.len();
    let count = coins.len() + inert.len();
    // Решение 430: USDT сетей не по умолчанию — из справочников сетей бирж этой сети (registry_chains.rs).
    // Решение 489: группы — по площадкам DEX в игре (сеть, которую держат идущие сделки, — тоже: её USDT нужен перегону).
    let groups = super::registry_chains::groups(core, &super::chain::dexes(core));
    let other = super::registry_chains::usdt_other(core, &groups, &nets, &quote);
    let same_other = *rd(&inner.usdt_other) == other;
    if !same_other {
        *wr(&inner.usdt_other) = other;
    }
    // Решение 129: справочник не изменился (тот же список, тот же USDT) — карту тикеров, справочник и «Живой экран» не
    // трогаем; подписки всё равно сверяются (повтор неудавшейся подписки идёт по толчку пересборки).
    let same = same_other
        && !inert_new
        && *prev.live == coins
        && rd(&inner.usdt).as_ref().ok() == usdt.as_ref().ok();
    if same {
        // Решение 561 (правка критика П3): символы, которые узел не отдал, перечитываются и без изменений справочника.
        super::unit_symbols::kick(core);
        super::place_attach::sync(core, &venues).await;
        return;
    }
    // Направления, которых больше нет, уходят с «Живого экрана».
    wr(&inner.spreads).retain(|d, _| live_dirs.contains(d));
    *wr(&inner.usdt) = usdt;
    // Аудит rest_02, п. 0 (решение 416): монета биржи — одна на все сети (тикер биржи) — карта ключа счёта до публикации.
    super::coin_account_fill::fill(core, &coins);
    // Карта (площадка, тикер) → монета для тика (решение 118, Я-9) и журнал разных тикеров одного адреса (Я-8).
    super::ticker_index::rebuild(core, &coins).await;
    // Решение 507: старый справочник освобождается после отпускания wr(coins) (его читает путь тика).
    let old = std::mem::replace(
        &mut *wr(&inner.coins),
        CoinBook {
            live: Arc::new(coins),
            inert,
            inert_key: Some(key),
        },
    );
    drop(old);
    // Эпизоды направлений, которых больше нет, закрываются (решение 74) — только память и сообщения.
    super::episode_run::sweep(core);
    inner.live.send(CoreEvent::Coins {
        coins: count,
        directions,
    });
    // Решение 316: новый справочник — прогрев адресов депозита новых монет (deposit_warm.rs; выключен — проход пустой).
    super::deposit_warm::kick(false);
    // Решение 561: символы токенов новых монет с тикером биржи «цифры + имя» — фоном (unit_symbols.rs).
    super::unit_symbols::kick(core);
    super::place_attach::sync(core, &venues).await;
}

/// Есть ли у монеты на DEX пул с USDT (допущенный или нет — проверка налогов нужна в обоих случаях).
pub fn has_pool(excluded: &[Exclusion]) -> bool {
    !excluded.iter().any(|e| {
        matches!(
            e,
            Exclusion::NoUsdtPool | Exclusion::NoUsdtAddress | Exclusion::NoSettlementToken(_)
        )
    })
}

//! Файл: core/subscribe.rs
//! Что делает: подписки площадок на рыночные данные по справочнику (шаг 2 ТЗ). Бирже — все её монеты
//! с сетью BSC и адресом контракта (стакан придёт, только если пара есть на споте — так ядро и узнаёт
//! «монета есть на споте»); DEX — только монеты, которыми можно торговать хотя бы на одной бирже (dex_tradable):
//! у биржи есть сеть BSC с адресом контракта и торгуемая спот-пара (биржа сообщает их событием SpotPairs из своего
//! справочника пар), плюс котируемая монета (USDT, адрес из справочника бирж) и промежуточные монеты (решение 52).
//! Пулы остальных монет не слушаются: каждое уведомление узла BSC платное, а по живому журналу 2026-10-24 половина
//! уведомлений о пулах приходилась на монеты без пары на BingX (BITLIGHT, IN, POP, ARIA, BTR, AIN, STAR…).
//! Порядок запуска: до первого SpotPairs список DEX пуст и подписки DEX нет; SpotPairs приходит из подписки биржи
//! и толкает пересборку — DEX подписывается один раз. Стаканы список DEX не меняют (ни первый стакан, ни
//! «недостоверно»), поэтому подписка DEX не дёргается при запуске и разрывах связи биржи.
//! Бирже также — стакан BNB (цена газа, convert.rs), стаканы промежуточных монет (решение 52) и монет venue.price_assets
//! (решение 181: комиссия Gate в GT — пересчёт в USDT по живой цене). Подписка меняется, только когда меняется список; выключенная площадка получает пустой список,
//! а с идущими сделками — держит поток до их закрытия (решение 196, feed_hold.rs).
//! Кто вызывает: core/rebuild.rs после каждой пересборки; подписка площадки — отдельной задачей (sub_state.rs).
//! От чего зависит: engine.rs, subscribe_assets.rs (добавочные монеты), subscribe_pairs.rs (пары, порядок, набор валют — решение 770),
//! gateway (subscribe_market).
//! Настройки: venue.price_assets [биржа] (необязательная).

use super::market_state::MarketState;
use super::registry::{CoinEntry, Presence};
use crate::core::types::{Asset, Cash, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd};
use super::sub_state::Note;
use super::subscribe_pairs::Want;

/// Подписка площадки по текущему справочнику: пары по порядку мест и набор валют (решение 770, subscribe_pairs.rs). Одна валюта — монеты
/// прежнего списка в прежнем порядке, набор пуст. Ошибок нет.
pub fn wanted(core: &Core, venue: &VenueId, kind: VenueKind) -> Want {
    let list = assets(core, venue, kind);
    match kind {
        VenueKind::Cex => super::subscribe_pairs::cex(core, venue, list),
        VenueKind::Dex => (super::subscribe_pairs::dex(core, list).0, vec![]),
    }
}

/// Нужный список монет площадки по текущему справочнику. Список отсортирован (для сравнения).
fn assets(core: &Core, venue: &VenueId, kind: VenueKind) -> Vec<Asset> {
    let coins = rd(&core.inner.coins);
    let mut out: Vec<Asset> = match kind {
        VenueKind::Cex => coins
            .iter()
            // Решение 211: бирже — монета с ЕЁ тикером (пара и стакан площадки — по её имени), адрес тот же.
            .filter_map(|c| {
                c.presence
                    .iter()
                    .find(|p| &p.venue == venue && p.info.is_some())
                    .map(|p| Asset {
                        chain: c.asset.chain.clone(),
                        ticker: p.ticker.clone(),
                        contract: c.asset.contract,
                    })
            })
            .collect(),
        // DEX — только монеты, которыми можно торговать хотя бы на одной бирже (dex_tradable). Флаги ввода и вывода
        // сюда не входят: биржа меняет их на время работ, а каждая смена списка — полная пересборка подписки DEX
        // с поиском пулов (тоже расход узла); направления по флагам отсекает справочник (registry.rs).
        // Решение 430: только монеты сети этой площадки DEX (канонический вид core/chain.rs; одна DEX — все, как раньше);
        // сеть не прочитана — пустой список (подписки нет, причина — в журнале и «Проверить подключение»).
        VenueKind::Dex => match super::chain::tag_of_dex(core, venue) {
            Ok(tag) => {
                let kinds = rd(&core.inner.kinds);
                let market = crate::market_rd!(core.inner.market);
                coins
                    .iter()
                    .filter(|c| c.asset.chain == tag && dex_tradable(c, &kinds, &market))
                    .map(|c| c.asset.clone())
                    .collect()
            }
            Err(_) => vec![],
        },
    };
    let physical = if kind == VenueKind::Dex
        && core
            .inner
            .deps
            .settings
            .flag(
                "dex_dex.enabled",
                crate::settings::read::At {
                    venue: Some(&venue.0),
                    coin: None,
                },
            )
            .unwrap_or(false)
    {
        crate::settings::cycle_cash::read(&core.inner.deps.settings, &venue.0)
            .ok()
            .flatten()
    } else {
        None
    };
    if kind == VenueKind::Dex && (!out.is_empty() || physical.is_some()) {
        // Котируемая монета (USDT) сама в справочник не входит, а адаптер DEX ищет пулы «монета — USDT»
        // и берёт адрес USDT из этого списка (venues/bsc_dex/tokens.rs). Адрес — из API бирж (registry::usdt_address).
        if !super::subscribe_assets::add_dex_quote(core, venue, &mut out) {
            // Биржевые сети нужны для перевода. Отдельный цикл проходит только через кошелёк этой DEX.
            let Some(cash) = physical else {
                return vec![];
            };
            let Ok(Some(working)) = super::settlement_market::configured(core, venue) else {
                return vec![];
            };
            if working.contract == Some(cash.token) {
                return vec![];
            }
            out = vec![working];
        }
        if let Some(cash) = physical
            && !out.iter().any(|a| a.contract == Some(cash.token))
            && let Ok(chain) = super::chain::tag_of_dex(core, venue)
            && let Ok(ticker) = super::net_cash::of_venue(core, venue)
        {
            // Решение 530: тикер денег цикла — валюта сети площадки DEX (dex.net_currency); не задана — сеть не
            // торгует, монета не подписывается.
            out.push(Asset {
                ticker,
                chain,
                contract: Some(cash.token),
            });
        }
        // Решение 430: промежуточные монеты только этой площадки DEX (своей сети).
        out.extend(super::subscribe_assets::intermediate_assets(
            core,
            None,
            Some(venue),
        ));
    }
    if kind == VenueKind::Cex && !out.is_empty() {
        // Цена газа в USDT — из живого стакана BNB биржи (решение 35, convert.rs).
        // Решение 416: тикер газа — dex.gas_ticker площадок DEX; не задана — стакана газа нет (затраты газа не
        // переводятся в USDT — «нет живой цены», сделки нет), причина — в «Проверить подключение» DEX и в настройках.
        // Решение 430: газ всех сетей площадок DEX (одна DEX — один стакан, как раньше).
        for g in super::gas_ticker::all(core) {
            out.push(super::convert::gas_asset(&g));
        }
        // Живые цены промежуточных монет (решение 52) — тикер ЭТОЙ биржи по адресу (решение 211).
        out.extend(super::subscribe_assets::intermediate_assets(
            core,
            Some(venue),
            None,
        ));
        // Решение 181: монеты для пересчёта затрат в USDT (комиссия Gate в GT) — venue.price_assets биржи.
        out.extend(super::subscribe_assets::price_assets(core, venue));
    }
    // Решение 211: одна монета (адрес) — один раз; первой идёт монета справочника с тикером площадки.
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(a.clone()));
    if kind == VenueKind::Cex {
        super::subscribe_assets::one_book(&mut out);
    }
    out.sort_by(|a, b| a.ticker.cmp(&b.ticker));
    if kind == VenueKind::Cex {
        // Нативная монета (решение 62): монета справочника и монета газа — один стакан, одна подписка. Решение 534:
        // новая база — нативная каждой сети процесса (native_nets::tickers); старая — сети по умолчанию, как раньше.
        let natives: Vec<String> = if super::chain_rec::legacy(&core.inner.deps.settings) {
            super::native::ticker(core).into_iter().collect()
        } else {
            super::native_nets::tickers(core)
        };
        for n in natives {
            out.dedup_by(|a, b| a.ticker == n && b.ticker == n);
        }
    }
    out
}

/// Нужна ли монета подписке DEX: есть адрес контракта в BSC, и хотя бы у одной биржи у монеты есть сеть BSC
/// (данные сети с адресом — Presence::info) и торгуемая спот-пара (MarketEvent::SpotPairs этой биржи).
/// Монета, известная бирже только по адресу (сеть BSC есть, пары нет — например BITLIGHT), не нужна.
/// Принимает: монету справочника, виды площадок, состояние рынка. Возвращает: да/нет. Ошибок нет.
pub fn dex_tradable(c: &CoinEntry, kinds: &[(VenueId, VenueKind)], market: &MarketState) -> bool {
    c.asset.contract.is_some() && cex_pair(&c.presence, kinds, market)
}

/// Есть ли у монеты на какой-либо бирже сеть BSC (данные сети — Presence::info) и торгуемая спот-пара — то же
/// условие подписки DEX (dex_tradable), и по нему же справочник ставит монете DEX-присутствие (registry_build.rs).
/// Решение 211: пара ищется по тикеру ЭТОЙ биржи (Presence::ticker).
/// Принимает: присутствия монеты, виды площадок, состояние рынка. Возвращает: да/нет. Ошибок нет.
pub fn cex_pair(
    presence: &[Presence],
    kinds: &[(VenueId, VenueKind)],
    market: &MarketState,
) -> bool {
    presence.iter().any(|p| {
        kinds
            .iter()
            .any(|(v, k)| v == &p.venue && *k == VenueKind::Cex)
            && p.info.is_some()
            // Решение 770: торгуемая пара — к любой валюте биржи.
            && std::iter::once(&Cash::Base).chain(p.more.iter().map(|m| &m.cash)).any(|c| market.spot_pair(&p.venue, &p.ticker, c))
    })
}

/// Приводит подписки всех площадок к справочнику. Подписка площадки идёт отдельной задачей: пересборка её не ждёт
/// (подписка DEX с поиском пулов под темпом узла длится минуты — раньше она держала всю пересборку) и не запускает
/// вторую, пока идёт первая (sub_state.rs). Принимает: ядро, включённые площадки. Ошибок нет — сбой подписки пишется
/// в журнал одной записью на причину и повторяется по следующему толчку пересборки (rebuild.rs).
pub async fn sync(core: &Core, enabled: &[(VenueId, VenueKind)]) {
    let all = rd(&core.inner.kinds).clone();
    for (venue, kind) in all {
        let want = if enabled.iter().any(|(v, _)| v == &venue) {
            lk(&core.inner.subs).hold(&venue, false);
            wanted(core, &venue, kind)
        } else {
            // Решение 196: выключенная площадка с идущими сделками держит поток до их закрытия (feed_hold.rs).
            let (want, held) = super::feed_hold::want_disabled(core, &venue);
            super::feed_hold::mark(core, &venue, held).await;
            want
        };
        super::subscribe_pairs::reseat(core, &venue, &want);
        if !lk(&core.inner.subs).begin(&venue, kind, &want.0, &want.1) {
            super::subscribe_pairs::reorder(core, &venue, want);
            continue;
        }
        tokio::spawn(subscribe_one(core.clone(), venue, want));
    }
}

/// Подписка одной площадки и её итог: журнал (успех — всегда, сбой — на новую причину), после успеха — толчок
/// пересборки (список мог измениться, пока шла подписка; тот же список — ничего не делается). Ошибок нет.
async fn subscribe_one(core: Core, venue: VenueId, want: Want) {
    let deps = &core.inner.deps;
    let res = match deps.gw.get(&venue).await {
        Ok(v) => {
            // Решение 770: пары всех валют биржи и набор валют — в каждой подписке: по набору адаптер принимает ордера.
            let (pairs, loaded) = want.clone();
            let res = v.subscribe_market(pairs, loaded.clone(), core.inner.market_tx.clone())
                .await;
            // Решение 770: ответ о парах уже в очереди — следом метка, по ней видно, каких пар у биржи нет (cash_rate_job.rs).
            // Набор опустел (список убрали) — метка с пустым набором: прежняя уже не о том (критик О4/О5, О2). Списка не было — метки нет.
            if res.is_ok() && core.inner.cash_rates.marks(&venue, !loaded.is_empty()) {
                let _ = core.inner.market_tx.send(crate::gateway::events::MarketEvent::Listed { venue: venue.clone(), loaded }).await;
            }
            res
        }
        Err(e) => Err(e),
    };
    let ok = res.is_ok();
    let second = super::subscribe_pairs::note(&core, &venue, &want);
    let note = lk(&core.inner.subs).done(&venue, want, res.map_err(|e| e.message));
    let (level, msg) = match note {
        Note::Subscribed(n) => (
            Level::Info,
            format!("Подписка на рыночные данные: {n} монет{second}"),
        ),
        Note::Failed(why) => (
            Level::Warn,
            format!(
                "Подписка не удалась: {why} — повтор при следующей пересборке или изменении настроек"
            ),
        ),
        Note::Same => (Level::Info, String::new()),
    };
    if !msg.is_empty() {
        deps.log(level, "core.subscribe", Some(&venue.0), msg, None)
            .await;
    }
    if ok {
        core.request_rebuild();
    }
}

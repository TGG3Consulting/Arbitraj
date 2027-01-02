//! Файл: core/balance_sell_check.rs
//! Что делает: решение 174 — доступна ли кнопка «Продать» у строки панели «Балансы» (монета на счёте биржи) и почему
//! нет. Проверки по порядку: котируемая монета биржи (venue.quote_asset) — кнопки нет; свободных нет; монета уже
//! продаётся кнопкой; (занятость — по каждой сети тикера биржи, assets_of: остаток биржи один на все сети, аудит rest_02 п. 1); монета в незавершённой сделке на этой бирже (идёт, застрявшая, остановленная, ждёт решения) —
//! «используйте „Ручное управление“»; монету держит сделка бота в другом месте (метка Я-2, идущие — решение 118) —
//! кнопка доступна, нажатие ждёт окончания сделок (решение 405, manual_wait.rs); счёт не торговый и перевода с него
//! в адаптере нет (контракт account_role); нет пары / стакана / глубины;
//! биржа не примет ордер — та же проверка, что у предпроверки продажи (контракт check_order → order_rules::check
//! адаптера: правила order_rules::ready и пробный ордер, если включён — решения 134, 412). Те же проверки ядро повторяет при нажатии (balance_sell.rs).
//! Кто вызывает: core/balance_sell.rs (нажатие), api/balances.rs (состояние кнопок в ответе панели).
//! От чего зависит: engine.rs (рынок, сделки, метки), coin_key.rs, coin_account.rs (решение 416), worst.rs, deal.rs, gateway (контракт Venue), settings.
//! Настройки: venue.quote_asset (по бирже; читается, своих нет).

use rust_decimal::Decimal;

use crate::core::types::{Asset, Side, TradeRequest, VenueId};
use crate::gateway::contract::{AccountRole, Venue};
use crate::settings::read::At;

use super::coin_key::CoinKey;
use super::deal::Step;
use super::engine::{Core, lk, rd};

/// Отказ: монета в сделке бота.
pub const IN_DEAL: &str = "монета в сделке — используйте «Ручное управление»";
/// Отказ: монета уже продаётся этой кнопкой.
pub const SELLING: &str = "уже продаётся";

/// Область настроек биржи. Ошибок нет.
fn at(v: &VenueId) -> At<'_> {
    At {
        venue: Some(&v.0),
        coin: None,
    }
}

/// Котируемая монета биржи (venue.quote_asset). Ошибка: настройка не задана (текст хранилища настроек).
pub fn quote_of(core: &Core, v: &VenueId) -> Result<String, String> {
    crate::settings::venue_quotes::base(&core.inner.deps.settings, at(v))
        .map_err(|e| format!("{}: {}", v.0, e.message))
}

/// Решение 770: деньги ли это у биржи со списком валют: продавать их нечем и незачем — их меняет сам бот. Списка нет — нет: там кнопки нет только у основной. Ошибок нет.
pub fn is_money(core: &Core, v: &VenueId, ticker: &str) -> bool {
    crate::settings::venue_quotes::is_set(&core.inner.deps.settings, &v.0) && super::quotes::known(core, v).iter().any(|t| t == ticker)
}

/// Монета по тикеру биржи: из справочника монет (с адресом контракта — ключ метки Я-2), иначе — тикер без адреса.
/// Принимает: ядро, биржу, тикер. Возвращает: монету. Ошибок нет.
pub fn asset_of(core: &Core, v: &VenueId, ticker: &str) -> Asset {
    rd(&core.inner.tickers).get(v, ticker).unwrap_or(Asset {
        chain: None,
        ticker: ticker.to_string(),
        contract: None,
    })
}

/// Аудит rest_02, п. 1: все монеты ядра под этим тикером биржи — по сетям (карта тикеров book_assets: та же, что
/// доставляет стакан пары всем сетям монеты). Остаток на бирже один на тикер, кнопка продаёт его целиком — метка и
/// занятость ставятся по каждой сети. Монеты нет в справочнике — тикер без адреса (asset_of).
/// Принимает: ядро, биржу, тикер. Возвращает: монеты (первая — та же, что asset_of; не пусто). Ошибок нет.
pub fn assets_of(core: &Core, v: &VenueId, ticker: &str) -> Vec<Asset> {
    let all: Vec<Asset> = rd(&core.inner.tickers).book_assets(v, ticker).collect();
    if all.is_empty() {
        vec![asset_of(core, v, ticker)]
    } else {
        all
    }
}

/// Почему монету сейчас нельзя продать кнопкой. Принимает: ядро, биржу, монеты тикера по сетям (assets_of).
/// Возвращает: None — свободна; Some(SELLING | IN_DEAL). Ошибок нет.
pub fn busy(core: &Core, v: &VenueId, assets: &[Asset]) -> Option<&'static str> {
    // Решение 416 (ревью М-5): монета на счёте биржи — тот же ключ, что у сделок ниже (coin_account::key); метка
    // продажи кнопкой и замок сделок монеты (balance_sells, coin_ride) — по CoinKey::of, как у сделок (Я-2).
    // Аудит rest_02, п. 1: по каждой сети тикера — остаток биржи один на все сети.
    let on: Vec<CoinKey> = assets
        .iter()
        .map(|a| super::coin_account::key(v, a))
        .collect();
    {
        let sells = lk(&core.inner.balance_sells);
        if assets.iter().any(|a| sells.contains(&CoinKey::of(a))) {
            return Some(SELLING);
        }
    }
    // Решение 405 (ответ Тиграна на ревью Н3, вариант «в»): монету держит сделка бота (замок Я-2, идущие) — кнопка
    // доступна: нажатие ждёт окончания сделок (balance_sell.rs → manual_wait.rs). Монеты сделки на ЭТОЙ бирже — ниже.
    // Незавершённая сделка этой монеты на этой бирже: идёт, застряла, ждёт решения или остановлена с монетами.
    let open = lk(&core.inner.deals).values().any(|d| {
        let live = match d.step {
            Step::Closed | Step::TakenOver => false,
            // Решение 413 (седьмое ревью t198, С-4): и с остатком «не присвоено» — его монеты на счёте не свободны.
            Step::Halted => d.qty > Decimal::ZERO || super::credit_fact::rest(d).is_some(),
            _ => true,
        };
        // Решение 211: монета сделки — по ключу монеты (адрес; без адреса — тикер), не по тикеру площадки.
        // Решение 416: на счёте площадки — монета счёта (биржа — одна на все сети), coin_account.rs.
        live && d.at == *v && on.contains(&super::coin_account::key(v, d.held_asset()))
    });
    open.then_some(IN_DEAL)
}

/// Нужен ли перевод на торговый счёт перед продажей. Принимает: адаптер, счёт (название из account_balances).
/// Возвращает: false — счёт торговый; true — перевести (to_trading.rs, контракт move_to_trading).
/// Ошибки: перевода с этого счёта в адаптере нет.
pub fn needs_move(gw: &dyn Venue, account: &str) -> Result<bool, String> {
    match gw.account_role(account) {
        AccountRole::Trading => Ok(false),
        AccountRole::ToTrading => Ok(true),
        AccountRole::Other => Err(format!(
            "перевода со счёта «{account}» на торговый в адаптере {} нет — переведите вручную",
            gw.id().0
        )),
    }
}

/// Ордер продажи — как его поставит исполнение (trade_ops::trade): худшая цена — самый глубокий нужный уровень стакана
/// (worst.rs). Принимает: ядро, биржу, монету, количество, свой ID. Возвращает: запрос.
/// Ошибки: нет пары, нет стакана (монета не в подписке бота), глубины не хватает.
pub fn request(
    core: &Core,
    v: &VenueId,
    a: &Asset,
    qty: Decimal,
    id: &str,
) -> Result<TradeRequest, String> {
    let quote = quote_of(core, v)?;
    // Решение 211: стакан, пара и ордер площадки — по её тикеру монеты.
    let on = super::venue_ticker::on_venue(core, a, v);
    let t = &on.ticker;
    let worst = {
        let m = crate::market_rd!(core.inner.market);
        let cash = crate::core::types::Cash::Base;
        if super::ask::own_book(&m, v, t, &cash).is_none() {
            return Err(if m.pair(v, t, &cash).is_none() {
                format!(
                    "нет пары {t}/{quote} на {} (или монета не в подписке бота)",
                    v.0
                )
            } else {
                format!(
                    "нет стакана {t}/{quote} на {}: монета не в подписке бота — продать по рынку нельзя",
                    v.0
                )
            });
        }
        super::ask::own_deepest(&m, v, t, &cash, Side::Sell, qty)
            .ok_or_else(|| format!("глубины стакана {t}/{quote} не хватает на {qty}"))?
    };
    Ok(TradeRequest {
        venue: v.clone(),
        asset: on.clone(),
        side: Side::Sell,
        qty,
        worst_price: worst,
        deal_id: id.to_string(),
        route: None,
        // Решение 177: продаётся монета, которая уже есть, — продажа выхода (как у trade_ops.rs).
        exit_position: true,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    })
}

/// Состояние кнопки «Продать» строки панели. Принимает: ядро, адаптер биржи, счёт, тикер, свободно на счёте.
/// Возвращает: None — кнопки нет (котируемая монета, валюта списка биржи); Some(Ok) — доступна; Some(Err(причина)) — недоступна.
pub async fn state(
    core: &Core,
    gw: &dyn Venue,
    account: &str,
    ticker: &str,
    free: Decimal,
) -> Option<Result<(), String>> {
    let v = gw.id();
    match quote_of(core, &v) {
        Ok(q) if q == ticker => None,
        Ok(_) if is_money(core, &v, ticker) => None,
        Ok(_) => Some(check(core, gw, account, ticker, free).await),
        Err(e) => Some(Err(e)),
    }
}

/// Все проверки, кроме котируемой монеты (см. state). Ошибки: причина недоступности.
async fn check(
    core: &Core,
    gw: &dyn Venue,
    account: &str,
    ticker: &str,
    free: Decimal,
) -> Result<(), String> {
    let v = gw.id();
    if free <= Decimal::ZERO {
        return Err("свободных нет".into());
    }
    let all = assets_of(core, &v, ticker);
    let a = asset_of(core, &v, ticker);
    if let Some(w) = busy(core, &v, &all) {
        return Err(w.into());
    }
    needs_move(gw, account)?;
    let req = request(core, &v, &a, free, "check")?;
    gw.check_order(&req)
        .await
        .map_err(|e| format!("биржа не примет ордер: {}", e.message))
}

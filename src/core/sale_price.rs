//! Запрос цены из Telegram. В памяти до подтверждения хранится конкретный выбор
//! по записи. Новый расчёт этой записи заменяет предыдущий. После перезапуска
//! старые кнопки не могут создать новую продажу.
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{DexAccountId, ManualAction, SaleLeast, RecordKind};
use crate::settings::read::At;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::{manual_price, manual_price_exec};

const STALE: &str = "Расчёт устарел. Нажмите «Запрос цены» ещё раз.";

pub struct SalePriceReply {
    pub text: String,
    pub best_venue: Option<String>,
    pub at_origin: bool,
    pub here: Option<ManualAction>,
    pub away: Option<ManualAction>,
    /// Решение 770: «здесь» за валюту возврата, хотя её ордер уже не прошёл: её тикер и команда.
    pub plan: Option<(String, ManualAction)>,
}

#[derive(Clone)]
pub(super) struct Ticket {
    id: String,
    started: Instant,
    deal: Deal,
    qty: Decimal,
    here: bool,
    here_wallet: Option<DexAccountId>,
    target: Option<super::recovery_route::Route>,
    /// Решение 770: «здесь» — за валюту сети, не хуже этого.
    net: Option<Box<SaleLeast>>,
    /// И вторая кнопка: за валюту возврата.
    plan: Option<Box<SaleLeast>>,
}

/// Доделка шага 10: сделка записи запроса цены (вопрос «Продать?», core/manual_gas.rs). Ошибок нет.
pub(super) fn record_deal(core: &Core, key: &str) -> Option<Deal> {
    record(core, key).ok().map(|(_, d)| d)
}

/// Запись запроса цены по ключу («a.<алерт>» / «d.<сделка>» / «p.<ждущая частичная>»). Ошибки: STALE — записи нет.
pub(super) fn record(core: &Core, key: &str) -> Result<(RecordKind, Deal), String> {
    let (prefix, id) = key.split_once('.').ok_or(STALE)?;
    // Решение 588: ждущая частичная покупка.
    if prefix == "p" {
        return Ok((RecordKind::PartialWait, super::manual_own::partial_row::position(core, id).ok_or(STALE)?));
    }
    match prefix {
        "a" => lk(&core.inner.alerts)
            .get(id)
            // Решение 695: идёт сверка после отказа вывода — цену не считаем: доля посчиталась бы по пыли на Spot.
            .filter(|(a, _)| a.balance_recovery.is_none())
            .map(|(_, d)| (RecordKind::Alert, d.clone())),
        "d" => lk(&core.inner.deals).get(id).filter(|d| d.step == Step::Halted).map(|d| (RecordKind::Halted, d.clone())),
        _ => None,
    }
    .ok_or_else(|| STALE.into())
}

async fn estimate(
    core: &Core,
    deal: &Deal,
    fresh_here: bool,
    net: bool,
) -> Result<(Decimal, manual_price::Comparison, Option<super::shown_net::Offer>), String> {
    let qty = manual_price_exec::quote_qty(core, deal).await?;
    let mut position = deal.clone();
    position.qty = qty;
    // Решение 770: за валюту возврата не продать — «здесь» за валюту сети. При исполнении предел — из самого запроса (`net`), его не пересчитывают.
    let offer = if fresh_here { super::shown_net::look(core, &position, super::shown_net::Place::Ask).await } else { None };
    position.sale_for.net = net || offer.is_some();
    Ok((
        qty,
        manual_price::compare(core, &position, fresh_here).await?,
        offer,
    ))
}

impl Core {
    fn quote_ttl(&self) -> Result<Duration, String> {
        self.inner
            .deps
            .settings
            .integer("notify.dialog_ttl_s", At::default())
            .map(Duration::from_secs)
            .map_err(|e| e.message)
    }

    pub async fn sale_price_query(&self, key: &str) -> Result<SalePriceReply, String> {
        let started = Instant::now();
        let (_, deal) = record(self, key)?;
        let (qty, rates, offer) = estimate(self, &deal, true, false).await?;
        if !manual_price_exec::matches(&deal, &record(self, key)?.1) {
            return Err(STALE.into());
        }
        let here = rates.here.as_ref().is_ok_and(|v| *v > Decimal::ZERO);
        let best = rates.better_target();
        let target = best.and_then(|(to, _)| rates.routes.get(to).cloned());
        let mut reply = super::sale_price_text::render(self, &deal, qty, &rates);
        let (mut net, mut plan) = (None, None);
        match offer {
            Some(x) if here => {
                reply.text.push_str(&format!("\nЗдесь: {}.", x.text));
                (net, plan) = (Some(x.least), x.plan);
            }
            // За валюту сети выручку здесь не посчитать (домой не уедет), а за валюту возврата — можно: остаётся вторая кнопка.
            Some(x) if x.plan.is_some() => {
                reply.text.push_str(&format!("\nЗдесь: {}.", x.only));
                plan = x.plan;
            }
            _ => {}
        }
        let ttl = match self.quote_ttl() {
            Ok(ttl) if started.elapsed() <= ttl => ttl,
            Ok(_) => {
                reply
                    .text
                    .push_str("\nРасчёт устарел. Запросите цену ещё раз.");
                return Ok(reply);
            }
            Err(e) => {
                reply
                    .text
                    .push_str(&format!("\nКнопки продажи недоступны: {e}"));
                return Ok(reply);
            }
        };
        let id = super::ids::uuid_v4()?;
        let action = |away, plan| ManualAction::QuotedSale {
            record: key.into(),
            quote_id: id.clone(),
            away,
            plan,
        };
        (reply.here, reply.away) = (here.then(|| action(false, false)), target.as_ref().map(|_| action(true, false)));
        reply.plan = plan.as_ref().and_then(|_| Some((super::shown_net::planned(&deal)?.to_string(), action(false, true))));
        let mut tickets = lk(&self.inner.sale_quotes);
        tickets.retain(|_, t| t.started.elapsed() <= ttl);
        if tickets.get(key).is_some_and(|t| t.started > started) {
            return Err(STALE.into());
        }
        let here_wallet = rates.wallet_for(&deal.at).cloned();
        tickets.insert(
            key.into(),
            Ticket {
                id,
                started,
                deal,
                qty,
                here,
                here_wallet,
                target,
                net,
                plan,
            },
        );
        Ok(reply)
    }

    pub(super) async fn execute_sale_price(
        &self,
        key: &str,
        id: &str,
        (away, plan): (bool, bool),
    ) -> Result<String, String> {
        let ttl = self.quote_ttl()?;
        let ticket = lk(&self.inner.sale_quotes)
            .get(key)
            .filter(|t| t.id == id && t.started.elapsed() <= ttl)
            .cloned()
            .ok_or(STALE)?;
        let (kind, current) = record(self, key)?;
        if !manual_price_exec::matches(&ticket.deal, &current) {
            return Err(STALE.into());
        }
        let (qty, mut rates, _) = estimate(self, &current, false, ticket.net.is_some() && !plan).await?;
        if qty != ticket.qty {
            return Err(STALE.into());
        }
        let (to, wallet) = if away {
            let route = ticket.target.as_ref().ok_or(STALE)?;
            let (to, wallet) = (&route.to, &route.wallet);
            if rates.better_target().map(|(v, _)| v) != Some(to)
                || rates.routes.get(to) != Some(route)
            {
                return Err(STALE.into());
            }
            (to, wallet.as_ref())
        } else {
            if !(ticket.here || plan)
                || rates.wallet_for(&current.at) != ticket.here_wallet.as_ref()
                || !rates.here.as_ref().is_ok_and(|v| *v > Decimal::ZERO)
            {
                return Err(STALE.into());
            }
            (&current.at, ticket.here_wallet.as_ref())
        };
        // Решение 770: предел — у того, что нажали.
        let net = if plan { Some(ticket.plan.as_deref().ok_or(STALE)?) } else { ticket.net.as_deref() };
        let net = net.filter(|_| !away);
        // Решение 770: ордер на цели — в той паре и по тому K, по которым её сейчас посчитали.
        let then = rates.then.remove(to).filter(|_| away);
        // Доделка шага 10 (Р13.12, «любая ручная кнопка исполнения»): продажа на DEX при газе выше потолка — сначала
        // вопрос «Продать?» (core/manual_gas.rs); запрос цены не тратится.
        let action = crate::core::types::ManualAction::QuotedSale { record: key.into(), quote_id: id.into(), away, plan };
        if let Some(r) = super::manual_gas::probe(self, (to, wallet), current.held_asset(), qty, &current.id, &action).await {
            return r;
        }
        // Решение 521: «Продать на текущем месте» — коридор цены биржи по нажатию (sell_band.rs); запрос цены не тратится.
        if !away {
            super::sell_band::check(self, &current.id, (to, current.held_asset(), qty), &action, Some(&current))
                .await?;
        }
        {
            let mut tickets = lk(&self.inner.sale_quotes);
            if !tickets
                .get(key)
                .is_some_and(|t| t.id == id && t.started.elapsed() <= ttl)
            {
                return Err(STALE.into());
            }
            tickets.remove(key);
        }
        let (_, object) = key.split_once('.').ok_or(STALE)?;
        manual_price_exec::execute(
            self,
            kind,
            object,
            &current,
            qty,
            (to, wallet),
            (ticket.target.as_ref().filter(|_| away), then, net),
        )
        .await
    }
}

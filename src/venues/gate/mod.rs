//! Файл: venues/gate/mod.rs
//! Что делает: адаптер биржи Gate (Gate.io, спот, API v4) — реализация контракта gateway/contract.rs (решение 135).
//! Всё общение с Gate — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «gate», feed.stale_after_ms; секреты gate.api_key, gate.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации Gate API v4 (https://www.gate.com/docs/developers/apiv4/en/, Spot WebSocket v4
//! https://www.gate.com/docs/developers/apiv4/ws/en/) и официальным SDK (github.com/gate/gateapi-python, gate/gatews).
//! Ссылки — в шапке каждого файла и в README.md этой папки. Депозит зачисляется на спот («DONE: Funds Credited to Spot
//! Account», /wallet/deposits) — перевода между счетами нет.

pub mod account;
pub mod account_update;
pub mod all_balances;
pub mod all_balances_parse;
pub mod book;
pub mod book_version;
pub mod ctx;
pub mod delist;
pub mod deposit_addr;
pub mod deposit_hold;
pub mod deposit_info;
pub mod deposit_min;
pub mod deposit_plan;
mod deposit_round;
pub mod deposits;
pub mod depth;
mod destinations;
pub mod errors;
pub mod fast_book;
pub mod fast_io;
pub mod fast_pick;
pub mod fast_rule;
pub mod feed;
pub mod fees;
pub mod gt_balance;
pub mod key_info;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod obu;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod subs;
pub mod sell_band;
pub mod symbols;
pub mod symbols_parse;
pub mod tap;
pub mod tap_snap;
pub mod trade;
pub mod transfers;
pub mod user_stream;
pub mod wallet;
pub mod wallet_cost;
pub mod withdraw_notice;
pub mod ws;
pub mod ws_conn;
pub mod ws_plan;
pub mod ws_snap;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side, TradeRequest, TradeResult,
    Transfer, VenueId, WithdrawRequest,
};
use crate::gateway::contract::{ConnectionCheck, DexFamily, Venue, VenueKind};
use crate::gateway::deep_book::{self, Deeper};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::frozen::QuoteSnapshot;
use crate::venues::band_price::{Pair, is_ioc, tick_up};
use crate::venues::band_sell::{self, Band};

use book::Books;
use ctx::Ctx;
use deposit_addr::DepositAddrs;
use fees::Fees;
use subs::{Parts, Subs};
use symbols::Symbols;
use wallet::Networks;
use withdraw_notice::Notices;

/// Адаптер Gate.
pub struct Gate {
    ctx: Ctx,
    destinations: destinations::Destinations,
    /// Текущая подписка: задачи соединений и обновление справочника пар (subs.rs).
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    /// Справочник сетей и сведения монет (wallet.rs).
    nets: Networks,
    /// Адреса депозита в памяти (deposit_addr.rs).
    addrs: DepositAddrs,
    /// Событие «вывод в статусе FAIL» (withdraw_notice.rs): канал ядра — из подписки на рынок.
    notices: Notices,
}

impl Gate {
    /// Создаёт адаптер. Ничего не подключает: соединения открываются по запросу ядра.
    pub fn new(ctx: Ctx) -> Self {
        Self {
            ctx,
            destinations: destinations::Destinations::default(),
            subs: Subs::default(),
            symbols: Symbols::default(),
            books: Books::default(),
            fees: Fees::default(),
            nets: Networks::default(),
            addrs: DepositAddrs::default(),
            notices: Notices::default(),
        }
    }

    /// Ответ «не применимо» для функций контракта только у DEX. Принимает: что именно. Возвращает: NotApplicable.
    fn not_applicable(&self, what: &str) -> GatewayError {
        let m = format!("Gate — биржа: {what} к ней не применимо");
        self.ctx
            .tag(GatewayError::new(ErrorCode::NotApplicable, None, m))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &crate::core::types::Pair) -> Option<Pair> {
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash()).ok()?;
        let tif = self.ctx.text("venue.order_time_in_force").ok()?;
        Some(Pair {
            ioc: is_ioc(&tif),
            up: tick_up(r.tick_size),
            step: r.step_size,
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p, &tif).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for Gate {
    /// Зачисление депозита сразу на спот: DepositRecord.status DONE — «Funds Credited to Spot Account», TRACK — «Pending
    /// Spot Account Credit» (GET /wallet/deposits, https://www.gate.com/docs/developers/apiv4/en/#retrieve-deposit-records;
    /// SDK docs/DepositRecord.md). Второго перевода нет (deposit_to_trading). Возвращает true, ошибок нет.
    fn supports_settlement_credit(&self) -> bool {
        true
    }

    /// GET сверяет окончательный ордер по ID из заявки. Открытый ордер остаётся на сверке.
    async fn inspect_settlement_order(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        order_state::inspect(&self.ctx, req, p).await
    }

    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }
    /// Gate возвращает запись currency_pair с id, base и quote; id использует BASE_QUOTE.
    /// https://www.gate.com/docs/developers/apiv4/en/spot/#list-currency-pairs
    fn matches_settlement_order(
        &self,
        pending: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        pending.symbol.as_deref().is_some_and(|s| {
            s.strip_prefix(asset)
                .and_then(|part| part.strip_prefix('_'))
                == Some(quote)
        })
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    /// Вывод со своим withdraw_order_id («User-defined order number for withdrawal», POST /withdrawals), сохранённым до
    /// POST (transfers.rs), и поиском по нему в GET /wallet/withdrawals?withdraw_order_id= (resolve.rs)
    /// (https://www.gate.com/docs/developers/apiv4/en/#withdraw, #retrieve-withdrawal-records). Возвращает true.
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }

    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Решение 521: коридор продажи по нажатию человека — sell_band.rs (средняя за 2 мин × (1 − down_rate)).
    async fn sell_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::sell_band::SellBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        sell_band::read(&self.ctx, &self.symbols, asset).await
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        let mut result = account::check(&self.ctx).await;
        if result.ok {
            match self.destinations.reconcile(&self.ctx).await {
                Ok(0) => {}
                Ok(count) => result.details.push_str(&format!(
                    ". Gate подтвердила возможность вывода на {count} ранее отклонённых адресов."
                )),
                Err(e) => result.details.push_str(&format!(
                    ". Сверка ранее отклонённых адресов: {}",
                    e.message
                )),
            }
        }
        Ok(result)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets, &self.symbols).await
    }

    async fn refresh_withdraw_tariff(
        &self,
        ticker: &str,
        network: &str,
    ) -> GatewayResult<Vec<CoinNetworkInfo>> {
        let before = self.nets.cached_tariff(ticker, network);
        let fresh = self.coin_networks_of(ticker).await?;
        if let Some(row) = fresh
            .iter()
            .find(|row| row.asset.ticker == ticker && row.network == network)
        {
            self.nets.refresh_tariff(before, row);
        }
        Ok(fresh)
    }

    /// Решение 113: у Gate есть запросы одной монеты (/spot/currencies/{c}, withdraw_status?currency=, currency_chains).
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.symbols.ensure_fresh(&self.ctx).await?;
        wallet::coin_networks_of(&self.ctx, &self.nets, &self.symbols, ticker).await
    }

    /// Решение 387: сети монеты для приёма депозита по запросу ядра (минимум неизвестен) — вместе с адресом депозита,
    /// который даёт минимум (deposit_min.rs for_deposit). Сбой адреса справочник монеты не роняет.
    async fn deposit_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.symbols.ensure_fresh(&self.ctx).await?;
        deposit_min::for_deposit(&self.ctx, &self.nets, &self.addrs, &self.symbols, ticker).await
    }

    async fn subscribe_market(
        &self,
        assets: Vec<crate::core::types::Pair>,
        loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        // Решение 770: валюты, пары к которым нужны ядру; пара в другой — отказ всей подписке, набор остаётся прежним.
        self.symbols.quote.take(ctx::ID, loaded, &assets)?;
        self.notices.set_out(out.clone());
        let parts = Parts {
            ctx: self.ctx.clone(),
            symbols: self.symbols.clone(),
            books: self.books.clone(),
            fees: self.fees.clone(),
            nets: self.nets.clone(),
            addrs: self.addrs.clone(),
        };
        self.subs.subscribe(&parts, assets, out).await
    }

    async fn quote(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.books
            .quote(&self.ctx, &self.fees, asset, side, qty)
            .await
    }

    /// Решение 217: снимок стакана монеты на момент решения (book.rs freeze — копия стакана из памяти, без запросов).
    /// Ошибки: как у котировки до прохода по уровням (стакана нет, устарел, комиссия, настройка).
    async fn quote_snapshot(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let f = self.books.freeze(&self.ctx, &self.fees, asset, side)?;
        Ok(std::sync::Arc::new(f))
    }

    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.fees.get(&self.ctx, &self.ctx.symbol(asset)?)?;
        Ok(())
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_version.rs snapshot (GET
    /// /spot/order_book), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let book = book_version::snapshot(&self.ctx, asset)
            .await
            .map_err(|mut e| {
                e.message = format!(
                    "REST-стакан {asset} не получен или не разобран: {}",
                    e.message
                );
                e
            })?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book).map_err(|mut e| {
            e.message = format!(
                "REST-стакан {asset} получен и разобран, ошибка подготовки котировки: {}",
                e.message
            );
            e
        })?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 751: глубже обычного стакана — ступени book_version::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_version::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /spot/order_book; комиссия — тот же план (book.rs
    /// frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let sent = chrono::Utc::now();
        let book = book_version::snapshot_rows(&self.ctx, asset, rows.into()).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
        Ok(deep_book::snapshot(f, sent, rows, rows))
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — средняя цена × (1 − down_rate) (sell_band.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /spot/orders",
            low: crate::venues::band_low::any_price,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { self.sell_band(&a).await.map(|b| b.map(band_sell::from_sell)) };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /spot/orders, type market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self.books.freeze(&self.ctx, &self.fees, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        market_sell::sell(&self.ctx, &self.symbols, req, top).await
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready). Пробного ордера у Gate нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, req)
            .await
            .map(|_| ())
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::validate(&self.ctx, &req)?;
        let attempt =
            self.destinations
                .attempt(&self.ctx, &req.asset.ticker, &req.network, &req.address)?;
        let mut res = attempt
            .signed(transfers::submit(&self.ctx, req.clone()))
            .await;
        let denied = res.as_ref().err().is_some_and(|e| {
            e.code == ErrorCode::InvalidAddress
                && e.raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                    .is_some_and(|v| v["label"] == "ADDRESS_NOT_USED")
        });
        if (denied || res.is_ok())
            && let Err(e) = self.destinations.record(&self.ctx, &attempt, denied).await
        {
            let _ = self
                .ctx
                .journal
                .write(
                    crate::storage::journal::Level::Error,
                    "venue.withdraw_destination",
                    Some(ctx::ID),
                    e.message,
                    None,
                )
                .await;
        }
        if let Err(e) = &mut res {
            e.message = format!(
                "POST /withdrawals, {} {} в сети {}: {}",
                req.amount.normalize(),
                req.asset.ticker,
                req.network,
                e.message
            );
        }
        res
    }

    fn requires_withdraw_destination_check(&self) -> bool {
        true
    }

    async fn needs_withdraw_destination_address(
        &self,
        asset: &Asset,
        network: &str,
    ) -> GatewayResult<bool> {
        self.destinations
            .relevant(&self.ctx, &asset.ticker, network)
            .await
    }

    fn checks_cex_withdraw_destination(&self) -> bool {
        true
    }

    async fn check_withdraw_destination(
        &self,
        asset: &Asset,
        network: &str,
        address: &str,
    ) -> GatewayResult<()> {
        self.destinations
            .check(&self.ctx, &asset.ticker, network, address)
            .await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, &self.notices, venue_ref).await
    }

    /// Запись вывода по ID заявки — в виде заявки: сеть и тикер заявки, сырые значения — в журнал
    /// (venues/record_view.rs, аудит круга Base 29.11.2026).
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        let found = self.withdrawal_status(&created.venue_ref).await?;
        let (sent, note) = crate::venues::record_view::withdrawal_as_request(created, found);
        if let Some(n) = note {
            self.ctx
                .log(crate::storage::journal::Level::Info, "venue.transfer", n)
                .await;
        }
        Ok(sent)
    }

    /// Решение 231: итог ордера с неизвестным исходом — resolve.rs.
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, req, p).await
    }

    /// Решение 770: что биржа отвечает об ордере с этим своим ID — order_state.rs own.
    async fn own_order(&self, p: &crate::gateway::pending::PendingRef) -> GatewayResult<crate::gateway::order_proof::OwnOrder> {
        order_state::own(&self.ctx, p).await
    }

    /// Решение 231: создан ли вывод с неизвестным исходом — resolve.rs.
    async fn resolve_withdraw(
        &self,
        req: WithdrawRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<Transfer>> {
        resolve::withdraw(&self.ctx, req, p).await
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        deposit_addr::deposit_address(&self.ctx, &self.addrs, &self.nets, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx, None).await
    }

    /// Решение 166: удержания вывода — депозиты DEP_CREDITED (deposit_hold.rs).
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<crate::core::types::WithdrawHold> {
        deposit_hold::withdraw_hold(&self.ctx).await
    }

    /// Решение 175: делистинги — delisting_time пар справочника (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    /// Решение 144: все счета Gate (спот, маржа, фьючерсы, поставочные, опционы, Earn, итог) — all_balances.rs, только чтение.
    async fn account_balances(&self) -> GatewayResult<Vec<crate::core::types::AccountBalances>> {
        all_balances::account_balances(&self.ctx).await
    }

    /// Решение 113: баланс одной монеты — GET /spot/accounts?currency=.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(account::balances(&self.ctx, Some(asset))
            .await?
            .into_iter()
            .find(|b| b.asset == asset))
    }

    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: Decimal,
    ) -> GatewayResult<Option<String>> {
        // Депозит Gate зачисляется на спот («Funds Credited to Spot Account») — переводить нечего.
        let _ = (asset, amount);
        Ok(None)
    }

    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet_cost::withdraw_cost(&self.ctx, &self.nets, &self.symbols, asset, network, amount)
            .await
    }

    async fn recheck_coins(&self, _assets: Vec<Asset>) -> GatewayResult<()> {
        Err(self.not_applicable("проверка налогов токена и крючков пулов"))
    }

    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        Err(self.not_applicable("список видов пулов DEX"))
    }

    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        Err(self.not_applicable("список каналов отправки транзакций"))
    }

    async fn check_send_channel(&self, _id: &str) -> GatewayResult<ConnectionCheck> {
        Err(self.not_applicable("проверка канала отправки транзакций"))
    }

    // Решение 125: запись окна — tap.rs (кадры стакана — ws_conn.rs, лента и изменения — feed.rs, tap_snap.rs).
    async fn window_tap(
        &self,
        asset: &crate::core::types::Pair,
        sink: crate::gateway::tap::TapSink,
    ) -> GatewayResult<crate::gateway::tap::TapInfo> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        tap::start(&self.ctx, asset, sink)
    }

    async fn window_untap(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        tap::stop(&self.ctx, asset);
        Ok(())
    }

    fn decode_tap(
        &self,
        stream: crate::gateway::tap::TapStream,
        data: &crate::gateway::tap::TapData,
    ) -> GatewayResult<crate::core::types::TapDecoded> {
        tap::decode(stream, data)
    }

    /// Решение 202: отписка одной пары есть (event unsubscribe), см. ws_conn.rs. Решение 213: scheduled = false —
    /// документация Gate НЕ говорит, что spot.order_book шлёт кадр без изменений книги (venue.book_interval — частота
    /// обновлений), а живые данные 07.11 это опровергли: у неликвидных пар (AIL, KILO, PELL, U, XCV) поле update ответа
    /// GET /spot/order_book старше 1,5–6,5 ч, кадров нет при подписке со status success. Тишина пары подтверждается
    /// по REST (confirm = true, book_version.rs), вслепую не переподписывается.
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: версия стакана пары по REST (book_version.rs).
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        book_version::book_version(&self.ctx, on).await
    }

    /// Решение 213: тихая пара подтверждена — стакан свежий в котировке до until_ms (book.rs, confirm).
    fn book_confirmed(&self, on: &crate::core::types::Pair, until_ms: i64) {
        if self.symbols.quote.sure(ctx::ID, on.cash()).is_err() {
            return;
        }
        self.books.confirm(on, until_ms);
    }

    /// Решение 367 (повторное ревью t163, Б1): снять подтверждение тихой пары (book.rs unconfirm).
    fn book_unconfirmed(&self, on: &crate::core::types::Pair) {
        if self.symbols.quote.sure(ctx::ID, on.cash()).is_err() {
            return;
        }
        self.books.unconfirm(on);
    }

    async fn resubscribe_pair(&self, conn: &str, on: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        use crate::gateway::feed_health::Cmd;
        self.books
            .feed
            .command(self.id(), conn, Cmd::Resub(on.clone()))
    }

    async fn reconnect_conn(&self, conn: &str) -> GatewayResult<()> {
        use crate::gateway::feed_health::Cmd;
        self.books.feed.command(self.id(), conn, Cmd::Reconnect)
    }
}

#[cfg(test)]
impl Gate {
    /// Адаптер с готовой ставкой пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str) -> Self {
        let x = Self::new(ctx);
        x.fees.known(symbol);
        x
    }
}

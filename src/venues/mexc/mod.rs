//! Файл: venues/mexc/mod.rs
//! Что делает: адаптер биржи MEXC (спот, API v3) — реализация контракта gateway/contract.rs (решение 107).
//! Всё общение с MEXC — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «mexc», feed.stale_after_ms; секреты mexc.api_key, mexc.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации MEXC (https://www.mexc.com/api-docs/spot-v3/introduction). Ссылки — в шапке
//! каждого файла и в README.md этой папки. Фондового счёта у MEXC в документации API нет. Счёт зачисления депозита —
//! выбор пользователя в аккаунте: Spot или Futures (справка MEXC «What is a Crypto Deposit?»,
//! https://www.mexc.com/support/articles/17827791509026: «You can choose to deposit tokens into either your Spot Account
//! or Futures Account»); в Spot V3 API этот выбор не читается. Тигран 28.11.2026 подтвердил: в аккаунте бота
//! депозит зачисляется на Spot (стоит по умолчанию) — supports_settlement_credit = true.
//!
//! Расчётный круг USDC Base (gateway/contract.rs): ордер конверсии — trade.rs + settle_order.rs, вывод —
//! transfers.rs + resolve.rs, зачисление — сразу на Spot по решению Тиграна 28.11 (см. выше).

pub mod account;
pub mod account_update;
pub mod all_balances;
pub mod book;
pub mod book_print;
pub mod book_rest;
pub mod ctx;
pub mod delist;
pub mod deposit_addr;
pub mod deposit_hold;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod errors_fail;
pub mod fast_book;
pub mod fast_pair;
pub mod fast_resync;
pub mod fast_snap;
pub mod fast_stats;
pub mod feed;
pub mod fees;
pub mod fills;
pub mod futures_rest;
pub mod history;
mod history_coin;
mod history_norm;
pub mod ip_weight;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod price_band;
pub mod proto;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod settle_order;
pub mod subs;
pub mod symbols;
pub mod symbols_parse;
pub mod tap;
pub mod tap_snap;
pub mod trade;
pub mod transfers;
pub mod user_key;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
pub mod ws;
pub mod ws_conn;
pub mod ws_out;
pub mod ws_sess;
pub mod ws_sess_ack;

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

/// Адаптер MEXC.
pub struct Mexc {
    ctx: Ctx,
    /// Текущая подписка: задачи соединений и обновление справочника пар (subs.rs).
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    /// Коды сетей (netWork) → отображаемые имена и кэш справочника (wallet.rs).
    nets: Networks,
    /// Адреса депозита в памяти (deposit_addr.rs, решение 118 Я-5).
    addrs: DepositAddrs,
}

impl Mexc {
    /// Создаёт адаптер. Ничего не подключает: соединения открываются по запросу ядра.
    pub fn new(ctx: Ctx) -> Self {
        Self {
            ctx,
            subs: Subs::default(),
            symbols: Symbols::default(),
            books: Books::default(),
            fees: Fees::default(),
            nets: Networks::default(),
            addrs: DepositAddrs::default(),
        }
    }

    /// Ответ «не применимо» для функций контракта, которых у биржи нет (они только у DEX).
    /// Принимает: что именно не применимо. Возвращает: ошибку NotApplicable с площадкой MEXC.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("MEXC — биржа: {what} к ней не применимо"),
        ))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &crate::core::types::Pair) -> Option<Pair> {
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash()).ok()?;
        let tif = self.ctx.text("venue.order_type").ok()?;
        Some(Pair {
            ioc: is_ioc(&tif),
            up: tick_up(r.tick_size),
            step: r.step_size,
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p, &tif).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for Mexc {
    /// Отпечаток публичного ключа mexc.api_key — идентичность торгового счёта (gateway/settlement_intent.rs).
    /// Ошибки: NotConfigured — ключ не задан.
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }

    /// Символ заявки равен символу пары asset/quote из exchangeInfo (settle_order::matches).
    /// https://www.mexc.com/api-docs/spot-v3/market-data-endpoints/exchange-information
    fn matches_settlement_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        settle_order::matches(&self.ctx, &self.symbols, p, asset, quote)
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    /// Только GET: окончательный ордер по orderId / origClientOrderId (settle_order.rs).
    /// https://www.mexc.com/api-docs/spot-v3/spot-account-trade/query-order
    async fn inspect_settlement_order(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        settle_order::inspect(&self.ctx, req, p).await
    }

    /// Вывод: свой withdrawOrderId (параметр POST /api/v3/capital/withdraw) сохраняется до POST (transfers.rs);
    /// после потери ответа — поиск по полю withdrawOrderId ответа GET /api/v3/capital/withdraw/history (resolve.rs).
    /// https://www.mexc.com/api-docs/spot-v3/wallet-endpoints/withdrawnew
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }

    /// Да — решение Тиграна 28.11.2026: в аккаунте MEXC депозит зачисляется на Spot (стоит по умолчанию); совпадает
    /// с прежним поведением deposit_to_trading (None — переводить нечего, продажа со спота).
    /// Справка MEXC https://www.mexc.com/support/articles/17827791509026: счёт зачисления — выбор в аккаунте (Spot или
    /// Futures), через Spot V3 API не читается. Условие: если в аккаунте выбрать Futures — круг ломается (USDC уйдёт
    /// на фьючерсный счёт), и этот флаг нужно вернуть в false.
    fn supports_settlement_credit(&self) -> bool {
        true
    }

    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(account::check(&self.ctx).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets, &self.symbols).await
    }

    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, &self.nets, &self.symbols, ticker).await
    }

    async fn subscribe_market(
        &self,
        assets: Vec<crate::core::types::Pair>,
        loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        // Решение 770: валюты, пары к которым нужны ядру; пара в другой — отказ всей подписке, набор остаётся прежним.
        self.symbols.quote.take(ctx::ID, loaded, &assets)?;
        // Решение 513: события venue.waf_blocked / venue.waf_cleared — через канал событий ядра (gateway/waf_block.rs).
        crate::gateway::waf_block::set_out(ctx::ID, out.clone());
        let parts = Parts {
            ctx: self.ctx.clone(),
            symbols: self.symbols.clone(),
            books: self.books.clone(),
            fees: self.fees.clone(),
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

    /// Решение 513: локальная предпосылка REST-стакана — ставка комиссии пары в памяти (fees.rs). Нет — StaleData без
    /// HTTP (живой случай 08.12: GET /api/v3/depth USDCUSDT уходил на каждом тике, а book::frozen отказывал по ставке).
    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.fees.get(&self.ctx, &self.ctx.symbol(asset)?)?;
        Ok(())
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot (GET
    /// /api/v3/depth, вес 3), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let book = book_print::snapshot(&self.ctx, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 751: глубже обычного стакана — ступени book_print::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_print::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /api/v3/depth (вес 3); комиссия — тот же план (book.rs
    /// frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let sent = chrono::Utc::now();
        let book = book_print::snapshot_rows(&self.ctx, asset, rows.into()).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
        Ok(deep_book::snapshot(f, sent, rows, book_print::DEEP_SEEN))
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — последняя цена × доля (price_band.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /api/v3/order",
            low: crate::venues::band_low::any_price,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { self.price_band(&a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /api/v3/order, type MARKET).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self
            .books
            .freeze(&self.ctx, &self.fees, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        market_sell::sell(&self.ctx, &self.symbols, req, top).await
    }

    /// Решение 770: recvWindow — не больше 60 000 мс; метка опережает часы биржи меньше чем на 1 с («timestamp < (serverTime + 1000)»,
    /// https://www.mexc.com/api-docs/spot-v3/introduction); ордер — 7 дней: https://mexcdevelop.github.io/apidocs/spot_v3_en/ ,
    /// https://www.mexc.com/api-docs/spot-v3/spot-account-trade/query-order
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(60, 1, 7 * 24))
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready), и пробный ордер, если включён
    /// (order_rules::check). Решение 412: пробный — только здесь, перед настоящим ордером его нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::check(&self.ctx, &self.symbols, req).await
    }

    /// Решение 392 (t180): ценовой коридор лимитного ордера — price_band.rs (PERCENT_PRICE_BY_SIDE × lastPrice).
    async fn price_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::price_band::PriceBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        price_band::read(&self.ctx, &self.symbols, asset).await
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req).await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref, None).await
    }
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        resolve::status_for(&self.ctx, &self.nets, created).await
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

    fn finds_withdrawal_by_transfer(&self) -> bool {
        true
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
        let (ctx, addrs, nets) = (&self.ctx, &self.addrs, &self.nets);
        deposit_addr::deposit_address(ctx, addrs, nets, &self.symbols, asset, network).await
    }

    /// Наружу — запись в виде заявки: тикер монеты запроса и сеть кодом справочника (history_norm.rs deposit).
    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        let mut t = deposits::deposit_status(&self.ctx, asset, tx_hash).await?;
        self.nets
            .normalize(|names, history| history_norm::deposit(names, history, asset, &mut t));
        Ok(t)
    }

    /// Решение 226: делистинги — признаки риска делистинга пар GET /api/v3/exchangeInfo (st, status, tradeSideType;
    /// delist.rs), без времени — монета на MEXC не торгуется.
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    /// Решение 150: предварительно зачисленные депозиты (deposit/hisrec, статус 9) — их нельзя вывести.
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<crate::core::types::WithdrawHold> {
        deposit_hold::withdraw_hold(&self.ctx, &self.nets).await
    }

    /// Решение 144: панель «Балансы» — счета «Спот» и «Фьючерсы» параллельно (all_balances.rs), только чтение.
    async fn account_balances(&self) -> GatewayResult<Vec<crate::core::types::AccountBalances>> {
        Ok(all_balances::all(&self.ctx).await)
    }

    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: rust_decimal::Decimal,
    ) -> GatewayResult<Option<String>> {
        // Фондового счёта у MEXC в документации API нет, переводить нечего. Счёт зачисления (Spot или Futures) —
        // выбор в аккаунте MEXC (шапка файла); внутреннего перевода бот не делает (поведение прежнее).
        let _ = (asset, amount);
        Ok(None)
    }

    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        _amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet::withdraw_cost(&self.ctx, &self.nets, &self.symbols, asset, network).await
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

    // Решение 125: запись окна — tap.rs (кадры стакана — ws_conn.rs, лента сделок и изменения стакана — feed.rs, tap_snap.rs).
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

    /// Решение 202 (для всех бирж, Тигран 08.11): свежесть соединений и пар стаканов (ws_conn.rs, gateway/feed_reg.rs).
    /// - scheduled = false: частота частичного стакана spot@public.limit.depth.v3.api.pb в документации не указана
    ///   (Partial Book Depth Streams, https://www.mexc.com/api-docs/spot-v3/websocket-market-streams/
    ///   partial-book-depth-streams), что кадр идёт и без изменений книги — не сказано;
    /// - per_pair = true: отписка одной подписки — {"method":"UNSUBSCRIPTION"} (Live Subscription/Unsubscription to Data
    ///   Streams), см. ws_conn.rs;
    /// - confirm = true (решение 213, по содержимому — Тигран 08.11): номер не сравнивается — поле version кадра
    ///   частичного стакана описано только как «Version number», связи с lastUpdateId ответа GET /api/v3/depth в
    ///   документации нет (с lastUpdateId связаны только fromVersion / toVersion канала изменений spot@public.aggre.depth
    ///   — «How to Properly Maintain a Local Copy of the Order Book»); сравниваются первые venue.depth_levels уровней
    ///   ответа REST и стакана в памяти (book_print.rs, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs).
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        book_print::book_version(&self.ctx, &self.books, on).await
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

    /// t79 (Тигран 10.11: согласовано): тихая пара «книга не менялась с переподписки» — уровни того же ответа REST
    /// стаканом пары (book_rest.rs put_rest: время кадра — получение ответа, свежесть — book.rs freeze).
    fn book_from_rest(
        &self,
        on: &crate::core::types::Pair,
        levels: &crate::gateway::feed_health::BookPrint,
        sent_ms: i64,
        recv_ms: i64,
    ) -> GatewayResult<crate::core::types::OrderBook> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        self.books
            .put_rest(self.id(), on, levels, sent_ms, recv_ms)
            .map_err(|why| {
                self.ctx.tag(crate::gateway::errors::GatewayError::new(
                    crate::gateway::errors::ErrorCode::StaleData,
                    None,
                    format!("MEXC {on}: {why}"),
                ))
            })
    }

    /// Решение 202: переподписать одну пару в её соединении (UNSUBSCRIPTION + SUBSCRIPTION, ws_conn.rs).
    async fn resubscribe_pair(&self, conn: &str, on: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        use crate::gateway::feed_health::Cmd;
        self.books
            .feed
            .command(self.id(), conn, Cmd::Resub(on.clone()))
    }

    /// Решение 202: переподключить одно соединение с теми же парами (ws.rs подключается заново).
    async fn reconnect_conn(&self, conn: &str) -> GatewayResult<()> {
        use crate::gateway::feed_health::Cmd;
        self.books.feed.command(self.id(), conn, Cmd::Reconnect)
    }
}

#[cfg(test)]
impl Mexc {
    /// Адаптер с готовой ставкой пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str) -> Self {
        let x = Self::new(ctx);
        x.fees.known(symbol);
        x
    }
}

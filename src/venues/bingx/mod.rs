//! Файл: venues/bingx/mod.rs
//! Что делает: адаптер биржи BingX (спот) — реализация контракта gateway/contract.rs.
//! Всё общение с BingX — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «bingx», feed.stale_after_ms; секреты bingx.api_key, bingx.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации BingX (CLAUDE.md, решение 23). Ссылки — в шапке каждого файла
//! и в README.md этой папки.

pub mod account;
pub mod account_update;
pub mod all_balances;
pub mod all_balances_parse;
pub mod book;
pub mod book_print;
pub mod book_rest;
pub mod ctx;
pub mod delist;
pub mod deposit_addr;
pub mod deposit_hold;
pub mod depth;
pub mod errors;
pub mod feed;
pub mod fees;
pub mod fees_pause;
pub mod fund_lookup;
pub mod fund_move;
pub mod market;
pub mod market_sell;
pub mod num;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod rate_block;
pub mod rate_pause;
pub mod resolve;
pub mod listen_mask;
pub mod rest;
pub mod settle;
pub mod subs;
pub mod symbols;
pub mod symbols_qty;
pub mod tap;
pub mod tap_diff;
pub mod trade;
pub mod transfers;
pub mod user_key;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
pub mod withdraw_turn;
pub mod ws;
pub mod ws_conn;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side,
    TradeRequest, TradeResult, Transfer, VenueId, WithdrawRequest,
};
use crate::gateway::contract::{
    AccountRole, ConnectionCheck, DexFamily, LocalSellOrder, LocalSellRules, Venue, VenueKind,
};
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

/// Адаптер BingX.
pub struct Bingx {
    ctx: Ctx,
    /// Текущая подписка: задачи соединений и обновление справочника пар (subs.rs).
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    /// Адреса депозита в памяти (deposit_addr.rs, решение 118 Я-5).
    addrs: DepositAddrs,
}

impl Bingx {
    /// Создаёт адаптер. Ничего не подключает: соединения открываются по запросу ядра.
    pub fn new(ctx: Ctx) -> Self {
        Self {
            ctx,
            subs: Subs::default(),
            symbols: Symbols::default(),
            books: Books::default(),
            fees: Fees::default(),
            addrs: DepositAddrs::default(),
        }
    }

    /// Справочник пар адаптера (общий: клон делит те же данные). Тесты кладут в него записанный ответ common/symbols
    /// (Symbols::load) — проверка ордера check_order идёт по нему без сети. Ошибок нет.
    pub fn symbols(&self) -> Symbols {
        self.symbols.clone()
    }

    /// Ответ «не применимо» для функций контракта, которых у биржи нет (они только у DEX).
    /// Принимает: что именно не применимо. Возвращает: ошибку NotApplicable с площадкой BingX.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("BingX — биржа: {what} к ней не применимо"),
        ))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &crate::core::types::Pair) -> Option<Pair> {
        let r = self.symbols.get_for(&self.ctx, asset, asset.cash()).ok()?;
        let tif = self.ctx.text("venue.order_time_in_force").ok()?;
        Some(Pair {
            ioc: is_ioc(&tif),
            up: tick_up(r.tick_size),
            step: r.step_size,
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for Bingx {
    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Расчётный круг: отпечаток публичного ключа API (bingx.api_key) — идентичность торгового счёта после рестарта
    /// (gateway/settlement_intent.rs::account). Ошибки: ключ не задан (NotConfigured), хранилище секретов закрыто.
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }

    /// Символ сохранённой заявки = «asset-quote» (settle.rs::matches).
    fn matches_settlement_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        settle::matches(p, asset, quote)
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    /// Только GET: окончательный ордер по своему ID; открытый — None (остаётся на сверке). settle.rs::inspect.
    async fn inspect_settlement_order(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        settle::inspect(&self.ctx, &self.symbols, req, p).await
    }

    /// Вывод USDC по Base: свой withdrawOrderId («Customer-defined withdrawal ID», POST
    /// /openApi/wallets/v1/capital/withdraw/apply) сохраняется до POST (transfers.rs); после потери ответа — поиск в
    /// GET /openApi/api/v3/capital/withdraw/history по withdrawOrderId (resolve.rs), статус — по id (transfers.rs).
    /// https://github.com/BingX-API/api-ai-skills/blob/main/skills/spot-wallet/api-reference.md (разделы 2 и 4),
    /// docs-v3 Account and Wallet → «Withdraw», «Withdraw records».
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }

    /// Зачисление расчётного круга Base доводится до спота: в круге Base после каждого зачисления на биржу ядро само
    /// вызывает Venue::deposit_to_trading (решение 102, решение Тиграна 28.11.2026), а перевод фонд → спот у BingX
    /// выполняет fund_move.rs по venue.deposit_to_spot [bingx] (POST /openApi/api/asset/v1/transfer, fromAccount=fund,
    /// toAccount=spot — docs-v3 «Asset Transfer New», https://bingx-api.github.io/docs-v3/; api-ai-skills
    /// https://github.com/BingX-API/api-ai-skills/blob/main/skills/fund-account/api-reference.md).
    fn supports_settlement_credit(&self) -> bool {
        true
    }

    /// Решение 521: коридор продажи BingX не читается — справка: «Minimum Order Price for a Single Sell Order = Opening Price × 1/Y», Y «adjusted in real
    /// time», в /openApi/spot/v1/common/symbols полей Y нет. Явно: NotApplicable (ядро продаёт кнопкой как раньше,
    /// отказ биржи разбирает существующий код). Источник: https://bingx.com/en/support/articles/11263025438991,
    /// https://bingx-api.github.io/docs/#/en-us/spot/market-api.html (Spot trading symbols).
    async fn sell_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::sell_band::SellBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let _ = asset;
        Err(crate::gateway::errors::GatewayError::new(
            crate::gateway::errors::ErrorCode::NotApplicable,
            Some(self.id()),
            "BingX: коэффициент Y коридора цены в API не отдаётся (справка 11263025438991)",
        ))
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(account::check(&self.ctx).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx).await
    }

    /// Решение 175: делистинги — пары в статусе 29 «pre-delisted» справочника пар (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    /// Одна монета — config/getall?coin= (решение 113, wallet.rs).
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, ticker).await
    }

    async fn subscribe_market(
        &self,
        assets: Vec<crate::core::types::Pair>,
        loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        // Решение 770: валюты, пары к которым нужны ядру; пара в другой — отказ всей подписке, набор остаётся прежним.
        self.symbols.quote.take(ctx::ID, loaded, &assets)?;
        // Решение 244: событие venue.rate_limited при HTTP 418 — через канал событий ядра (rate_pause.rs).
        rate_pause::set_out(out.clone());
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

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot
    /// (GET /openApi/spot/v1/market/depth), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let book = book_print::snapshot(&self.ctx, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 513 (как у Gate и MEXC): локальная предпосылка REST-стакана — ставка комиссии пары в памяти (без неё
    /// book::frozen откажет уже после HTTP). Нет — StaleData без запроса. Только память. Ошибки: StaleData, справочник.
    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.fees.get(&self.ctx, &self.ctx.symbol(asset)?)?;
        Ok(())
    }

    fn local_sell_rules(&self, order: &dyn Fn() -> Option<LocalSellOrder>) -> LocalSellRules {
        // Решение 770: на валюту, которой адаптер не держит, — «не знаю».
        let Some(order) = order().filter(|o| self.symbols.quote.sure(ctx::ID, o.asset.cash()).is_ok()) else {
            return LocalSellRules::Unknown;
        };
        order_rules::local_sell(
            &self.ctx,
            &self.symbols,
            &order.asset,
            order.qty,
            order.worst.get(),
            order.best_bid.get(),
        )
    }

    /// Решение 751: глубже обычного стакана — ступени book_print::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_print::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /openApi/spot/v1/market/depth; комиссия — тот же план (book.rs
    /// frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let sent = chrono::Utc::now();
        let book = book_print::snapshot_rows(&self.ctx, asset, rows.into()).await?;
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
        // предел — в тексте отказа.
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /openApi/spot/v1/trade/order",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), band_sell::no_limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /openApi/spot/v1/trade/order, type MARKET).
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

    /// Решение 770: recvWindow — не больше 5000 мс; поиск по своему ID — 2 часа: https://github.com/bingx-api/api-ai-skills/blob/main/skills/spot-trade/api-reference.md
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(5, 5, 2))
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req)
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready). Пробного ордера у спота BingX нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, req).map(|_| ())
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, &self.symbols.quote, req).await
    }

    /// Решение 685: сколько ещё закрыт путь вывода по частоте (transfers.rs closed); пауза всей биржи 418 сюда не входит.
    fn withdraw_closed(&self) -> Option<crate::gateway::contract::WithdrawClosed> {
        transfers::closed()
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref).await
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
        resolve::trade(&self.ctx, &self.symbols, req, p).await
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
        deposit_addr::deposit_address(&self.ctx, &self.addrs, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        transfers::deposit_status(&self.ctx, asset, tx_hash).await
    }

    /// Решение 514: незавершённые депозиты держат любой вывод BingX (код 100437) — deposit_hold.rs.
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<crate::core::types::WithdrawHold> {
        deposit_hold::withdraw_hold(&self.ctx).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    async fn tradable_account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::tradable(&self.ctx).await
    }

    /// Решение 144: все счета BingX (спот, фонд, фьючерсы USDT-M / COIN-M / стандартные, обзор) — all_balances.rs.
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    /// Решение 174: роль счёта панели «Балансы» для кнопки «Продать» — названия те же, что в all_balances.rs: «Спот» и «Фонд (Funding)»; deposit_to_trading — fund → spot (fund_move.rs).
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            "Спот" => AccountRole::Trading,
            "Фонд (Funding)" => AccountRole::ToTrading,
            _ => AccountRole::Other,
        }
    }

    /// Решение 174: перевод со счёта ToTrading на торговый без условий deposit_to_trading (fund_move.rs).
    async fn move_to_trading(&self, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
        fund_move::transfer(&self.ctx, asset, amount).await
    }

    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: rust_decimal::Decimal,
    ) -> GatewayResult<Option<String>> {
        fund_move::to_spot(&self.ctx, asset, amount).await
    }

    /// Решение 577: поиск своего внутреннего перевода в истории биржи (fund_lookup.rs).
    async fn transfer_lookup(
        &self,
        q: &crate::gateway::fund_lookup::TransferQuery,
    ) -> GatewayResult<crate::gateway::fund_lookup::Found> {
        fund_lookup::lookup(&self.ctx, q.clone()).await
    }

    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet::withdraw_cost(&self.ctx, asset, network, amount).await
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

    // Решение 125: запись окна — tap.rs (кадры стакана — ws_conn.rs, лента сделок и изменения стакана — feed.rs).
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
    /// - scheduled = false: в описании Subscribe Market Depth Data (docs-v3) — push «every 300ms», но не «и без
    ///   изменений»; живая запись 2026-10-23 (tests/data/bingx/ws_spot_2026-10-23.jsonl, book.rs) — стакан приходит
    ///   только при изменении;
    /// - per_pair = true: отписка — reqType «unsub» (docs-v3, Spot → Websocket Market Data), см. ws_conn.rs;
    /// - confirm = true (решение 213, по содержимому): data.lastUpdateId кадра в ответе REST GET
    ///   /openApi/spot/v1/market/depth не имеет пары (там bids, asks, ts); сравниваются первые venue.depth_levels уровней
    ///   ответа и стакана в памяти (book_print.rs, core/feed_print.rs).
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

    /// Решение 213: тихая пара подтверждена — стакан свежий в котировке до until_ms (book.rs, confirm; действует, если
    /// задана venue.book_stale_ms).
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
                    format!("BingX {on}: {why}"),
                ))
            })
    }

    /// Решение 202: переподписать одну пару в её соединении (unsub + sub, ws_conn.rs).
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
impl Bingx {
    /// Адаптер с готовой ставкой пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str) -> Self {
        let x = Self::new(ctx);
        x.fees.known(symbol);
        x
    }
}

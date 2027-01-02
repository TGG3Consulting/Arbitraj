//! Файл: venues/bitget/mod.rs
//! Что делает: адаптер биржи Bitget (спот, Classic API v2) — реализация контракта gateway/contract.rs (решение 162).
//! Всё общение с Bitget — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «bitget», feed.stale_after_ms; секреты bitget.api_key, bitget.api_secret,
//! bitget.api_passphrase.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации Bitget Classic (https://www.bitget.com/docs/classic/catalog) и официальному SDK
//! github.com/BitgetLimited/v3-bitget-api-sdk. Classic v2 — для классического счёта (у UTA нет справочника монет с
//! сетями); «Проверить подключение» показывает режим счёта, UTA — отказ. Счета: спот (торговля) и фонд (p2p/funding) —
//! переводы между ними по настройкам (fund_move.rs). Ссылки и что не описано — README.md этой папки.

pub mod account;
pub mod all_balances;
pub mod book;
pub mod book_decided;
pub mod book_print;
mod classic_catalog;
pub mod ctx;
pub mod delist;
pub mod delist_ann;
pub mod deposit_addr;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod fees;
pub mod fund_lookup;
pub mod fund_move;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_fee;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod records;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod rest_book;
pub mod sign;
pub mod subs;
pub mod sell_band;
pub mod symbols;
pub mod symbols_parse;
pub mod trade;
pub mod transfers;
pub mod wallet;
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
use crate::gateway::contract::{AccountRole, ConnectionCheck, DexFamily, Venue, VenueKind};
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

/// Адаптер Bitget.
pub struct Bitget {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
}

impl Bitget {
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

    /// Ответ «не применимо» для функций контракта только для DEX.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("Bitget — биржа: {what} к ней не применимо"),
        ))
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
impl Venue for Bitget {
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
    /// Вывод USDC по Base: свой clientOid сохраняется до перевода и POST (transfers.rs), сверка после потери ответа —
    /// по clientOid в GET /api/v2/spot/wallet/withdrawal-records (resolve.rs). Ошибок нет.
    /// https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account (Withdraw, Get Withdrawal Records)
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }
    /// true — решение Тиграна 28.11.2026. Документация Classic счёт зачисления депозита не называет (ни Get Deposit
    /// Address, ни Get Deposit Records поля счёта не содержат; Modify Deposit Account — только запись). Поэтому в круге
    /// Base, как в BSC, ядро после зачисления вызывает deposit_to_trading, а Bitget переводит p2p → spot по
    /// venue.deposit_to_spot (решение 102, fund_move::to_spot). Ошибок нет.
    /// https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account (Deposit Address/Records, Transfer)
    fn supports_settlement_credit(&self) -> bool {
        true
    }
    /// Подготовленный символ проверяется по контракту спотового ордера. https://www.bitget.com/api-doc/spot/trade/Get-Order-Info
    fn matches_settlement_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        p.symbol
            .as_deref()
            .is_some_and(|s| s == format!("{asset}{quote}"))
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Решение 521: коридор продажи по нажатию человека — sell_band.rs (lastPr × (1 − sellLimitPriceRatio)).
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

    /// Решение 770: потока аккаунта у адаптера нет — изменений баланса он не присылает.
    fn silent_balance(&self) -> bool {
        true
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(account::check(&self.ctx).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets).await
    }

    /// Решение 113: у Bitget есть запрос одной монеты (GET /api/v2/spot/public/coins?coin=).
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
        // Решение 201: у котировки исполнения справочник догружается, если пары ещё нет (symbols.rs get_exec).
        let symbol = self
            .symbols
            .get_exec(&self.ctx, asset)
            .await?
            .symbol;
        // Решение 201: котировке исполнения при тихом или ещё не пришедшем стакане потока — снимок REST (rest_book.rs).
        // Решение 770: под «только память» (quote_stage.rs memory_only) снимка REST нет.
        if crate::gateway::patience::is_exec()
            && !crate::gateway::quote_stage::is_memory_only()
            && self.books.exec_needs_rest(&self.ctx, asset)
        {
            let book = rest_book::snapshot(&self.ctx, &symbol, asset).await?;
            // Снимок — и в память адаптера, и ядру (худшая цена ордера core/worst.rs берёт стакан ядра). Ядро
            // принимает событие асинхронно: если ордер успеет раньше — худшая цена по прежнему стакану ядра.
            if self.books.put_rest(book.clone())
                && let Some((tx, kept)) = self.subs.sender()
            {
                // Решение 324: через общий набор канала ядра — не обгонит ждущий кадр потока той же пары; BookOut —
                // один на подписку (ревью 324, Н1).
                let _ = kept.book(&tx, book.clone());
            }
            return book::priced(&self.ctx, &self.fees, &symbol, asset, side, qty, book);
        }
        self.books
            .quote(&self.ctx, &self.fees, &symbol, asset, side, qty)
            .await
    }

    /// Решение 217: снимок стакана монеты на момент решения (book.rs freeze_decided — копия того стакана, по которому
    /// котировали: поток или снимок REST котировки исполнения, решение 201; без запросов в пути сделки).
    /// Ошибки: как у котировки до прохода по уровням (стакана нет, устарел, комиссия, настройка).
    /// Решение 238: на пути ордера (gateway/patience.rs is_exec — core/exec_book.rs) — только стакан потока (book.rs
    /// freeze, мера venue.book_stale_ms) со справочником исполнения (symbols.rs get_exec, решение 201); устарел — ядро
    /// берёт снимок REST (quote_rest), а не снимок прошлой котировки по сроку feed.stale_after_ms (одна мера свежести).
    async fn quote_snapshot(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        if crate::gateway::patience::is_exec() {
            let symbol = self
                .symbols
                .get_exec(&self.ctx, asset)
                .await?
                .symbol;
            let f = self
                .books
                .freeze(&self.ctx, &self.fees, &symbol, asset, side)?;
            return Ok(std::sync::Arc::new(f));
        }
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        let f = self
            .books
            .freeze_decided(&self.ctx, &self.fees, &symbol, asset, side)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — rest_book.rs snapshot (GET
    /// /api/v2/spot/market/orderbook, «20 times/1s (IP)»), как у котировки исполнения решения 201: снимок — и в память
    /// адаптера (put_rest), и ядру; комиссия — тот же план (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self
            .symbols
            .get_exec(&self.ctx, asset)
            .await?
            .symbol;
        let book = rest_book::snapshot(&self.ctx, &symbol, asset).await?;
        if self.books.put_rest(book.clone())
            && let Some((tx, kept)) = self.subs.sender()
        {
            // Решение 324: через общий набор канала ядра — не обгонит ждущий кадр потока той же пары; BookOut —
            // один на подписку (ревью 324, Н1).
            let _ = kept.book(&tx, book.clone());
        }
        let f = book::frozen(&self.ctx, &self.fees, &symbol, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 513 (как у Gate и MEXC): локальная предпосылка REST-стакана — ставка комиссии пары в памяти (без неё
    /// book::frozen откажет уже после HTTP). Нет — StaleData без запроса. Только память. Ошибки: StaleData, справочник.
    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        self.fees.get(&self.ctx, &symbol)?;
        Ok(())
    }

    /// Решение 751: глубже обычного стакана — ступени rest_book::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, rest_book::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /api/v2/spot/market/orderbook; комиссия — тот же план (book.rs
    /// frozen). В память адаптера и ядру не кладётся (без put_rest): иначе 150 строк увидели бы сигналы и покупка.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self
            .symbols
            .get_exec(&self.ctx, asset)
            .await?
            .symbol;
        let sent = chrono::Utc::now();
        let book = rest_book::snapshot_rows(&self.ctx, &symbol, asset, rows.into()).await?;
        let f = book::frozen(&self.ctx, &self.fees, &symbol, asset, side, book)?;
        Ok(deep_book::snapshot(f, sent, rows, rows))
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — в тексте отказа, иначе последняя цена × (1 − sellLimitPriceRatio) (sell_band.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /api/v2/spot/trade/place-order",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { self.sell_band(&a).await.map(|b| b.map(band_sell::from_sell)) };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /api/v2/spot/trade/place-order, orderType market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        let symbol = self.symbols.rules(&self.ctx, &req.asset.ticker, &req.cash)?.symbol;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self.books.freeze(&self.ctx, &self.fees, &symbol, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        market_sell::sell(&self.ctx, &self.symbols, req, top).await
    }

    /// Решение 770: метка времени — в пределах 30 с от часов биржи, опережение не названо — ещё одно окно; история ордеров — 90 дней:
    /// https://www.bitget.com/docs/classic/rest-api , https://www.bitget.com/docs/catalog/classic-spot-trade/classic-spot-trade#get-history-orders
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(30, 30, 90 * 24))
    }

    /// Решение 770: есть ли ордер с этим своим ID — order_state.rs find.
    async fn find_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        sent: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<crate::gateway::order_proof::OrderFound> {
        order_state::find(&self.ctx, p, sent).await
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у Bitget нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, req)
            .await
            .map(|_| ())
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req).await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref).await
    }

    /// Запись вывода по orderId заявки — в виде заявки: тикер и сеть заявки (запись привязана к её orderId), окно
    /// поиска — от времени заявки (аудит круга Base 29.11.2026). Сырые chain/coin записи, если отличаются, — в журнал.
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        let since = Some(created.updated_at.timestamp_millis());
        let found =
            transfers::withdrawal_status_since(&self.ctx, &created.venue_ref, since).await?;
        let (t, note) = crate::venues::record_view::withdrawal_as_request(created, found);
        if let Some(n) = note {
            self.ctx
                .log(crate::storage::journal::Level::Info, "venue.transfer", n)
                .await;
        }
        Ok(t)
    }

    /// Решение 231: итог ордера с неизвестным исходом — resolve.rs.
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, req, p).await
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
        self.addrs.get(&self.ctx, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    /// Решение 144: все счета Bitget для панели «Балансы» — all_balances.rs (только чтение).
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    /// Решение 226: делистинги — offTime пар GET /api/v2/spot/public/symbols и анонсы делистинга (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx, None).await
    }

    /// Решение 113: баланс одной монеты — GET /api/v2/spot/account/assets?coin=.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(account::balances(&self.ctx, Some(asset))
            .await?
            .into_iter()
            .find(|b| b.asset.eq_ignore_ascii_case(asset)))
    }

    /// Решение 102: депозит на фонд — перевод на спот (venue.deposit_to_spot), fund_move.rs.
    /// Решение 174: роль счёта панели «Балансы» для кнопки «Продать» — названия те же, что в all_balances.rs: «Спот» и «Фонд (Funding/P2P)»; deposit_to_trading — p2p → spot (fund_move.rs).
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            "Спот" => AccountRole::Trading,
            "Фонд (Funding/P2P)" => AccountRole::ToTrading,
            _ => AccountRole::Other,
        }
    }

    /// Решение 174: перевод со счёта ToTrading на торговый без условий deposit_to_trading (fund_move.rs).
    async fn move_to_trading(&self, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
        fund_move::move_funds(
            &self.ctx,
            &asset.ticker,
            amount,
            fund_move::FUNDING,
            fund_move::SPOT,
        )
        .await
    }

    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: Decimal,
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

    /// Решение 202 (для всех бирж, Тигран 08.11): свежесть соединений и пар стаканов (ws_conn.rs, gateway/feed_reg.rs).
    /// - scheduled = false: Depth Channel (https://www.bitget.com/docs/classic/websocket/spot/public/Depth-Channel) —
    ///   «Default data push frequency for books, books5, books15 is 200ms», что кадр идёт и без изменений книги — не
    ///   сказано; живой случай RWA 06.11 (решение 201) — пара молчала 45–55 с при живом соединении;
    /// - per_pair = true: отписка — op «unsubscribe» (WebSocket intro, https://www.bitget.com/docs/classic/websocket/
    ///   intro), см. ws_conn.rs;
    /// - confirm = true (решение 213, по содержимому — Тигран 08.11): номер не сравнивается — seq описан только у кадра
    ///   WebSocket («It increases when the order book is updated»), связи seq с ответом GET /api/v2/spot/market/orderbook
    ///   в документации нет; в выписке ответа (rest_book.rs, docs/notes/bitget-analysis-2026-11-05.md §5) — asks, bids,
    ///   ts, номера книги нет; сравниваются первые venue.depth_levels уровней ответа REST и стакана в памяти
    ///   (book_print.rs, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        let catalog = self.symbols.dated_catalog();
        let now = std::time::Instant::now();
        let mut health = self.books.feed.health_for(false, true, true, pair);
        health.conns.retain_mut(|conn| {
            conn.pairs.retain(|pair| {
                catalog
                    .as_ref()
                    .and_then(|(c, _)| c.rule(&pair.pair.ticker, pair.pair.cash(), now))
                    .is_some_and(|r| r.tradable())
            });
            !conn.pairs.is_empty()
        });
        Some(health)
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs). Символ — из
    /// справочника пар (symbols.rs). Ошибки: пары нет в справочнике (BadResponse), как у book_print::book_version.
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &on.ticker, on.cash())?.symbol;
        book_print::book_version(&self.ctx, &self.books, &symbol, on).await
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

    /// Решение 202: переподписать одну пару в её соединении (unsubscribe + subscribe, ws_conn.rs).
    async fn resubscribe_pair(&self, conn: &str, on: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        use crate::gateway::feed_health::Cmd;
        if self.symbols.loaded_at().is_some() {
            self.symbols.rules(&self.ctx, &on.ticker, on.cash())?;
        }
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
impl Bitget {
    /// Адаптер с готовой ставкой и справочником пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str, pairs: &serde_json::Value) -> Self {
        let x = Self::new(ctx);
        x.symbols.load(symbols_parse::parse_list(pairs, "USDT").unwrap().0, chrono::Utc::now());
        x.fees.known(symbol);
        x
    }

    /// Кладёт кадр потока в память (venues/deep_tests/).
    pub(super) fn deep_put(&self, book: crate::core::types::OrderBook) {
        let now = chrono::Utc::now().timestamp_millis();
        self.books.put(book, std::sync::Arc::new(std::sync::atomic::AtomicI64::new(now)));
    }
}

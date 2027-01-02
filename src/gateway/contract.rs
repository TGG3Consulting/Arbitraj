//! Файл: gateway/contract.rs
//! Что делает: контракт адаптера площадки — набор функций, который обязан реализовать
//! каждый адаптер (биржа или DEX). Ядро видит площадки только через этот контракт.
//! Кто вызывает: шлюз (gateway/registry.rs). Реализуют: адаптеры в venues/.
//! От чего зависит: core/types, gateway/errors, gateway/events.
//! Настройки: у каждого адаптера свои (venue.<id>.*).
//!
//! Это стык: менять только через запрос на изменение стыка (docs/AGENTS.md).
//! Подробности — ARCHITECTURE.md, раздел «Контракт адаптера», и docs/ADAPTER_TEMPLATE.md.

use async_trait::async_trait;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, DexRoute, OwnPx, Pair, PoolDirectory, PoolKind,
    Quote, SendChannelInfo, Side, TradeRequest, TradeResult, Transfer, VenueId, WalletQueue,
    WithdrawRequest,
};

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::events::MarketEvent;

/// Вид площадки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VenueKind {
    /// Централизованная биржа (стакан, ордера, вывод и депозит).
    Cex,
    /// DEX в сети (пулы, свопы через свой кошелёк).
    Dex,
}

/// Локальная проверка правил первой лимитной продажи при выборе выхода из частичной покупки.
#[derive(Debug, PartialEq, Eq)]
pub enum LocalSellRules {
    /// Параметры проходят проверенные правила. Перед отправкой адаптер проверит их снова.
    Passed,
    /// Свежие правила однозначно отклоняют ордер с этими количеством и лимитной ценой.
    Rejected(String),
    /// Нет пригодного локального ответа. Сравнение путей сделки продолжается штатно.
    Unknown,
}

/// Параметры первой лимитной продажи до округления адаптером, по одному снимку стакана.
pub struct LocalSellOrder {
    pub asset: Pair,
    pub qty: Decimal,
    /// Решение 770: обе цены — в валюте пары, как в ордере.
    pub worst: OwnPx,
    pub best_bid: OwnPx,
}

/// Решение 174: роль счёта биржи из account_balances для кнопки «Продать» панели «Балансы».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountRole {
    /// Счёт, на котором биржа торгует (balances/balance контракта, ордер trade): монета продаётся прямо отсюда.
    Trading,
    /// Счёт, с которого move_to_trading адаптера перекладывает монету на торговый (у BingX — фонд → спот).
    ToTrading,
    /// Перевода с этого счёта на торговый в адаптере нет (фьючерсы, earn, сводные строки и т.п.).
    Other,
}

pub use super::deposit_claim::{DepositClaim, DepositSearch};

// Решение 579, этап 3 (Н9: contract.rs нетто ≤ 0): ConnectionCheck и SymbolRead — дословно в contract_types.rs.
use super::contract_types::no_dexdex;
pub use super::contract_types::{ConnectionCheck, SymbolRead, WithdrawClosed};

/// Вид пула, который умеет адаптер DEX: id области настроек «DEX» и что это.
/// Нужен интерфейсу, чтобы показать настройки dex.* по каждой DEX и виду пула.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DexFamily {
    /// Имя DEX. С решения 58 каждая DEX индексатора — своя строка таблицы сопоставления: dex = family = id DEX у
    /// индексатора (например «pancakeswap-v3-bsc»).
    pub dex: String,
    /// id области «DEX» для dex.kind, dex.pool_enabled и адресов контрактов (id DEX у индексатора).
    pub family: String,
    /// Вид пулов (dex.kind). None — вид не задан или не поддерживается (решение 128): id из справочника пулов или с
    /// уже заданными настройками — чтобы в интерфейсе можно было задать его dex.kind и адреса.
    pub kind: Option<PoolKind>,
    /// Название для интерфейса.
    pub title: String,
    /// Ссылки на официальную документацию (адреса контрактов).
    pub docs: Vec<String>,
}

/// Контракт адаптера. Все функции возвращают данные в формате ядра.
/// Ошибки площадки адаптер переводит в коды gateway/errors.rs.
/// Функция, которая к площадке не применима, честно отвечает ошибкой NotApplicable —
/// никаких выдуманных данных (CLAUDE.md, «Никаких моков и заглушек»).
#[async_trait]
pub trait Venue: Send + Sync {
    /// Идентификатор площадки. Не может ошибиться.
    fn id(&self) -> VenueId;

    /// Идентичность текущего торгового счёта, пригодная для сравнения после рестарта.
    fn settlement_account(&self) -> GatewayResult<String> {
        Err(GatewayError::new(
            ErrorCode::NotConfigured,
            Some(self.id()),
            "Не определена привязка расчётного счёта",
        ))
    }
    /// Решение 770: отпечаток счёта, на котором стоит ордер обмена. Читает его только обмен (core/cash_swap): после перезапуска ответ «ордера нет» верен лишь на том
    /// же счёте. По умолчанию — settlement_account; OKX отвечает здесь, а расчётный счёт по-прежнему не называет. Ошибки: счёт неизвестен.
    fn swap_account(&self) -> GatewayResult<String> {
        self.settlement_account()
    }
    /// Решение 770: биржа изменений баланса ядру не присылает, что бы ни стояло в venue.balance_events: потока аккаунта у адаптера нет. Обмен валют ждёт на ней деньги с
    /// паузой опроса, а не только по событию. По умолчанию — присылает, если настройка включена. Ошибок нет.
    fn silent_balance(&self) -> bool {
        false
    }
    /// Сохраняет реальный ID ордера конверсии до отправки и умеет сверить его после потери ответа.
    /// Биржа выдаёт native ID торгового счёта вместе со снимком. Для остальных площадок охват прежний.
    fn supports_cash_reservation(&self) -> bool {
        false
    }

    /// Проверка оригинального торгового accountId при восстановлении не зависит от текущих такс и стакана.
    /// Верхний предел подготовленной покупки вместе с таксой. Использует параметры из памяти.
    fn cash_opening_cap(
        &self,
        _ticker: &str,
        _currency: &str,
        _qty: Decimal,
        _worst: Decimal,
    ) -> Option<Decimal> {
        None
    }
    fn cash_order_cap(
        &self,
        _req: &TradeRequest,
        _p: &super::pending::PendingRef,
        _currency: &str,
    ) -> GatewayResult<Decimal> {
        Err(super::errors::GatewayError::new(
            super::errors::ErrorCode::NotApplicable,
            Some(self.id()),
            "Нет проверенного предела покупки",
        ))
    }
    async fn cash_identity(
        &self,
        _currency: &str,
    ) -> GatewayResult<crate::storage::cex_funds::Bucket> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Нет нативной идентичности торгового счёта",
        ))
    }
    /// Предел дебета включает комиссию. Только нативный ответ счёта может связывать проведённый ордер с free.
    async fn cash_balance(
        &self,
        _req: &TradeRequest,
        _lookup: &super::pending::PendingRef,
        _currency: &str,
    ) -> GatewayResult<(crate::storage::cex_funds::Balance, rust_decimal::Decimal)> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Нет источника баланса резерва для этого счёта",
        ))
    }

    /// Сверяет сохранённый символ реальной заявки с реквизитами расчётной пары.
    fn matches_settlement_order(
        &self,
        _pending: &super::pending::PendingRef,
        _asset: &str,
        _quote: &str,
    ) -> bool {
        false
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs, живая сделка
    /// 20261130124614370TOSHI): единица суммы исполнения пары asset-quote в котируемой валюте по справочнику пар площадки
    /// (шаг цены × шаг количества). Принимает: тикер монеты на площадке, котируемую валюту. Возвращает: единицу; None —
    /// площадка её не знает (DEX, пары нет в справочнике) — сумма остаётся как ответила площадка. Ошибок нет; настройки
    /// не читает (вызывается и после ордера, решение 398).
    fn quote_unit(&self, _asset: &str, _quote: &str) -> Option<Decimal> {
        None
    }

    /// Только GET: окончательное исполнение сохранённого ордера по своему ID и фактическому символу.
    async fn inspect_settlement_order(
        &self,
        _req: TradeRequest,
        _pending: &super::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Нет чтения окончательного исполнения по своему ID",
        ))
    }

    /// Зачисление на биржу доводится до торгового счёта: прямо или переводом deposit_to_trading, который ядро вызывает
    /// в круге Base после зачисления (core/settlement_to_trading.rs, решение Тиграна 28.11.2026).
    fn supports_settlement_credit(&self) -> bool {
        false
    }

    /// Сохраняет реальный ID вывода Base USDC до отправки и умеет сверить его после потери ответа.
    fn supports_settlement_withdrawal(&self) -> bool {
        false
    }

    /// Вид площадки. Не может ошибиться.
    fn kind(&self) -> VenueKind;

    /// Проверка подключения для кнопки в интерфейсе: ключи, права, доступность.
    /// Возвращает: ConnectionCheck. Ошибка — только если проверку невозможно выполнить.
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck>;

    /// Справочник: монеты площадки и их сети (ввод/вывод, комиссия вывода, адрес контракта).
    /// Возвращает: список по всем монетам и сетям. Ошибки: связь, ключ, разбор ответа.
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>>;

    /// Биржевых единиц спотового рынка на один токен контракта по правилам площадки.
    /// `asset.ticker` и `network` — имена этой биржи. Только память, без запроса в пути расчёта.
    /// None — площадка не задаёт самостоятельного коэффициента. Ошибка — её данные нельзя применять.
    fn market_units_per_raw(
        &self,
        _asset: &Asset,
        _network: &str,
        _withdrawing: bool,
    ) -> Result<Option<Decimal>, String> {
        Ok(None)
    }

    /// Единицы отображения на один токен контракта на свежем блоке сети (ERC-8056).
    /// Some(1) — масштабируемый токен с текущим коэффициентом 1; None — обычный ERC-20.
    /// Ошибка проверки метаданных не подтверждает единицу. Способ учёта монеты биржей проверяется отдельно.
    async fn scaled_token_unit(
        &self,
        _token: alloy_primitives::Address,
    ) -> GatewayResult<Option<Decimal>> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Площадка не читает единицу токена из контракта сети",
        ))
    }

    /// Блок, число знаков ERC-20 и активный множитель ERC-8056 из одного состояния сети.
    async fn settlement_profile(
        &self,
        _token: alloy_primitives::Address,
    ) -> GatewayResult<(u64, u8, Option<Decimal>)> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Площадка не читает единицы в сети",
        ))
    }

    /// Решение 561: symbol() токенов сети площадки на свежем блоке — для признака «единица тикера не подтверждена»
    /// (core/ticker_unit.rs; символ только сравнивается с тикером биржи, числа из него нет). По каждому токену свой итог
    /// (SymbolRead), сбой одного не губит соседей. По умолчанию — NotApplicable (биржи). Ошибки: NotConfigured, узел.
    async fn token_symbols(
        &self,
        _tokens: &[alloy_primitives::Address],
    ) -> GatewayResult<Vec<SymbolRead>> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Площадка не читает символы токенов сети",
        ))
    }

    /// UI-количество из подтверждённой квитанции зачисления raw_credited на выбранный кошелёк.
    /// None — площадка не располагает парным доказательством Transfer и TransferWithUIAmount.
    async fn confirmed_ui_credit(
        &self,
        _asset: &Asset,
        _tx_hash: &str,
        _raw_credited: Decimal,
    ) -> GatewayResult<Option<Decimal>> {
        Ok(None)
    }

    /// Две единицы одного перевода в сети привязанного кошелька и множитель
    /// на блоке операции. Для исходящего перевода допускается один получатель.
    async fn transfer_display_unit(
        &self,
        _asset: &Asset,
        _hash: &str,
        _raw: Decimal,
        _incoming: bool,
    ) -> GatewayResult<Option<(Decimal, Decimal)>> {
        Ok(None)
    }

    /// Refresh rates after a withdrawal's final fee disagrees with the announced tariff.
    /// Adapters that cache the complete directory update the affected network in their local copy too.
    async fn refresh_withdraw_tariff(
        &self,
        ticker: &str,
        _network: &str,
    ) -> GatewayResult<Vec<CoinNetworkInfo>> {
        self.coin_networks_of(ticker).await
    }

    /// Справочник одной монеты (решение 113): предпроверке сделки нужен свежий статус ввода/вывода одной монеты, а не
    /// всех монет биржи. По умолчанию — coin_networks() с фильтром по тикеру (у API нет запроса одной монеты — так
    /// у MEXC). Адаптер с таким запросом в официальной документации (BingX: config/getall?coin=) переопределяет.
    /// Принимает: тикер. Возвращает: сети монеты (пусто — монеты нет). Ошибки: как coin_networks.
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        Ok(self
            .coin_networks()
            .await?
            .into_iter()
            .filter(|i| i.asset.ticker == ticker)
            .collect())
    }

    /// Решение 387 (изменение стыка, ревью t172 Б1): сети одной монеты ДЛЯ ПРИЁМА депозита — ядро зовёт, когда у
    /// монеты-получателя в справочнике нет минимума депозита (core/deposit_min_ask.rs), чтобы следующий тик считался
    /// уже с минимумом. Отдельно от coin_networks_of: предпроверке вывода и подсказке имён сети лишние запросы не нужны.
    /// По умолчанию — NotApplicable: минимум — поле справочника сетей, ядро такую площадку больше не спрашивает.
    /// Переопределяет адаптер, у которого минимум приходит из другого запроса (Gate — адрес депозита).
    /// Принимает: тикер. Возвращает: сети монеты, как coin_networks_of (минимум — если площадка его дала).
    /// Ошибки: как coin_networks_of; NotApplicable — у площадки нет отдельного источника минимума.
    async fn deposit_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        let _ = ticker;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "минимум депозита у площадки — только в справочнике сетей",
        ))
    }

    /// Подписка на рыночные данные (стаканы или пулы) по списку пар (решение 770: монета и валюта пары).
    /// Принимает: пары; валюты, пары к которым адаптер держит в справочнике (пусто — одна валюта биржи, как раньше; набор задаст
    /// пакет П3.2); канал, куда адаптер шлёт события постоянно, пока жив канал.
    /// Возвращает: Ok после успешной подписки. Ошибки: связь, лимиты подписок.
    async fn subscribe_market(
        &self,
        assets: Vec<Pair>,
        loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()>;

    /// Решение 770 (критик П3.2, О4): тот же набор пар подписки в новом порядке мест — адаптер применит его при следующей своей
    /// пересподписке. Соединения и причина «нет места в каналах» не меняются: она — о той подписке, что идёт. Свой метод — только у биржи,
    /// где каналов на всё не хватает (Phemex); у остальных порядок ни на что не влияет. Ошибок нет.
    fn reorder(&self, _pairs: Vec<Pair>) {}

    /// Решение 579: прикрепить Площадку DEX — голова, канал ядра, кошельки, чаевые, книги RFQ без рыночной подписки
    /// (venues/bsc_dex/place.rs). Ядро зовёт у живой площадки DEX при смене пары (жива, cexless) — core/place_attach.rs;
    /// cexless — у сети нет живой биржи со строкой маппинга на этой DEX. Принимает: канал событий ядра, cexless.
    /// По умолчанию (биржи) — Ok, ничего. Ошибки bsc_dex: NotApplicable — площадка не жива (ядро повторит).
    async fn attach_place(
        &self,
        _out: mpsc::Sender<MarketEvent>,
        _cexless: bool,
    ) -> GatewayResult<()> {
        Ok(())
    }

    /// Решение 579: открепить Площадку DEX (площадка выключена). По умолчанию — Ok, ничего. Ошибок у bsc_dex нет.
    async fn detach_place(&self) -> GatewayResult<()> {
        Ok(())
    }

    /// Котировка на объём по текущим данным: монета, сторона, количество → Quote. Ошибки: нет данных, данные устарели.
    async fn quote(&self, asset: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote>;

    /// Решение 642: точка подбора объёма — цена и исполнимость те же, что у quote и quote_fills (DEX — с памятью). По умолчанию — они.
    async fn quote_for_size(&self, asset: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.quote(asset, side, qty).await
    }
    async fn quote_fills_for_size(&self, asset: &Pair, side: Side, qty: Decimal) -> GatewayResult<Decimal> {
        self.quote_fills(asset, side, qty).await
    }

    /// Решение 250: сколько из qty площадка исполнит целиком, без цены и затрат (доля глубины h, core/costs.rs). По умолчанию —
    /// fillable_qty полной котировки. Адаптер отвечает дешевле, только если ТОЧНО знает, что она дала бы fillable_qty ≥ qty
    /// (bsc_dex — quote/fills.rs). Принимает: монету, сторону, количество. Ошибки: как у quote.
    async fn quote_fills(&self, asset: &Pair, side: Side, qty: Decimal) -> GatewayResult<Decimal> {
        self.quote(asset, side, qty).await.map(|q| q.fillable_qty)
    }

    /// Решение 594: котировка продажи `q` после своих идущих продаж других монет `ahead` (по порядку): только средняя цена, не лучше
    /// прежней; только память. По умолчанию — `q`. Ошибки: NoRoute — обмен не исполним целиком (gateway/quote_ahead.rs EDGE, SHORT).
    fn quote_after(&self, q: &Quote, _ahead: &[super::quote_ahead::AheadSell]) -> GatewayResult<Quote> {
        Ok(q.clone())
    }

    /// Решение 680: полная котировка вне финала считается из памяти адаптера и не обращается к внешним источникам цены
    /// (RFQ, книги, агрегаторы) — ядро может вести две такие котировки одновременно (core/ride_pair.rs). Свой узел —
    /// не внешний источник. Принимает: монету, сторону. Возвращает: да / нет; по умолчанию — нет (котировки подряд).
    /// Только память. Ошибок нет.
    fn quote_local(&self, _asset: &Pair, _side: Side) -> bool {
        false
    }

    /// Решение 344 (задача t159, ревью t159 Б4, Н4): изломы кривой площадки по объёму монеты — объёмы, на которых у
    /// пулов МАРШРУТА котировки меняется кусок кривой (тик, конец бина, точка лесенки): точки подбора объёма
    /// (core/size_breaks.rs). Объём — монеты всей стороны: адаптер учитывает долю сплита, налог и крючок шага монеты,
    /// комиссию на вход у бинов при продаже. Только память адаптера. По умолчанию — пусто (изломы биржи — уровни стакана).
    /// Принимает: монету, сторону (покупка — монета на выходе пула), маршрут (Quote.route), наибольший объём, предел числа
    /// изломов. Возвращает: объёмы монеты по возрастанию. Ошибки: как у котировки до расчёта.
    async fn quote_breaks(
        &self,
        _asset: &Pair,
        _side: Side,
        _route: &DexRoute,
        _max_qty: Decimal,
        _limit: u32,
    ) -> GatewayResult<Vec<Decimal>> {
        Ok(Vec::new())
    }

    /// Решение 217: снимок данных котировки стороны на этот момент (gateway/frozen.rs) — у биржи копия стакана, у DEX
    /// состояния пулов. Только память адаптера: ядро берёт снимок на пути сделки (до ордера покупки), а считает по нему
    /// фоном. Принимает: монету, сторону. Ошибки: как у котировки до расчёта; NotApplicable — снимка у площадки нет.
    async fn quote_snapshot(
        &self,
        _asset: &Pair,
        _side: Side,
    ) -> GatewayResult<super::frozen::QuoteSnapshot> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!(
                "{}: снимок котировки площадкой не поддерживается",
                self.id().0
            ),
        ))
    }

    /// Проверяет локальные данные для исполнимой REST-котировки (только память); у Gate — ставка комиссии конкретной пары.
    fn rest_book_prerequisite(&self, _asset: &Pair) -> GatewayResult<()> {
        Ok(())
    }

    /// Решение 238 (Тигран 09.11, живой случай XTER 08.11: стакан MEXC 32 с, котировка прошла, ордер отказал «стакан
    /// устарел» и 3 пустых повтора): снимок стакана пары ПО REST — один публичный запрос стакана по официальной
    /// документации биржи (ссылка на раздел и лимит — в комментарии функции адаптера), комиссия — тот же план, что у
    /// quote_snapshot (одна формула, gateway/frozen.rs FrozenBook). Зовёт ядро (core/exec_book.rs), только на пути
    /// ордера и только если quote_snapshot ответил StaleData (кадр пары старше venue.book_stale_ms без подтверждения
    /// тихой пары, стакана нет, соединение молчит). В память адаптера снимок не обязан попадать: котировка и худшая цена
    /// ордера берут его из ядра (один снимок на оба шага). Принимает: монету (тикер площадки), сторону.
    /// Ошибки: NotApplicable — у площадки нет (DEX, по умолчанию); NotConfigured; связь, RateLimited, коды биржи;
    /// BadResponse — вид ответа; комиссия — как у quote_snapshot.
    async fn quote_rest(
        &self,
        _asset: &Pair,
        _side: Side,
    ) -> GatewayResult<super::frozen::QuoteSnapshot> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!(
                "{}: снимок стакана по REST площадкой не поддерживается",
                self.id().0
            ),
        ))
    }

    /// Решение 751: что биржа может дать глубже стакана, который уже есть у ядра (gateway/deep_book.rs). Принимает: сколько в нём
    /// строк покупателей, снимок ли это REST (quote_rest). По умолчанию — глубже взять нечем. Только память. Ошибок нет.
    fn deeper(&self, _seen: usize, _rest: bool) -> super::deep_book::Deeper {
        super::deep_book::Deeper::Unknown
    }

    /// Решение 751: самый полный стакан пары — один публичный запрос стакана на `rows` строк (ступень из deeper); комиссия — тот
    /// же план, что у quote_rest. Зовёт ядро (core/deep_book.rs), только у продажи и только когда обычного стакана не хватило на
    /// всё количество. В память адаптера и ядру (сигналы, покупка) не кладёт. Время снимка — отправка запроса.
    /// Ошибки: NotApplicable — глубже нечем (по умолчанию); прочие — как у quote_rest.
    async fn quote_deep(
        &self,
        _asset: &Pair,
        _side: Side,
        _rows: u32,
    ) -> GatewayResult<super::frozen::QuoteSnapshot> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("{}: полнее обычного стакана площадка не отдаёт", self.id().0),
        ))
    }

    /// Покупка или продажа: ордер на бирже или своп на DEX.
    /// Возвращает: фактический результат. Ошибки: отклонено, не исполнено, баланс, сеть.
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult>;

    /// Решение 268 (Тигран 14.11): РЫНОЧНАЯ ПРОДАЖА на бирже — ордер типа «market» на количество `req.qty` базовой
    /// монеты (округление до шага и пределы пары — как у лимитного ордера; `req.worst_price` в ордер не идёт — у
    /// рыночного ордера цены нет; свой ID ордера — свой на попытку, как у лимитного). Решение 662: адаптер вправе уменьшить
    /// количество до рыночного предела биржи — сколько продано, говорит filled_qty, статус — от отправленного количества. Ядро зовёт только у продажи
    /// сделки и только после отказа лимитного ордера кодом PriceOutOfRange, когда по свежему стакану продажа выгодна
    /// (core/sell_range.rs). Покупки рыночным ордером нет. Пробный ордер (venue.order_test_first) не делается.
    /// Параметры — только по официальной документации биржи (ссылка — в комментарии функции адаптера).
    /// Возвращает: факт — как у trade (исполнено / частично / не исполнено; суммы и комиссии — тем же разбором итога).
    /// Ошибки: как у trade, но НИКОГДА PriceOutOfRange (отказ рыночного ордера — OrderRejected: иначе повтор по кругу);
    /// по умолчанию NotApplicable — площадка рыночную продажу не умеет (DEX; биржа без подтверждённых параметров).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        let _ = req;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "площадка не умеет рыночную продажу",
        ))
    }

    /// Параметры со снимка вычисляются по запросу адаптера. Без локальных правил стакан не обходится.
    fn local_sell_rules(&self, _order: &dyn Fn() -> Option<LocalSellOrder>) -> LocalSellRules {
        LocalSellRules::Unknown
    }

    /// Решение 770, проект 6.3 (п. 5): ордер обмена валют до отправки — правила и округление настоящего ордера и свой ID. Ордера нет. Ядро пишет ответ в базу
    /// и только потом зовёт trade с этим запросом: ID в ордере — тот же (TradeRequest.client_id). Возвращает: запрос для trade и «чем найти».
    /// Ошибки: как у check_order — ордера не было; по умолчанию NotApplicable — обмена на этой площадке нет.
    async fn prepare_order(
        &self,
        req: TradeRequest,
    ) -> GatewayResult<(TradeRequest, super::pending::PendingRef)> {
        let _ = req;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "площадка не готовит ордер обмена со своим ID",
        ))
    }

    /// Решение 770, проект 6.6: чем доказать после перезапуска, что ордера обмена не было (gateway/order_proof.rs). None — биржа сроков не подтвердила:
    /// решает человек. Ошибок нет.
    fn order_proof(&self) -> Option<super::order_proof::OrderProof> {
        None
    }

    /// Решение 770, проект 6.6 (условие 2): знает ли биржа ордер с этим своим ID — только чтение, без отмены и ожидания. resolve_trade для этого не годится: сбой
    /// чтения и «ордера нет» у него неразличимы. Спрашивать, когда номер ордера неизвестен: названный номер уже значит, что ордер был. Принимает: «чем
    /// найти», когда ордер отправлен (начало окна поиска в истории). Возвращает: прочитанный ответ. Ошибки: не прочитали; по умолчанию NotApplicable —
    /// ответ «ордера нет» у этой биржи документами не назван: решает человек.
    async fn find_order(
        &self,
        pending: &super::pending::PendingRef,
        sent: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<super::order_proof::OrderFound> {
        let _ = (pending, sent);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "ответ «ордера нет» у площадки не подтверждён — исход проверяет человек",
        ))
    }

    /// Решение 770, П7.3: что биржа отвечает об ордере с этим своим ID — для бирж без find_order, чей resolve_trade прячет сбой чтения за «не найден». Одно чтение, без отмены и ожидания;
    /// зовёт только обмен. Доказательством «ордера не было» ответ не служит. Принимает: «чем найти». Ошибки: не прочитали; по умолчанию NotApplicable — сбой виден и в resolve_trade.
    async fn own_order(
        &self,
        pending: &super::pending::PendingRef,
    ) -> GatewayResult<super::order_proof::OwnOrder> {
        let _ = pending;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "отдельного вопроса об ордере по своему ID у площадки нет",
        ))
    }

    /// Проверка ордера без исполнения (решение 134): примет ли площадка ордер `req` (сторона, монета, количество,
    /// худшая цена) — по ТЕМ ЖЕ правилам, что адаптер применяет к настоящему ордеру (одна функция у обоих), и пробным
    /// ордером площадки, если он есть и включён настройкой. Ядро зовёт перед покупкой для стороны продажи биржи B.
    /// Возвращает: Ok — ордер пройдёт правила. Ошибки: точная причина (OrderRejected, NotConfigured, связь и др.);
    /// по умолчанию NotApplicable — площадка проверку не умеет (ядро считает это отказом: не торгуем вслепую).
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        let _ = req;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "площадка не умеет проверять ордер без исполнения",
        ))
    }

    /// Решение 392 (t180): ценовой коридор лимитного ордера пары сейчас (gateway/price_band.rs) — границы цены, за
    /// которыми биржа отклонит ВЕСЬ ордер. Ядро зовёт перед покупкой (core/price_band.rs) только у пары, у которой в
    /// справочнике есть правило коридора (SpotPairState.price_band). Опорная цена — так, как сказано в документации
    /// биржи (ссылка — в комментарии функции адаптера). Возвращает: Some — границы; None — сейчас коридор не действует
    /// (например, у биржи нет последней цены: по документации тогда ограничения нет). Ошибки: связь, ответ биржи; по
    /// умолчанию NotApplicable — коридор у площадки не читается (ядро считает как раньше, без коридора).
    async fn price_band(
        &self,
        asset: &Pair,
    ) -> GatewayResult<Option<super::price_band::PriceBand>> {
        let _ = asset;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки ценовой коридор ордера не читается",
        ))
    }

    /// Решение 521: нижняя граница цены ПРОДАЖИ сейчас (gateway/sell_band.rs) — лимитной и рыночной. Ядро зовёт ТОЛЬКО
    /// из обработчиков ручных кнопок продажи (core/sell_band.rs) — вход и автоматическая продажа его не читают. Решение 688:
    /// адаптеры HTX, Gate и Bitget зовут его и сами, только после отказа биржи по цене (venues/band_sell.rs).
    /// По умолчанию — из price_band (решение 392): биржи, у которых коридор уже читается, отдают его нижнюю границу
    /// продажи. Возвращает: Some — границы; None — коридор сейчас не действует. Ошибки: как у price_band (по умолчанию
    /// NotApplicable — коридор не читается: ядро продаёт как раньше).
    async fn sell_band(
        &self,
        asset: &Pair,
    ) -> GatewayResult<Option<super::sell_band::SellBand>> {
        Ok(self
            .price_band(asset)
            .await?
            .map(super::sell_band::SellBand::from_limit))
    }

    /// Фоновая read-only подготовка только на время предпроверки выбранного направления.
    /// Освобождение возвращённого объекта завершает интерес к этому кошельку и активу.
    fn warm_presell(&self, _asset: &Pair) -> Option<Box<dyn Send + Sync>> {
        None
    }

    /// Решение 234: симуляция продажи DEX ДО покупки — продажа `req` (сторона Sell, количество — ожидаемый приход, худшая
    /// цена и маршрут — как у настоящей продажи) собирается тем путём исполнения, которым пойдёт настоящая, кошельком
    /// этого вида площадки (вид на счёт сделки, for_account) и прогоняется симуляцией; ничего не отправляется.
    /// Возвращает: PresellOutcome::Done — выход после реального налога токена (ядро пересчитывает выгодность по нему);
    /// решение 380: PresellOutcome::Short — пополнить кошелёк в симуляции на весь объём нечем, и сколько можно проверить
    /// (ядро пересчитывает сделку на объём не больше этого и зовёт симуляцию снова).
    /// Ошибки: откат симуляции или отказ сборки — причина (NoRoute, QuoteMismatch, …); NotApplicable — площадка
    /// симуляцию не умеет или эту продажу без денег на кошельке не симулировать (причина в тексте).
    async fn dex_presell(
        &self,
        req: &TradeRequest,
    ) -> GatewayResult<crate::core::types::PresellOutcome> {
        let _ = req;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет симуляции продажи до покупки",
        ))
    }

    /// Решение 476 (Тигран 20.11, меняет решение 303): разрешения (approve) продажи `req` ЗАРАНЕЕ — пока монета идёт на
    /// кошелёк сделки (вид на счёт сделки, for_account): площадка собирает план продажи, как поставит его исполнение, и
    /// отправляет разрешения, которых ему не хватает сейчас; обмен не отправляется; horizon_s — сколько секунд ждать до
    /// продажи (срок нового разрешения должен его пережить). Возвращает: газ разрешений в BNB
    /// (None — отправлять было нечего). Ошибки: сбой сборки или отправки (газ уже отправленных — approve_gas_bnb);
    /// NotApplicable — площадка разрешений не знает.
    async fn dex_preapprove(
        &self,
        req: &TradeRequest,
        horizon_s: u64,
    ) -> GatewayResult<Option<Decimal>> {
        let _ = (req, horizon_s);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет разрешений заранее",
        ))
    }

    /// Вывод монеты с площадки на адрес. Для DEX — перевод из своего кошелька.
    /// Возвращает: созданный перевод. Ошибки: адрес, права, баланс, вывод закрыт.
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer>;

    /// Использует общий расчёт перечисляемой суммы из бюджета с фиксированной комиссией.
    /// Для такого адаптера перед выводом нужны свежие условия даже после загрузки старого справочника.
    fn use_net_withdrawal_budget(&self) -> bool {
        false
    }

    /// Вывод по тем же сетевым условиям, по которым было зарегистрировано ожидание зачисления.
    /// Остальные адаптеры сохраняют свой действующий порядок подготовки вывода.
    async fn withdraw_with_network(
        &self,
        req: WithdrawRequest,
        _network: &CoinNetworkInfo,
    ) -> GatewayResult<Transfer> {
        self.withdraw(req).await
    }

    /// Требуется ли до покупки проверить адрес получателя в адресной книге отправителя.
    fn requires_withdraw_destination_check(&self) -> bool {
        false
    }

    /// Can this sender need the actual DEX address for this coin/network? Most address books always do.
    /// A sender that only remembers past rejections can skip looking up unrelated wallets.
    async fn needs_withdraw_destination_address(
        &self,
        _asset: &Asset,
        _network: &str,
    ) -> GatewayResult<bool> {
        Ok(self.requires_withdraw_destination_check())
    }

    /// Local address rejection known to this sender also applies to CEX deposit addresses.
    fn checks_cex_withdraw_destination(&self) -> bool {
        false
    }

    /// Только чтение: разрешает ли площадка вывод данной монеты на адрес в указанной сети.
    async fn check_withdraw_destination(
        &self,
        _asset: &Asset,
        _network: &str,
        _address: &str,
    ) -> GatewayResult<()> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "проверка адреса вывода не поддерживается",
        ))
    }

    /// Решение 253: дождаться, пока купленная монета станет доступна для вывода (свободно на счёте вывода ≥ amount), но не
    /// дольше wait; ядро зовёт перед выводом, только если задана venue.withdraw_ready_wait_ms площадки. По умолчанию —
    /// площадка доступность не сообщает: сразу ready = None (ядро выводит сразу, как раньше). Binance — событие
    /// outboundAccountPosition потока аккаунта, по сроку — один запрос баланса REST (venues/binance/withdraw_ready.rs).
    /// Принимает: монету (тикер площадки), сумму вывода, срок ожидания. Возвращает: WithdrawReady.
    /// Ошибки: связь, ключи, ответ площадки (ядро тогда выводит сразу, причина — в хронологии).
    async fn withdraw_ready(
        &self,
        _asset: &Asset,
        _amount: Decimal,
        _wait: std::time::Duration,
    ) -> GatewayResult<crate::core::types::WithdrawReady> {
        Ok(crate::core::types::WithdrawReady::default())
    }

    /// Решение 685: закрыла ли площадка вывод нашего аккаунта по частоте запросов и на сколько ещё. Только память адаптера, без запросов
    /// и ожиданий: ядро спрашивает на каждом расчёте. Блокировка всей площадки (вместе с продажей) сюда не входит. По умолчанию —
    /// None: открыт или срок не известен — ядро ведёт себя, как раньше. Ошибок нет.
    fn withdraw_closed(&self) -> Option<WithdrawClosed> {
        None
    }

    /// Решение 253, дополнение t89 (Тигран 11.11): сколько прошло с последней своей исполненной сделки (покупки ИЛИ
    /// продажи) на площадке по этому активу — монете сделки или котируемой монете (USDT выручки). Ядро отсчитывает от неё
    /// паузу venue.withdraw_min_delay_ms перед ЛЮБЫМ выводом (возврат USDT, перегон), не только после покупки сделки.
    /// По умолчанию — площадка не сообщает (None): пауза — как раньше, только после покупки сделки. Binance — отметка
    /// адаптера после ордера (venues/binance/withdraw_ready.rs). Принимает: монету (тикер площадки). Ошибок нет.
    fn since_own_trade(&self, _asset: &Asset) -> Option<std::time::Duration> {
        None
    }

    /// Текущий статус вывода по идентификатору площадки.
    /// Возвращает: перевод с актуальным статусом. Ошибки: не найден, связь.
    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer>;

    /// Статус принятого вывода. Исходный ответ связывает id, монету и сеть с запросом.
    /// У площадок без сетевых имён монеты — обычный опрос по id, с теми же ошибками.
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        self.withdrawal_status(&created.venue_ref).await
    }

    /// Решение 231: окончательный итог ордера (свопа), чей исход был неизвестен, — по «чем найти» из ошибки
    /// (gateway/pending.rs), официальным запросом ордера площадки. Найден не окончательным — адаптер доводит его как
    /// обычный (ждёт, отменяет остаток — правило Тиграна). Принимает: исходный запрос, PendingRef.
    /// Возвращает: Some(итог) — как у trade (исполнено / частично / не исполнено, суммы, комиссии); None — пока не найден
    /// (ядро спросит ещё). Ошибки: сбой запроса (ядро спросит ещё); по умолчанию NotApplicable — однозначного способа
    /// нет, исход выясняет человек.
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        pending: &super::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        let _ = (req, pending);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "площадка не умеет искать ордер по своему ID — исход проверяет человек",
        ))
    }

    /// Решение 624: находит вывод по номеру перевода (deal_id запроса, без своего ID, с sent_at_s).
    fn finds_withdrawal_by_transfer(&self) -> bool {
        false
    }
    /// Решение 231: создан ли вывод с неизвестным исходом — по своему ID вывода или хешу (DEX). Возвращает: Some(перевод с ID
    /// площадки) — дальше обычный опрос статуса; None — пока не найден. Ошибки: сбой запроса (ядро спросит ещё); NotApplicable
    /// (и по умолчанию) — однозначного способа нет, исход выясняет человек.
    async fn resolve_withdraw(
        &self,
        req: WithdrawRequest,
        pending: &super::pending::PendingRef,
    ) -> GatewayResult<Option<Transfer>> {
        let _ = (req, pending);
        let text = "площадка не умеет искать вывод по своему ID — исход проверяет человек";
        Err(GatewayError::new(ErrorCode::NotApplicable, Some(self.id()), text))
    }

    /// Адрес для депозита монеты в указанной сети.
    /// Возвращает: адрес. Ошибки: ввод закрыт, сеть не поддерживается.
    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String>;

    /// Статус депозита по хешу транзакции в сети.
    /// Возвращает: перевод с актуальным статусом. Ошибки: не найден, связь.
    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer>;

    /// Поиск единственной завершённой сетевой записи по адресу, активу, сети,
    /// сумме и окну времени. Само совпадение не связывает депозит с отправителем.
    async fn recent_deposits(
        &self,
        _asset: &Asset,
        _search: &DepositSearch,
    ) -> GatewayResult<Vec<Transfer>> {
        Ok(Vec::new())
    }

    /// Реальный получатель ведёт привязку ERC-20 лога к конкретному выводу.
    fn needs_deposit_claim(&self, _asset: &Asset) -> bool {
        false
    }

    /// Индивидуальный факт только из подтверждённого статуса вывода, в единицах отправителя.
    /// None оставляет нормальный перевод доступным, неоднозначную пакетную квитанцию — на сверке.
    fn withdrawal_wire(&self, _created: &Transfer, _sent: &Transfer) -> Option<Decimal> {
        None
    }

    async fn deposit_status_for(
        &self,
        asset: &Asset,
        tx: &str,
        _claim: &DepositClaim,
        _event_amount: Option<Decimal>,
    ) -> GatewayResult<Transfer> {
        self.deposit_status(asset, tx).await
    }

    /// Балансы всех активов на площадке (или в кошельке для DEX).
    /// Ошибки: ключ, связь.
    async fn balances(&self) -> GatewayResult<Vec<Balance>>;

    /// Решение 144 (Тигран, 04.11): балансы ВСЕХ счетов площадки — спот, фьючерсы, фонд/funding, earn и др. — для панели
    /// «Балансы» интерфейса. Только чтение, на торговлю не влияет. Ошибка одного счёта — в его AccountBalances::error,
    /// остальные счета показываются. По умолчанию — один счёт «Спот» из balances().
    /// Возвращает: счета со строками. Ошибки: как balances (только если не прочитан ни один счёт).
    /// Счета, между которыми монету можно переместить для продажи.
    async fn tradable_account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        self.account_balances().await
    }

    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        let b = self.balances().await?;
        Ok(vec![AccountBalances {
            account: "Спот".into(),
            balances: b
                .into_iter()
                .filter(|x| !x.free.is_zero() || !x.locked.is_zero())
                .collect(),
            error: None,
            note: None,
        }])
    }

    /// Решение 174 (Тигран, 05.11.2026): роль счёта `account` (название — как его отдаёт account_balances) для кнопки
    /// «Продать» панели «Балансы»: торговый, перекладываемый на торговый методом deposit_to_trading, или ни тот, ни
    /// другой. По умолчанию — «Спот» торговый, прочие — Other (перевода нет). Адаптер с другим названием торгового счёта
    /// или с переводом фонд → торговый переопределяет. Ошибок нет.
    fn account_role(&self, account: &str) -> AccountRole {
        if account == "Спот" {
            AccountRole::Trading
        } else {
            AccountRole::Other
        }
    }

    /// Баланс одного актива (решение 113): на пути сделки нужна одна монета (BNB на газ, USDT перед покупкой), а не
    /// весь список. По умолчанию — balances() с фильтром (биржа: один REST и так отдаёт все активы). DEX переопределяет:
    /// один запрос к узлу вместо запроса по каждому токену. Строка — та же, что дал бы balances().
    /// Принимает: тикер. Возвращает: строку баланса; None — актива нет. Ошибки: как balances.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(self
            .balances()
            .await?
            .into_iter()
            .find(|b| b.asset == asset))
    }

    /// Решение 579 (этап 3, Р6): баланс кошелька для DEX ↔ DEX по ключу монеты — адресу «0x…» (core/venue_ticker.rs
    /// balance_key) или тикеру газа; монета не обязана быть в списке рынка. balance()/balances() CEX ↔ DEX не трогаются.
    /// По умолчанию — NotApplicable (биржи). Ошибки bsc_dex: ключ кошелька, узел.
    async fn cycle_balance(&self, _key: &str) -> GatewayResult<Option<Balance>> {
        Err(GatewayError::new(ErrorCode::NotApplicable, Some(self.id()), "Баланс DEX ↔ DEX — только у площадки DEX"))
    }

    /// Решение 150 (Тигран, 04.11.2026): что биржа сейчас держит от вывода, хотя на балансе это свободно (MEXC —
    /// предварительно зачисленные депозиты: торговать можно, выводить нельзя до полного числа подтверждений). Ядро
    /// вызывает перед покупкой с выводом (core/precheck_withdraw.rs).
    /// Решение 166 (Тигран, 05.11.2026): у ВСЕХ бирж — из официального источника площадки (удержания депозитов,
    /// квота вывода, «можно вывести» по счёту). По умолчанию — «неизвестно» без запросов (WithdrawHold::unknown): у
    /// площадки такого способа нет или он не описан в её документации; это НЕ «удержаний нет».
    /// Принимает: котируемую монету покупки (venue.quote_asset, например USDT) — для источников по одной монете.
    /// Возвращает: список удержаний (монета, сколько, почему) или «неизвестно». Ошибки: ключ, связь, разбор ответа.
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<crate::core::types::WithdrawHold> {
        Ok(crate::core::types::WithdrawHold::unknown(
            "в официальной документации площадки нет способа узнать, сколько можно вывести сейчас",
        ))
    }

    /// Решение 175 (Тигран, 05.11.2026): пары биржи в делистинге — тикер, символ, когда прекращаются торги и (если
    /// площадка сообщает) закрывается вывод, источник в API. Ядро опрашивает фоном (core/delist.rs, delist.refresh_s) и
    /// не торгует монету, если на любой стороне сделки она в делистинге и до него меньше delist.block_hours.
    /// По умолчанию — «неизвестно» без запросов (Delistings::unknown): у площадки нет официального источника или он не
    /// описан в её документации; это НЕ «делистингов нет». HTML-страницы объявлений не разбираются. Решение 226:
    /// метка риска делистинга пары (ST) и заголовки анонсов из API биржи (gateway/delist_ann.rs) — записи без времени;
    /// сбой второстепенного источника — Delistings::warnings, основной действует.
    /// Возвращает: список пар в делистинге или «неизвестно». Ошибки: связь, ключ, разбор ответа.
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        Ok(crate::core::types::Delistings::unknown(
            "в официальной документации площадки нет признака или времени делистинга пар в API",
        ))
    }

    /// Сколько стоит вывести монету с площадки: биржа — комиссия вывода из её API;
    /// DEX — газ перевода из кошелька (BNB) и налог токена на перевод.
    /// Принимает: монету, сеть, сумму. Возвращает: список затрат (Cost).
    /// Ошибки: нет данных, сеть не найдена, монета не проверена (DEX: CoinNotChecked).
    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        amount: Decimal,
    ) -> GatewayResult<Vec<Cost>>;

    /// Перепроверить налоги монет и крючки их пулов сейчас, не дожидаясь цикла (кнопка в интерфейсе).
    /// Результаты приходят событиями CoinCheck / PoolCheck в канал subscribe_market.
    /// Ошибки: NotApplicable — у площадки нет такой проверки (биржа).
    async fn recheck_coins(&self, assets: Vec<Asset>) -> GatewayResult<()>;

    /// Виды пулов, которые умеет адаптер DEX (для настроек dex.* в интерфейсе).
    /// Ошибки: NotApplicable — не DEX.
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>>;

    /// Каналы отправки транзакций, которые умеет адаптер (решение 41).
    /// Ошибки: NotApplicable — у площадки нет каналов отправки (биржа).
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>>;

    /// «Проверить подключение» одного канала отправки: адрес, ключ, сеть.
    /// Возвращает: ConnectionCheck. Ошибки: NotApplicable (биржа); неизвестный канал — NotConfigured.
    async fn check_send_channel(&self, id: &str) -> GatewayResult<ConnectionCheck>;

    /// Решение 132: вид площадки, привязанный к счёту (кошельку) DEX — им идут сделка, вывод, адрес депозита, балансы,
    /// очередь, исполнитель этого кошелька. Без привязки DEX — только чтение и симуляции (кошелёк строки «пробы»).
    /// Принимает: id счёта. Ошибки: NotApplicable — не DEX (биржа: счёт ей не нужен); NotConfigured — нет такого кошелька.
    fn for_account(
        &self,
        account: &crate::core::types::DexAccountId,
    ) -> GatewayResult<std::sync::Arc<dyn Venue>> {
        let _ = account;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет счетов DEX",
        ))
    }

    /// Решение 132: адрес кошелька счёта (выводится из ключа у адаптера; ключ наружу не отдаётся). Только у вида DEX на
    /// счёт. Ошибки: NotApplicable — биржа; NotConfigured — счёт не выбран или ключ не введён; SecretsLocked.
    async fn wallet_address(&self) -> GatewayResult<String> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет кошелька",
        ))
    }

    /// Решение 622: адрес в записи кошелька не совпал с адресом ключа — площадка DEX снимает пулы, прочитанные под адресом
    /// из записи, и читает их заново. Возвращает управление, когда снято. Ошибок нет; у бирж — ничего.
    async fn wallet_address_moved(&self) {}

    /// Очередь транзакций кошелька (DEX, решение 45): свободна / ждёт итога / остановлена до ручной проверки.
    /// Ошибки: NotApplicable — у площадки нет кошелька (биржа).
    async fn wallet_queue(&self) -> GatewayResult<WalletQueue> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет очереди кошелька",
        ))
    }

    /// «Снять очередь после ручной проверки»: очередь, остановленная с неизвестным исходом, снова свободна.
    /// Принимает: кто снимает (для журнала); подтверждено ли снятие при ещё не занятом nonce (висящая транзакция
    /// может пройти позже). Ошибки: NotApplicable (биржа; очередь не остановлена); NonceConflict — nonce ещё не занят,
    /// а подтверждения нет.
    async fn release_wallet_queue(&self, by: &str, pending_ok: bool) -> GatewayResult<WalletQueue> {
        let _ = (by, pending_ok);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет очереди кошелька",
        ))
    }

    /// Решение 497 (S1, Р17.1): запрос и «чем найти» операции сделки, записанные адаптером до отправки (строка попыток
    /// кошелька) — для выяснения исхода после перезапуска. Принимает: id сделки. Возвращает: Some((запрос, «чем
    /// найти»)); None — записи нет (по умолчанию: площадка не пишет). Ошибки: чтение базы.
    async fn pending_for(&self, deal: &str) -> GatewayResult<Option<(TradeRequest, super::pending::PendingRef)>> {
        let _ = deal;
        Ok(None)
    }

    /// Решение 770, П7.3: уходил ли токен `asset` с кошелька после записи обмена и может ли обмен ещё войти (gateway/left_wallet.rs). Только чтение, по нажатию человека и перед новым обменом после
    /// него. Ошибки: NotApplicable — площадка не умеет или нужных блоков у узла нет: решает человек; прочие — спросить позже.
    async fn left_wallet(&self, asset: &Asset, ask: &super::left_wallet::LeftAsk) -> GatewayResult<super::left_wallet::LeftWallet> {
        let _ = (asset, ask);
        Err(GatewayError::new(ErrorCode::NotApplicable, Some(self.id()), "площадка не называет уходы с кошелька — исход проверяет человек"))
    }

    /// Решение 497 (M1, Р16.1): ответ человека на повторный вопрос «Продать?» (ручная продажа не вошла за срок, цена газа
    /// выше потолка) — трекер транзакции с этим nonce ждёт знак. Принимает: nonce, да/нет. Возвращает: текст итога.
    /// Ошибки: NotApplicable — биржа или вопроса по этому nonce нет («уже разрешилось»).
    async fn manual_gas(&self, nonce: u64, yes: bool) -> GatewayResult<String> {
        let _ = (nonce, yes);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "Уже разрешилось: вопроса о газе нет",
        ))
    }

    /// Решение 437 (3): доля прибыли на чаевые сделок DEX ↔ DEX (сеть dex.gas_mode = eip1559_l1) — текущая доля,
    /// последние чаевые, счётчики, последний проигрыш (экран «Каналы отправки»). Ошибки: NotApplicable — не DEX.
    async fn tip_share(&self) -> GatewayResult<crate::core::types::TipShare> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет чаевых сделок",
        ))
    }

    /// Решение 437 (3): «Сбросить долю чаевых» — к минимуму send.tip_share_min_pct (счётчики остаются). Принимает: кто
    /// сбрасывает (для журнала). Возвращает: состояние после сброса. Ошибки: NotApplicable — не DEX; база.
    async fn reset_tip_share(&self, by: &str) -> GatewayResult<crate::core::types::TipShare> {
        let _ = by;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет чаевых сделок",
        ))
    }

    /// Решение 439: статистика сделок цикла DEX ↔ DEX через исполнитель по режиму условия пулов send.pool_cond_mode
    /// (off / pools) — экран «Каналы отправки». Ошибки: NotApplicable — не DEX или сеть не eip1559_l1.
    async fn pool_cond_stat(&self) -> GatewayResult<crate::core::types::PoolCondStat> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет условия пулов",
        ))
    }

    /// Решение 439: «Сбросить статистику» условия пулов (счётчики обоих режимов — 0). Принимает: кто сбрасывает (для
    /// журнала). Возвращает: статистику после сброса. Ошибки: NotApplicable — не DEX или сеть не eip1559_l1.
    async fn reset_pool_cond_stat(
        &self,
        by: &str,
    ) -> GatewayResult<crate::core::types::PoolCondStat> {
        let _ = by;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет условия пулов",
        ))
    }

    /// Справочник пулов от индексатора (решение 58): DEX индексатора, пулы монет и что с каждым сделал адаптер
    /// (взят, DEX не подключена, проверка на узле не прошла). Ошибки: NotApplicable — не DEX.
    async fn pool_directory(&self) -> GatewayResult<PoolDirectory> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет справочника пулов",
        ))
    }

    /// Решение 308: состояние фонового владельца графа маршрутов DEX (снимок, отставание, круг, полная пересборка со
    /// сверкой, предохранитель, перезапуски) — экран «Площадки». Ошибки: NotApplicable — не DEX.
    async fn dex_graph_state(&self) -> GatewayResult<crate::core::types::DexGraphState> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет графа маршрутов",
        ))
    }

    /// Решение 308: полная пересборка графа маршрутов со сверкой по команде человека. Принимает: кто (для журнала).
    /// Ошибки: NotApplicable — не DEX; NotConfigured — режим выключен; VenueNotConnected — нет подписки на рынок.
    async fn dex_graph_rebuild(&self, by: &str) -> GatewayResult<()> {
        let _ = by;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет графа маршрутов",
        ))
    }

    /// Пулы DEX глазами адаптера (решение 73): глубина по направлениям в полосе цены, спит ли пул, сверка с квотером,
    /// tickSpacing — для экрана «Монеты». Ошибки: NotApplicable — не DEX.
    async fn pool_depths(&self) -> GatewayResult<Vec<crate::core::types::PoolDepth>> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет пулов",
        ))
    }

    /// Только перечисленные пулы (решение 74: пулы маршрута в карточке сигнала — без расчёта всего реестра).
    /// По умолчанию — pool_depths с фильтром. Ошибки: как pool_depths.
    async fn pool_depths_of(
        &self,
        pools: &[crate::core::types::PoolRef],
    ) -> GatewayResult<Vec<crate::core::types::PoolDepth>> {
        let all = self.pool_depths().await?;
        Ok(all
            .into_iter()
            .filter(|d| pools.contains(&d.pool))
            .collect())
    }

    /// Сигналы циклов DEX ↔ DEX (решение 85, фаза сигнала): замкнутые циклы базовых монет с чистой прибылью, маршрутом
    /// и флагом исполнимости — для «Живого экрана» и ядра. Направление за dex_dex.enabled; выключено — пусто. Расчёт сам
    /// сделок не запускает; по ним ядро ведёт сделку цикла (решение 124, core/cycle_watch.rs).
    /// Ошибки: NotApplicable — не DEX; прочие — как у котировки (узел, настройки).
    async fn dex_cycles(&self) -> GatewayResult<Vec<crate::core::types::DexCycle>> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет циклов DEX ↔ DEX",
        ))
    }

    /// Решение 404: итог последнего прохода поиска циклов DEX ↔ DEX по базовым монетам — строка (только числа и
    /// постоянные слова) и данные (примеры причин) на каждую базовую: сколько циклов просмотрено, с курсом круга > 1,
    /// отобрано к расчёту, где отобранные отпали, сколько сигналов прибыльны. Ядро пишет их в журнал core.cycle_scan
    /// со свёрткой повторов (core/cycle_scan_log.rs). Не DEX или проходов не было — пусто. Ошибок нет.
    fn dex_cycle_tally(&self) -> Vec<(String, serde_json::Value)> {
        Vec::new()
    }

    /// Проверяет сохранённый ключ источника чтением данных канала по запросу оператора.
    async fn check_source_key(&self, _source: &str) -> GatewayResult<ConnectionCheck> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "У площадки нет такой проверки ключа источника",
        ))
    }

    /// Настроенные рынки слотов и разрешённые владельцем строители в порядке настройки.
    fn slot_quote_sources(&self) -> std::collections::BTreeMap<String, Vec<String>> {
        Default::default()
    }

    /// Ручная котировка источника ликвидности. Дополнительные параметры проверяет адаптер.
    async fn source_quote(
        &self,
        _source: &str,
        _req: crate::gateway::source_quote::Request,
    ) -> GatewayResult<crate::gateway::source_quote::Preview> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "У площадки нет такого источника котировки",
        ))
    }

    /// «Сухая сделка DEX» (решение 121, C4): маршрут и транзакция собираются своим сборщиком КАК ДЛЯ СДЕЛКИ и
    /// прогоняются eth_simulateV1 от кошелька бота — ничего не отправляется, nonce и очередь кошелька не заняты.
    /// Принимает: монету, сторону, сумму USDT. Возвращает: итог (форма маршрута, выходы, газ, минимум, причина отказа).
    /// Ошибки: NotApplicable — не DEX; остальное (нет маршрута, узел) — причиной в итоге.
    async fn dex_dry_swap(
        &self,
        asset: Asset,
        side: Side,
        usdt: Decimal,
    ) -> GatewayResult<crate::core::types::DexDrySwap> {
        let _ = (asset, side, usdt);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет сухой сделки DEX",
        ))
    }

    /// «Сухая сделка DEX» через свой исполнитель ArbExecutor с подставленным в симуляцию кодом (решение 122, часть X):
    /// любой маршрут собирается шагами исполнителя и прогоняется eth_simulateV1 с подменой состояния — проверка
    /// исполнителя до развёртывания. Ничего не отправляет. Ошибки: NotApplicable — не DEX; остальное — причиной в итоге.
    async fn dex_dry_swap_executor(
        &self,
        asset: Asset,
        side: Side,
        usdt: Decimal,
    ) -> GatewayResult<crate::core::types::DexDrySwap> {
        let _ = (asset, side, usdt);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет исполнителя DEX",
        ))
    }

    /// Расчёт цикла DEX ↔ DEX на вход `input` базовой монеты (решение 124): по состоянию пулов в памяти адаптера — выход,
    /// затраты (газ свопов, разрешения, чаевые) в BNB и в базовой, чистая прибыль, курсы базовой и BNB в USDT, форма
    /// исполнения; with_wallet — ещё свободный баланс базовой у кошелька (запрос к узлу). Ядро зовёт его на каждую точку
    /// подбора размера (core/size_search.rs). Ошибки: NotApplicable — не DEX; NoRoute — цикл не исполним (причина) или
    /// шаг не исполним целиком (объём велик); NotConfigured, StaleData, узел.
    async fn dex_cycle_quote(
        &self,
        cycle: &crate::core::types::DexCycle,
        input: Decimal,
        with_wallet: bool,
    ) -> GatewayResult<crate::core::types::CycleQuote> {
        let _ = (cycle, input, with_wallet);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет циклов DEX ↔ DEX",
        ))
    }

    /// Сделка цикла DEX ↔ DEX (решение 124): пулы перечитываются на свежем блоке, цикл собирается исполнителем
    /// ArbExecutor (одна транзакция) или бандлом свопов (решение 84), симулируется и отправляется ОДИН раз — без повторов.
    /// Ошибки: NotApplicable — не DEX; NoRoute / QuoteMismatch / StaleData — до отправки (сделки не было);
    /// SwapReverted / TxNotIncluded / OutcomeUnknown — с фактом транзакции.
    async fn dex_cycle_trade(
        &self,
        req: crate::core::types::CycleTradeRequest,
    ) -> GatewayResult<crate::core::types::CycleTradeResult> {
        let _ = req;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет циклов DEX ↔ DEX",
        ))
    }

    /// Решение 233 (дополнение, п. 4): окончательный итог сделки цикла, чей исход был неизвестен, — по «чем найти» из
    /// ошибки dex_cycle_trade (хеш(и), nonce, контекст разбора — собственность адаптера). Принимает: исходный запрос,
    /// PendingRef. Возвращает: Some(итог — как у dex_cycle_trade; «не исполнено окончательно» — нули, статус NotFilled,
    /// транзакция NotIncluded); None — пока не установлен (ядро спросит ещё). Ошибки: SwapReverted — откатился в блоке
    /// (окончательно); сбой запроса (ядро спросит ещё); по умолчанию NotApplicable — исход выясняет человек.
    async fn resolve_cycle(
        &self,
        req: crate::core::types::CycleTradeRequest,
        pending: &super::pending::PendingRef,
    ) -> GatewayResult<Option<crate::core::types::CycleTradeResult>> {
        let _ = (req, pending);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет циклов DEX ↔ DEX — исход проверяет человек",
        ))
    }

    /// «Сухая сделка» цикла (решение 124): та же сборка, что dex_cycle_trade, и eth_simulateV1 от кошелька — ничего не
    /// отправляется; executor = true — через исполнитель с подставленным кодом (решение 122). Ошибки: NotApplicable —
    /// не DEX; остальное — причиной в итоге.
    async fn dex_dry_cycle(
        &self,
        req: crate::core::types::CycleTradeRequest,
        executor: bool,
    ) -> GatewayResult<crate::core::types::DexDrySwap> {
        let _ = (req, executor);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет циклов DEX ↔ DEX",
        ))
    }

    /// Оценка развёртывания своего исполнителя ArbExecutor (решение 122, часть X): газ, цена, стоимость в BNB и USDT,
    /// будущий адрес, хеш байткода. Ничего не отправляет. Ошибки: NotApplicable — не DEX; ключ, каналы, узел.
    async fn dex_executor_quote(&self) -> GatewayResult<crate::core::types::ExecutorDeployQuote> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет исполнителя DEX",
        ))
    }

    /// Решение 399: причина, по которой развёртывание исполнителя сейчас запрещено (сборка не принята на живых пулах),
    /// — без сети, для недоступной кнопки экрана «Маппинг кошельков». Возвращает: None — разрешено или у площадки нет
    /// исполнителя; Some — текст причины. Ошибок нет.
    fn dex_executor_refusal(&self) -> Option<String> {
        None
    }

    /// Решение 400: классы шага исполнителя v3 (вид шага × крючок) и их приёмка по записи симуляции на живых пулах — без
    /// сети, для окна кошельков. Возвращает: пусто — у площадки нет исполнителя или запись не разобрана. Ошибок нет.
    fn dex_executor_classes(&self) -> Vec<crate::core::types::ExecutorClassProof> {
        Vec::new()
    }

    /// Развёртывание своего исполнителя ArbExecutor с кошелька бота (решение 122, часть X) — действие с деньгами, только
    /// по подтверждению человека. Принимает: SHA-256 байткода и адрес обёртки (аргумент конструктора, задача t114) из
    /// оценки, которую видел человек. Ошибки: NotApplicable — не DEX; QuoteMismatch — байткод или обёртка не те; ключ,
    /// каналы, узел.
    async fn dex_executor_deploy(
        &self,
        sha256: String,
        wnative: alloy_primitives::Address,
    ) -> GatewayResult<crate::core::types::ExecutorDeployed> {
        let _ = (sha256, wnative);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет исполнителя DEX",
        ))
    }

    /// «Проверить подключение» своего исполнителя ArbExecutor (ревью 122): код по exec.executor_address совпал с
    /// репозиторием, владелец — кошелёк бота. Возвращает: ConnectionCheck. Ошибки: NotApplicable — не DEX.
    async fn check_executor(&self) -> GatewayResult<ConnectionCheck> {
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет исполнителя DEX",
        ))
    }

    // Решения 563, 566, 571 (стык этапа 0, ветка dexdex/0-docs-stubs): объявления DEX ↔ DEX без бирж — вселенная пулов,
    // заёмщик FlashCycle, обмен выручки. По умолчанию NotApplicable (биржи их не реализуют); адаптер DEX реализует с
    // этапов 2 и 6 (venues/bsc_dex/venue_flash.rs, venue_convert.rs). До этого ядро их не зовёт — поведение прежнее.

    /// Решение 563: запуск службы вселенной пулов DEX ↔ DEX площадки (перечисление, импорт, хвост своего узла, свои
    /// слушатели); ядро зовёт один раз в начале задачи циклов площадки и отдаёт толчок: изменение пулов вселенной →
    /// kick.notify_one(). Служба сама следит за dex_dex.enabled. Ошибки: NotApplicable — не DEX.
    async fn dex_universe(&self, kick: std::sync::Arc<tokio::sync::Notify>) -> GatewayResult<()> {
        let _ = kick;
        Err(no_dexdex(self.id()))
    }

    /// Решение 701: круги DEX ↔ DEX этой площадки считаются только на своих пулах (решение 693) и толчок получают от службы
    /// вселенной — события рынка бирж их не будят. По умолчанию — нет (круги по рынку). Ошибок нет.
    fn cycles_on_own_pools(&self) -> bool {
        false
    }

    /// Решение 563 (этап 7, экран вселенной): состояние службы вселенной пулов DEX ↔ DEX площадки — засеяно / своих, по
    /// видам, предотбор, пробуждения, память кругов перебора; только чтение, службу не запускает. Ошибки: NotApplicable —
    /// не DEX.
    async fn dex_universe_state(&self) -> GatewayResult<serde_json::Value> {
        Err(no_dexdex(self.id()))
    }

    /// Решение 566 (суд С-7-1, Б2): «Проверить подключение» кредиторов dex_dex.lenders — только чтение, без транзакций:
    /// код по адресу, вид отвечает своему вызову, комиссия, доступно по якорю USD-монеты сети. Возвращает: строку на
    /// кредитора. Ошибки: NotApplicable — не DEX; NotConfigured — строка настройки не разобралась; узел.
    async fn check_lenders(&self) -> GatewayResult<Vec<ConnectionCheck>> {
        Err(no_dexdex(self.id()))
    }

    /// Решение 586: разрешения (approve) кошелька площадки DEX — экран «Разрешения» (gateway/allowances.rs). None — не DEX.
    fn allowances(&self) -> Option<&dyn super::allowances::Allowances> { None }
    /// Решение 610: размещение модулей рынка кошельком бота (gateway/modules.rs). None — не DEX.
    fn modules(&self) -> Option<&dyn super::modules::Modules> { None }

    /// Решение 579, этап 4: почему займ у кредитора («вид адрес») кошельком окружения не пойдёт — из памяти, без узла. None —
    /// пойдёт или площадка заёмщиков не различает. Ошибок нет.
    fn lender_refusal(&self, _lender: &str) -> Option<String> {
        None
    }

    /// Решение 566: оценка развёртывания контракта-заёмщика FlashCycle с кошелька окружения (как dex_executor_quote:
    /// газ, цена, стоимость, будущий адрес, SHA-256 кода создания). Ничего не отправляет. Ошибки: NotApplicable — не DEX;
    /// ключ, каналы, узел.
    async fn dex_borrower_quote(&self) -> GatewayResult<crate::core::types::ExecutorDeployQuote> {
        Err(no_dexdex(self.id()))
    }

    /// Решение 566: развёртывание заёмщика FlashCycle кошельком окружения — только по подтверждению человека (SHA-256 и
    /// адрес обёртки из оценки, как dex_executor_deploy). Ошибки: NotApplicable — не DEX; QuoteMismatch; ключ, каналы,
    /// узел; отказ, если кошелёк привязан к строке не DEX ↔ DEX (Б3).
    async fn dex_borrower_deploy(
        &self,
        sha256: String,
        wnative: alloy_primitives::Address,
    ) -> GatewayResult<crate::core::types::ExecutorDeployed> {
        let _ = (sha256, wnative);
        Err(no_dexdex(self.id()))
    }

    /// Решение 566: «Проверить подключение» заёмщика FlashCycle кошелька окружения — код = артефакт, исполнитель внутри
    /// и его версия, владельцы. Возвращает: ConnectionCheck (что именно не сошлось). Ошибки: NotApplicable — не DEX.
    async fn check_borrower(&self) -> GatewayResult<ConnectionCheck> {
        Err(no_dexdex(self.id()))
    }

    /// Решение 571: котировка обмена выручки qty монеты base в валюту currency (dex_dex.proceeds_token) по графу
    /// вселенной пулов. Возвращает: Quote. Ошибки: NotApplicable — не DEX; NoRoute, StaleData, узел.
    async fn dex_convert_quote(
        &self,
        currency: &Asset,
        base: &Asset,
        qty: Decimal,
    ) -> GatewayResult<Quote> {
        let _ = (currency, base, qty);
        Err(no_dexdex(self.id()))
    }

    /// Решение 571: сделка обмена выручки в валюту currency — отдельная сделка после закрытия цикла, существующими
    /// формами кошелька, один раз без повторов. Ошибки: NotApplicable — не DEX; как у trade.
    async fn dex_convert_trade(
        &self,
        currency: &Asset,
        req: TradeRequest,
    ) -> GatewayResult<TradeResult> {
        let _ = (currency, req);
        Err(no_dexdex(self.id()))
    }

    /// Решение 571: окончательный итог обмена выручки с неизвестным исходом по «чем найти» (как resolve_trade).
    /// Возвращает: Some(итог) или None — пока не установлен. Ошибки: по умолчанию NotApplicable — исход выясняет человек.
    async fn dex_convert_resolve(
        &self,
        currency: &Asset,
        req: TradeRequest,
        pending: &super::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        let _ = (currency, req, pending);
        Err(no_dexdex(self.id()))
    }

    /// Ядро больше не ждёт депозит монеты на эту площадку (вывод на её адрес не состоялся или прерван):
    /// площадка снимает ожидание поступления. Ошибок нет у тех, кому это не нужно (биржа — ничего не делает).
    async fn deposit_abandoned(&self, asset: &Asset) -> GatewayResult<()> {
        let _ = asset;
        Ok(())
    }

    /// Решение 174: переложить монету со счёта роли ToTrading (account_role: фонд / main / Funding) на торговый — по
    /// явному действию человека (кнопка «Продать» панели «Балансы», «Продать сейчас» / «Продать и перегнать» по монете,
    /// лежащей не на торговом счёте). Тот же запрос перевода, что у deposit_to_trading, но без его условий (настройка
    /// venue.deposit_to_spot, вид адреса депозита): человек сам указал, что монета там. Принимает: монету, сумму.
    /// Возвращает: текст перевода от площадки. Ошибки: отказ площадки, OutcomeUnknown; по умолчанию NotApplicable —
    /// у площадки перевода на торговый счёт нет.
    async fn move_to_trading(&self, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
        let _ = (asset, amount);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет перевода на торговый счёт",
        ))
    }

    /// Решение 577: поиск своего внутреннего перевода в истории биржи при неизвестном исходе (окно [t0, сейчас], свой ID
    /// или признак (б) — gateway/fund_lookup.rs). Принимает: запрос. Возвращает: итог поиска. Ошибки: связь, лимит;
    /// по умолчанию NotApplicable — истории по официальной документации нет или ответ API ещё не записан (тревога с
    /// кнопкой «Проверить снова и продолжить»).
    async fn transfer_lookup(
        &self,
        q: &super::fund_lookup::TransferQuery,
    ) -> GatewayResult<super::fund_lookup::Found> {
        let _ = q;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет поиска внутреннего перевода в истории",
        ))
    }

    /// Зачисленный перевод переложить туда, где площадка торгует (решение 102: у BingX депозит приходит на фондовый
    /// счёт, торговля — на споте). Принимает: монету, сумму зачисления. Возвращает: None — перекладывать не нужно
    /// (или выключено настройкой); Some(текст) — переложено. Ошибки: отказ площадки. По умолчанию — ничего не нужно.
    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: Decimal,
    ) -> GatewayResult<Option<String>> {
        let _ = (asset, amount);
        Ok(None)
    }

    /// Запись окна (решение 125): начать писать сырые кадры стакана монеты и подписаться на её канал сделок (своё
    /// соединение на время окна) — в приёмник `sink` (gateway/tap.rs). Принимает: монету, приёмник. Возвращает:
    /// каналы и вид ленты сделок. Ошибки: NotApplicable — у площадки нет стакана (DEX); NotConfigured.
    async fn window_tap(
        &self,
        asset: &Pair,
        sink: super::tap::TapSink,
    ) -> GatewayResult<super::tap::TapInfo> {
        let _ = (asset, sink);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет стакана и ленты сделок",
        ))
    }

    /// Запись окна закончена: перестать писать кадры монеты, отписаться от сделок и закрыть их соединение.
    /// Ошибки: NotApplicable — как window_tap.
    async fn window_untap(&self, asset: &Pair) -> GatewayResult<()> {
        let _ = asset;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет стакана и ленты сделок",
        ))
    }

    /// Разбор сырого кадра окна для показа (стакан или сделки в формате ядра). Принимает: поток, содержимое.
    /// Ошибки: NotApplicable — как window_tap; BadResponse — кадр не разобран (причина).
    fn decode_tap(
        &self,
        stream: super::tap::TapStream,
        data: &super::tap::TapData,
    ) -> GatewayResult<crate::core::types::TapDecoded> {
        let _ = (stream, data);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "у площадки нет стакана и ленты сделок",
        ))
    }

    /// Решение 352: «эпоха» котировки монеты — всё, от чего котировка площадки зависит и о чём ядро не получает событий
    /// (у DEX: голова, цена газа головы, минимум каналов, реестр, проверки, граф и наборы путей монеты). Принимает: монету. Ядро переиспользует цену сигнала, только если эпоха та
    /// же (core/book_same.rs). None — эпохи нет или площадка её не даёт (биржи): ядро считает заново. Ошибок нет.
    fn signal_epoch(&self, _asset: &Pair) -> Option<String> {
        None
    }

    /// Решение 372: строгий верх курса стороны DEX по монете без котировок (gateway/rate_bound.rs) — для отсева
    /// кандидата по доказанной границе прибыли (core/sieve.rs). Только память адаптера. Принимает: монету, сторону
    /// (Buy — покупка монеты за USDT, Sell — продажа). Возвращает: RateBound; по умолчанию «метод не действует» (биржи —
    /// у них граница по стакану в ядре; площадки без своей математики). Ошибок нет.
    fn rate_bound(&self, _asset: &Pair, _side: Side) -> super::rate_bound::RateBound {
        super::rate_bound::RateBound::na("venue", "площадка не даёт верх курса")
    }

    /// Решение 202: свежесть потока стаканов по соединениям (пачкам пар) для сторожа ядра (core/feed_watch.rs).
    /// None — адаптер сторожа не поддерживает (сторож для площадки выключен). Ошибок нет.
    fn feed_health(&self) -> Option<super::feed_health::FeedHealth> {
        self.feed_health_for(None)
    }

    /// Состояние конкретной подписки при обработке ответа REST. Без селектора — вся площадка.
    /// Старые адаптеры реализуют только feed_health: их полный снимок ограничивается здесь.
    /// Если ни один метод не реализован, запрос полного снимка (None) сразу завершается.
    fn feed_health_for(
        &self,
        pair: Option<(&str, &Pair)>,
    ) -> Option<super::feed_health::FeedHealth> {
        let (conn, on) = pair?;
        let mut health = self.feed_health()?;
        health.conns.retain_mut(|candidate| {
            if candidate.conn != conn {
                return false;
            }
            candidate
                .pairs
                .retain(|p| p.pair.ticker == on.ticker && p.pair.cash() == on.cash());
            !candidate.pairs.is_empty()
        });
        Some(health)
    }

    /// Решение 202: переподписать одну пару соединения (отписка + подписка), соседей не трогая.
    /// Принимает: имя соединения, пару (тикер площадки и валюта — решение 770). Ошибки: NotApplicable — не поддерживается; BadResponse — команда не
    /// доставлена (соединение остановлено).
    async fn resubscribe_pair(&self, conn: &str, on: &Pair) -> GatewayResult<()> {
        let _ = (conn, on);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "переподписка одной пары не поддерживается",
        ))
    }

    /// Решение 202: переподключить одно соединение с теми же парами (другие соединения не трогаются).
    /// Принимает: имя соединения. Ошибки: NotApplicable — не поддерживается; BadResponse — команда не доставлена.
    async fn reconnect_conn(&self, conn: &str) -> GatewayResult<()> {
        let _ = conn;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "переподключение одного соединения не поддерживается",
        ))
    }

    /// Решение 213 (Тигран, 07.11.2026: «тишина пары ≠ смерть»): версия стакана пары на бирже по REST — для сторожа
    /// ядра (core/feed_watch.rs), когда пара молчит при живом соединении. Ядро сравнивает её с версией последнего
    /// кадра пары (PairHealth.last_id / last_changed_ms из feed_health) по правилам core/feed_confirm.rs::verdict:
    /// книга не менялась — пара «тихая, подтверждена» (не переподписывать, book_confirmed); новее — кадры потеряны,
    /// переподписка (решение 202).
    ///
    /// Как реализовать адаптеру (12 бирж — один контракт):
    /// - ОДИН публичный REST-запрос стакана одной пары по официальной документации биржи (ссылка на раздел и на лимит
    ///   частоты публичных запросов — в комментарии функции адаптера); глубина — наименьшая, какую документация
    ///   разрешает без выдумок (или по умолчанию), уровни не нужны — только версия;
    /// - заполнить BookVersion тем, что даёт биржа: `id` — только если по документации это тот же счётчик, что номер
    ///   книги в кадрах WebSocket, который адаптер передаёт в ConnHandle::frame_ver (Gate: id ↔ lastUpdateId; Binance:
    ///   lastUpdateId ↔ lastUpdateId); `changed_ms` — время последнего изменения книги по часам биржи; `server_ms` —
    ///   время ответа по часам биржи. Поля, которых у биржи нет, — None (не подставлять время бота!);
    /// - на каждом кадре стакана вызывать ConnHandle::frame_ver с номером/временем из кадра той же шкалы, и отдавать
    ///   feed_health с confirm = true; реализовать book_confirmed (ниже);
    /// - запрос идёт через общий REST адаптера: паузу после 429 он соблюдает сам; темп задаёт ядро
    ///   (venue.quiet_confirm_max_per_s, venue.quiet_confirm_min_ms).
    ///
    /// Второй способ — ПО СОДЕРЖИМОМУ (Тигран 08.11), если документация биржи не связывает номер кадра WebSocket с
    /// номером ответа REST: запросить у REST столько уровней, сколько даёт кадр стакана (venue.depth_levels), и
    /// заполнить BookVersion.print — первые N уровней ответа и первые N уровней своего стакана в памяти (того, по
    /// которому считается котировка), взятого ПОСЛЕ ответа (BookPrint::top); `id` / `changed_ms` — None. Ядро
    /// сравнивает точно (core/feed_print.rs): равны — тихая, подтверждена; не равны или стакана нет — кадры потеряны.
    /// ConnHandle::frame без версии, feed_health с confirm = true, book_confirmed — как выше. MEXC, Bitget.
    ///
    /// Принимает: пару — PairHealth.pair: тикер ПЛОЩАДКИ (решение 211 — тот, под которым пара подписана) и валюта.
    /// Возвращает: версию стакана. Ошибки: NotApplicable — адаптер не умеет (по умолчанию); NotConfigured — настройка
    /// адаптера не задана; связь, RateLimited, коды биржи — как у любого REST.
    async fn book_version(&self, on: &Pair) -> GatewayResult<super::feed_health::BookVersion> {
        let _ = on;
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "версия стакана по REST не поддерживается",
        ))
    }

    /// Решение 213: ядро подтвердило по REST, что книга пары на бирже не менялась с последнего кадра (или с подписки),
    /// — стакан этой пары в котировке адаптера (quote) считается свежим до `until_ms` (unix мс, часы бота), даже если
    /// кадра нет дольше venue.book_stale_ms. Правило адаптера: кадр не старше venue.book_stale_ms ИЛИ сейчас не позже
    /// until_ms; проверку живости соединения (feed.stale_after_ms) подтверждение НЕ отменяет. Подтверждение относится к
    /// стакану, который сейчас в памяти: новый кадр с другой книгой или снятие стакана (сбой подписки) его снимает.
    /// Решение 770: только этой пары — стакан той же монеты в другой валюте не освежается.
    /// Принимает: пару, срок. Ошибок нет; по умолчанию ничего не делает (адаптер без confirm).
    fn book_confirmed(&self, on: &Pair, until_ms: i64) {
        let _ = (on, until_ms);
    }

    /// Решение 367 (повторное ревью t163, Б1; для всех 14 бирж): REST сказал «книга на бирже новее последнего кадра»
    /// (в том числе первое «новее» ранней проверки без переподписки) — подтверждение тихой пары снимается сразу: стакан
    /// пары свеж только по venue.book_stale_ms от последнего кадра, как без подтверждения. Принимает: пару.
    /// Ошибок нет; по умолчанию ничего (адаптер без book_confirmed — подтверждений у него и нет).
    fn book_unconfirmed(&self, on: &Pair) {
        let _ = on;
    }

    /// t79 (Тигран 10.11: согласовано; дополнение к решениям 202/213): тихая пара биржи ПО СОДЕРЖИМОМУ признана «книга
    /// не менялась с переподписки» (core/feed_rest_ref.rs) — уровни ЭТОГО ответа REST (первые venue.depth_levels, как
    /// у кадра потока) становятся стаканом пары в памяти адаптера, как кадр: время кадра пары — recv_ms (получение
    /// ответа, часы бота), подтверждения тихой пары нет (0) — свежий только venue.book_stale_ms от recv_ms, живость
    /// соединения обязательна, как всегда. Не ставится (ошибка с причиной), если кадр пары пришёл после sent_ms
    /// (отправка запроса) — стакан потока новее, или пара не подписана в живом соединении (стакан снят). Следующий кадр
    /// потока заменяет снимок как обычно. Только память, без запросов.
    /// Принимает: пару, уровни ответа, время отправки и получения ответа (unix мс, часы бота).
    /// Возвращает: поставленный стакан (ядро кладёт его и в своё состояние рынка). Ошибки: NotApplicable — адаптер не
    /// умеет (по умолчанию: пара не торгуется до кадра, как раньше); StaleData — не поставлен (причина в тексте).
    fn book_from_rest(
        &self,
        on: &Pair,
        levels: &super::feed_health::BookPrint,
        sent_ms: i64,
        recv_ms: i64,
    ) -> GatewayResult<crate::core::types::OrderBook> {
        let _ = (on, levels, sent_ms, recv_ms);
        Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(self.id()),
            "ответ REST стаканом пары не ставится — адаптер этого не умеет",
        ))
    }
}

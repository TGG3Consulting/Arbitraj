//! Файл: core/withdraw_recovery/money.rs
//! Что делает: свежее чтение Spot и Funding одной монеты для сверки после отказа вывода (решение 695) и очередь этих чтений.
//! Очередь: не больше одной пары запросов в секунду на все сделки — у Funding BingX предел 2 запроса/с на аккаунт (venues/bingx/all_balances.rs),
//! остальное — панели и ручным действиям. Очередь ждут без замка счёта: иначе докупка не прочитала бы баланс перед своим выводом.
//! Кто вызывает: withdraw_recovery/pass.rs. От чего зависит: шлюз (tradable_account_balances, account_role), credit_lock.rs. Настройки: нет.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use tokio::sync::OwnedRwLockWriteGuard;

use crate::core::credit_lock;
use crate::core::engine::lk;
use crate::core::types::{Asset, VenueId};
use crate::gateway::contract::{AccountRole, Venue};

/// Сколько монеты на торговом счёте и на счёте, с которого биржа разрешает перевод на торговый.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Money {
    pub spot: Decimal,
    pub spot_locked: Decimal,
    pub funding: Decimal,
    pub funding_locked: Decimal,
}

impl Money {
    /// Заморожено на обоих счетах. Ошибок нет.
    pub fn locked(&self) -> Decimal {
        self.spot_locked + self.funding_locked
    }
}

/// Читает оба счёта. Принимает: адаптер, монету с тикером площадки. Возвращает: остатки и название счёта Funding. Ошибки: запрос не прошёл
/// или биржа не вернула один из счетов.
pub(super) async fn read(gw: &dyn Venue, ticker: &Asset) -> Result<(Money, String), String> {
    let accounts = gw.tradable_account_balances().await.map_err(|e| e.message)?;
    let account = |role| {
        let account = accounts
            .iter()
            .find(|a| gw.account_role(&a.account) == role)
            .ok_or_else(|| format!("биржа не вернула баланс счёта {role:?}"))?;
        if let Some(error) = &account.error {
            return Err(error.clone());
        }
        let (free, locked) = account
            .balances
            .iter()
            .find(|b| b.asset.eq_ignore_ascii_case(&ticker.ticker))
            .map_or((Decimal::ZERO, Decimal::ZERO), |b| (b.free, b.locked));
        Ok((free, locked, account.account.clone()))
    };
    let (spot, spot_locked, _) = account(AccountRole::Trading)?;
    let (funding, funding_locked, name) = account(AccountRole::ToTrading)?;
    let money = Money { spot, spot_locked, funding, funding_locked };
    Ok((money, name))
}

/// Шаг очереди (шапка): предел документации BingX, а не параметр торговли.
const REST_SPACING: Duration = Duration::from_secs(1);
static LAST_READ: Mutex<Option<Instant>> = Mutex::new(None);

/// Занимает место в очереди на миг `now`. Ошибки: сколько ещё ждать.
fn reserve(now: Instant) -> Result<(), Duration> {
    let mut last = lk(&LAST_READ);
    if let Some(previous) = *last {
        let wait = REST_SPACING.saturating_sub(now.saturating_duration_since(previous));
        if !wait.is_zero() {
            return Err(wait);
        }
    }
    *last = Some(now);
    Ok(())
}

/// Ждёт своё место и возвращает замок счёта, под которым можно сразу читать. Место занято — замок отпущен на всё время ожидания.
/// Принимает: площадку, монету. Ошибок нет.
pub(super) async fn turn(venue: &VenueId, asset: &Asset) -> OwnedRwLockWriteGuard<()> {
    loop {
        let guard = credit_lock::fact(venue, asset).await;
        match reserve(Instant::now()) {
            Ok(()) => return guard,
            Err(wait) => {
                drop(guard);
                tokio::time::sleep(wait).await;
            }
        }
    }
}

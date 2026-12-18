//! Файл: api/wallets_list.rs
//! Что делает: решение 573 — список кошельков строки «DEX ↔ DEX» сети на экране «Маппинг кошельков» (X кошельков,
//! для сделки цикла берётся первый свободный — core/cycle_wallets.rs).
//!
//! GET /api/wallets/map/{row}/list                  → {row, wallets: [id…], states: [{wallet, state, why, borrower}…]}
//!     (по порядку; пусто — строки нет; states — этап 7: состояние кошельков, core/cycle_wallets_view.rs, по площадке
//!     DEX строки: «dex_dex@площадка» — она; старая база «dex_dex» — подключённые площадки DEX, чей ключ строки — этот)
//! PUT /api/wallets/map/{row}/list {wallets: [id…]} → {changed} (пусто — отвязать; первый = привязка строки)
//!
//! Кто вызывает: api/server.rs; интерфейс ui/src/components/DexDexWallets.svelte.
//! От чего зависит: api/{state, wallets_view}.rs, settings/accounts/{edit_list, net_rows}.rs, core/cycle_wallets_view.rs,
//! gateway/registry.rs, notify.
//! Настройки: нет.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::state::{ApiError, AppState};

/// Кто меняет — для истории.
const BY: &str = "интерфейс";

/// Тело правки списка.
#[derive(Deserialize)]
pub struct ListBody {
    pub wallets: Vec<String>,
}

/// Строка — DEX ↔ DEX экрана маппинга. Ошибки: 400 — нет такой строки или она не DEX ↔ DEX.
async fn known(st: &AppState, row: &str) -> Result<(), ApiError> {
    let rows = super::wallets_view::rows(st).await;
    match rows.iter().find(|(r, _)| r == row) {
        Some((_, "dex_dex")) => Ok(()),
        Some(_) => Err(ApiError::bad(format!(
            "Строка «{row}» — не DEX ↔ DEX: список только у неё"
        ))),
        None => Err(ApiError::bad(format!("Строки маппинга «{row}» нет"))),
    }
}

/// Список кошельков строки. Ошибки: 400 — как known.
pub async fn get(
    State(st): State<AppState>,
    Path(row): Path<String>,
) -> Result<Json<Value>, ApiError> {
    known(&st, &row).await?;
    let wallets = st.settings.accounts().list_of(&row);
    let states = states(&st, &row).await;
    Ok(Json(json!({ "row": row, "wallets": wallets, "states": states })))
}

/// Этап 7: состояние кошельков списка строки по её площадке DEX (см. шапку). Площадки нет — пусто. Ошибок нет.
async fn states(st: &AppState, row: &str) -> Vec<crate::core::cycle_wallets_view::WalletState> {
    use crate::settings::accounts::{ROW_DEX_DEX, net_rows};
    let acc = st.settings.accounts();
    let venue = match net_rows::split(row).1 {
        Some(d) => Some(d.to_string()),
        None => {
            let mut found = None;
            for v in st.registry.ids().await {
                let dex = st.registry.get(&v).await.is_ok_and(|x| x.kind() == crate::gateway::contract::VenueKind::Dex);
                if dex && acc.row_key(ROW_DEX_DEX, &v.0) == row {
                    found = Some(v.0);
                    break;
                }
            }
            found
        }
    };
    venue.map_or_else(Vec::new, |v| crate::core::cycle_wallets_view::states(&st.core, &crate::core::types::VenueId(v)))
}

/// Задаёт список кошельков строки. Ошибки: 400 — как known и отказы list_set (повтор, нет кошелька, сеть).
pub async fn put(
    State(st): State<AppState>,
    Path(row): Path<String>,
    Json(b): Json<ListBody>,
) -> Result<Json<Value>, ApiError> {
    known(&st, &row).await?;
    let a = st.settings.accounts();
    let changed = a
        .list_set(&row, b.wallets.clone(), BY)
        .await
        .map_err(|e| ApiError::bad(e.to_string()))?;
    if changed {
        let names: Vec<String> = b
            .wallets
            .iter()
            .map(|w| {
                a.wallet(w)
                    .map_or_else(|| w.clone(), |x| format!("«{}»", x.name))
            })
            .collect();
        let list = if names.is_empty() {
            "нет кошельков".to_string()
        } else {
            names.join(", ")
        };
        let text = format!("Маппинг кошельков: {row} → {list}");
        st.notifier
            .send("wallet.mapping_changed", None, &text)
            .await;
    }
    Ok(Json(json!({ "changed": changed })))
}

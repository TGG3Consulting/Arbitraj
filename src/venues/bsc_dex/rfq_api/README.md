# rfq_api — Swaap Maker V2 и Renegade (решение 585 ч. 4, группа 3)

Подписанный calldata маркетмейкера по API, отправляется кошельком сделки (как Dexalot). Только финальная котировка пути
сделки; в круги DEX ↔ DEX не входит (подпись — на адрес нашего кошелька). Настройки — settings/catalog/dex_rfq_api.rs.

| Модуль | Назначение |
|---|---|
| mod.rs | Kind (Swaap / Renegade), подписи маршрута, включение и срок |
| client.rs | HTTPS: только официальный адрес, ключ Swaap x-api-key, подпись HMAC Renegade |
| swaap.rs, renegade.rs | firm-запрос и разбор ответа (контракт, calldata, срок) |
| roles.rs | закреплённые контракты *.roles (адрес + keccak кода) |
| firm.rs | котировка → билет: роль, баланс, разрешение, симуляция; ручная котировка |
| worst.rs | худшие суммы Swaap по guaranteed_price ответа |
| proof.rs | доказательство в SwapCtx: суммы по переводам кошелька (+ событие Swap Vault у Swaap), квитанция |
| book.rs | книга билетов по кошельку (take — однократно) |
| routing.rs | сравнение с обычным маршрутом (venue.rs quote) |
| trade.rs | исполнение через hashflow::native_send (бронь nonce и хеш до отправки, prior() после перезапуска) |
| check.rs | «Проверить подключение» ключа |

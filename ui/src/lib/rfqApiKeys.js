// Решение 585 ч. 4: секреты источников котировок по API (Swaap, Renegade) и кнопка «Проверить подключение»
// (POST /api/venues/{id}/sources/{source}/check-key). Проверка — на каждой площадке DEX, где задан адрес API источника.
export const RFQ_API_KEYS = {'swaap.api_key': 'swaap', 'renegade.api_key': 'renegade'};
const BASE = {swaap: 'swaap.base_url', renegade: 'renegade.auth_url'};

/** Возвращает ID площадок DEX, где у источника задан адрес API. */
export function rfqApiVenues(source, venueKinds, values) {
  return venueKinds
    .filter(({id, kind}) => kind === 'Dex' && (values[BASE[source] + '|Venue|' + id] ?? '') !== '')
    .map(({id}) => id);
}

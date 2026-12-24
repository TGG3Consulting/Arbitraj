import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { unitMark, unitRows } from '../src/lib/tickerUnit.js';

// Тикер — из записи Phemex /public/products 15.12.2026.
const source = new URL('../../tests/data/floki_phemex_2026-12-15/v_public_products_extract.json', import.meta.url);
const ticker = JSON.parse(readFileSync(source, 'utf8')).currencies.find((c) => c.currency.endsWith('FLOKI')).currency;
const coin = (extra) => ({ presence: [{ venue: 'bsc_dex', ticker: 'FLOKI' }, { venue: 'phemex', ticker, ...extra }] });

test('ticker unit is shown with its source', () => {
  const rows = unitRows(coin({ unit: { basis: 'owner', tokens: '1000' } }));
  assert.equal(rows.length, 1);
  assert.equal(rows[0].text, `phemex: 1 ${ticker} = 1000 токенов (задано в venue.ticker_units)`);
  assert.equal(rows[0].warn, false);
});

test('unconfirmed unit and price refusal are warnings, a plain ticker shows nothing', () => {
  assert.deepEqual(unitMark(coin({ unit: { basis: 'unconfirmed', tokens: null } })).warn, true);
  const wrong = unitMark(coin({ unit: { basis: 'owner', tokens: '100' }, unit_refused: true }));
  assert.equal(wrong.short, '×100');
  assert.match(wrong.title, /проверьте venue\.ticker_units/);
  assert.equal(unitMark(coin({})), null);
});

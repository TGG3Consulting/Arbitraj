// Решение 770, П3.1 — экран «Монеты»: у каждой пары монеты своя причина; одна валюта — как раньше.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reasons } from '../src/lib/coinFilter.js';
import { closedPairs, exclusionText, limitsText } from '../src/lib/coinExclusions.js';

const open = { venue: 'phemex', can_receive: true, can_send: true, can_buy: true, can_sell: true, excluded: [] };

test('a pair without a channel names its currency and the reason', () => {
  const why = 'нет места в каналах: 100 из 100';
  const p = { ...open, more: [{ cash: 'USDC', can_buy: true, can_sell: true, excluded: [{ NoChannel: why }] }] };
  assert.deepEqual(closedPairs(p), [{ cash: 'USDC', why: [`стакан не подписан: ${why}`] }]);
  assert.deepEqual(limitsText(p), []);
});

test('the main pair keeps its own reason when another pair is open', () => {
  const more = [{ cash: 'USDT', can_buy: true, can_sell: false, excluded: [] }];
  const p = { ...open, base_off: [{ PairNotTrading: 25 }], more };
  assert.deepEqual(closedPairs(p), [
    { cash: 'основная валюта', why: ['пара не торгуется (status 25)'] },
    { cash: 'USDT', why: ['продажа через API закрыта'] },
  ]);
  const off = { ...open, can_buy: false, can_sell: false, base_off: [{ NotInList: 'USDT' }] };
  assert.deepEqual(reasons({ presence: [off], taxes: {} }), ['pair_off']);
  assert.match(exclusionText({ NotInList: 'USDT' }), /убрана из списка/);
});

test('one currency shows nothing new', () => {
  assert.deepEqual(closedPairs(open), []);
  assert.deepEqual(reasons({ presence: [{ ...open, can_buy: false }], taxes: {} }), ['no_api']);
});

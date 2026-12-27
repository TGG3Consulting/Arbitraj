// Решение 610: предел цены газа в окне размещения модуля — wei ↔ Gwei без потери точности.
import test from 'node:test';
import assert from 'node:assert/strict';
import { BEFORE_MODULE, BOT_MODULES, coinToWei, costOf, hasModule, hasReserve, placedModule, reserveShown, toGwei, toWei } from '../src/lib/moduleDeploy.js';

test('предел цены газа переводится без потери точности', () => {
  for (const wei of ['1', '10000000', '20000000', '1000000000', '123456789012']) assert.equal(toWei(toGwei(wei)), wei);
  assert.equal(toWei('0,02'), '20000000');
  for (const bad of ['', 'abc', '-1', '1.0000000001']) assert.equal(toWei(bad), null);
});

test('виды модулей не повторяются', () => assert.equal(new Set(BOT_MODULES).size, BOT_MODULES.length));

test('стоимость считается по пределу из поля, плата L1 — сверх него', () => {
  assert.equal(costOf(1000000, '0.02', null), '0.00002');
  assert.equal(costOf(1000000, '0.04', null), '0.00004');
  assert.equal(costOf(1000000, '0.02', '5000000000000'), '0.000025');
  assert.equal(costOf(1000000, '', null), null);
});

test('решения 704, 705: карточка есть и до размещения, официальный роутер Ring — не модуль', () => {
  for (const [before, after] of Object.entries(BEFORE_MODULE)) {
    assert.ok(BOT_MODULES.includes(after) && hasModule(before) && hasModule(after));
    assert.equal(placedModule(before, '0x39d1'), undefined);
    assert.equal(placedModule(after, '0x39d1'), '0x39d1');
  }
  assert.ok(!hasModule('pancake_v3') && !hasModule(undefined));
  assert.ok(hasReserve('ethervista_v5') && !hasReserve('ethervista_native') && !hasReserve('ring_few_v5'));
});

test('сумма запаса переводится в wei без потери точности', () => {
  assert.equal(coinToWei('0.02'), '20000000000000000');
  assert.equal(coinToWei('1,000000000000000001'), '1000000000000000001');
  for (const bad of ['', '0', '-1', 'abc', '0.0000000000000000001']) assert.equal(coinToWei(bad), null);
});

test('решение 707: запас виден и после возврата вида, оборванная запись Ring — ещё не модуль', () => {
  assert.ok(reserveShown('ethervista_v5', '0xad') && reserveShown('ethervista_native', '0xad'));
  assert.ok(!reserveShown('ethervista_native', undefined) && !reserveShown('ring_few_v5', '0xad') && !reserveShown(undefined, '0xad'));
  assert.equal(placedModule('ring_few_v5', '0xAb', '0xab'), undefined);
  assert.equal(placedModule('ring_few_v5', '0xad', '0xab'), '0xad');
});

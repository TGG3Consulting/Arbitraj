// Решение 610: предел цены газа в окне размещения модуля — wei ↔ Gwei без потери точности.
import test from 'node:test';
import assert from 'node:assert/strict';
import { BOT_MODULES, costOf, toGwei, toWei } from '../src/lib/moduleDeploy.js';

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

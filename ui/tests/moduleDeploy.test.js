// Решение 610: предел цены газа в окне размещения модуля — wei ↔ Gwei без потери точности.
import test from 'node:test';
import assert from 'node:assert/strict';
import { BOT_MODULES, toGwei, toWei } from '../src/lib/moduleDeploy.js';

test('предел цены газа переводится без потери точности', () => {
  for (const wei of ['1', '10000000', '20000000', '1000000000', '123456789012']) assert.equal(toWei(toGwei(wei)), wei);
  assert.equal(toWei('0,02'), '20000000');
  for (const bad of ['', 'abc', '-1', '1.0000000001']) assert.equal(toWei(bad), null);
});

test('виды модулей не повторяются', () => assert.equal(new Set(BOT_MODULES).size, BOT_MODULES.length));

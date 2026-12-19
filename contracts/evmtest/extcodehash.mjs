// Файл: contracts/evmtest/extcodehash.mjs
// Что делает: решение 583 (часть A, критика реализации М1) — EVM-тест кода HASHER (src/venues/bsc_dex/check/facts_disk.rs):
//   код ставится подменой на адрес вызова (как stateOverride eth_call), calldata — адреса словами по 32 байта; ответ —
//   EXTCODEHASH каждого адреса подряд. EVM ethereumjs (Cancun, lib.mjs chain). Адреса: два с настоящим кодом из
//   contracts/out/ (ArbExecutor, VirtualQuoter), счёт без кода с балансом (хэш пустого кода) и несуществующий (0 — EIP-1052).
//   Проверяется: каждый ответ = keccak256(код) / keccak256(пусто) / 0, длина ответа = 32 × число адресов, пустой calldata —
//   пустой ответ. Запись — tests/data/lowload_583_hasher/extcodehash.json (её читает tests/lowload_583_hasher.rs).
// Кто вызывает: человек или агент: `cd contracts/evmtest && npm ci && node extcodehash.mjs`.
// От чего зависит: lib.mjs (chain, call, fund, addr), contracts/out/*.bin-runtime, @ethereumjs/util (keccak256).
// Настройки: нет.

import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { keccak256 } from 'ethereum-cryptography/keccak.js';
import { bytesToHex, hexToBytes } from '@ethereumjs/util';
import * as L from './lib.mjs';

// Код HASHER — дословно из facts_disk.rs (тест Rust сверяет запись с константой).
const HASHER = '0x60005b8036111560155780353f81526020016002565b6000f3';
const CALLER = '0x00000000000000000000000000000000000c0de5';
const A = '0x00000000000000000000000000000000000000a1';
const B = '0x00000000000000000000000000000000000000b2';
const EMPTY = '0x00000000000000000000000000000000000000e3';
const NONE = '0x00000000000000000000000000000000000000f4';

const c = await L.chain();
const code = (f) => '0x' + readFileSync(join(L.here, '..', 'out', f), 'utf8').trim();
const codes = { [A]: code('ArbExecutor.bin-runtime'), [B]: code('VirtualQuoter.bin-runtime') };
for (const [a, h] of Object.entries(codes)) await c.sm.putContractCode(L.addr(a), hexToBytes(h));
await L.fund(c, EMPTY, 1n);
await c.sm.putContractCode(L.addr(CALLER), hexToBytes(HASHER));

const list = [A, B, EMPTY, NONE];
const data = '0x' + list.map((a) => a.slice(2).padStart(64, '0')).join('');
const r = await L.call(c, CALLER, CALLER, data);
L.check(r.ok, 'вызов HASHER прошёл');
const want = [keccak256(hexToBytes(codes[A])), keccak256(hexToBytes(codes[B])), keccak256(new Uint8Array()), new Uint8Array(32)].map(bytesToHex);
const got = Array.from({ length: list.length }, (_, i) => '0x' + r.ret.slice(2 + i * 64, 2 + (i + 1) * 64));
L.check(r.ret.length === 2 + 64 * list.length, `длина ответа ${(r.ret.length - 2) / 2} = 32 × ${list.length}`);
for (let i = 0; i < list.length; i++) L.check(got[i] === want[i], `EXTCODEHASH ${list[i]} = ${want[i]}`);
const empty = await L.call(c, CALLER, CALLER, '0x');
L.check(empty.ok && empty.ret === '0x', 'пустой calldata — пустой ответ');

const dir = join(L.here, '..', '..', 'tests', 'data', 'lowload_583_hasher');
mkdirSync(dir, { recursive: true });
const record = {
  note: 'EVM ethereumjs Cancun — contracts/evmtest/extcodehash.mjs (решение 583, М1)',
  hasher: HASHER,
  addresses: list,
  expected: want,
  returned: r.ret,
};
writeFileSync(join(dir, 'extcodehash.json'), JSON.stringify(record, null, 1) + '\n');
console.log('extcodehash: все проверки прошли, запись', join(dir, 'extcodehash.json'));

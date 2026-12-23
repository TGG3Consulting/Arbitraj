// Файл: contracts/build-flash.mjs
// Что делает: воспроизводимая сборка контракта-заёмщика FlashCycle.sol (проект DEX↔DEX, раздел 4.5; судья К10) тем же
//   solc-js 0.8.37 (package-lock.json), конвейер via-IR, EVM cancun (transient EIP-1153). Проверяет: код в сети ≤ EIP-170
//   (24 576 байт); код создания заёмщика вместе с аргументом конструктора — кодом создания исполнителя v5, v6 и v7 (решение
//   584; артефакты out/, out/v6/, out/v7/ + адрес обёртки) — ≤ EIP-3860 (49 152 байта), и сам код создания исполнителя ≤ EIP-3860 (его CREATE
//   делает заёмщик); immutableReferences пусты (код одинаков у всех развёртываний — побайтная сверка ботом); раскладка
//   хранилища — owner слот 0, executor слот 1. Пишет contracts/out/flash/FlashCycle.{bin,bin-runtime,abi,layout.json} и
//   FlashCycle.sha256 (версия компилятора, SHA-256 артефактов); размеры — в выводе (журнал CI). Исполнитель (ArbExecutor*.sol, out/, out/v6/)
//   не пересобирается и не меняется.
// Кто вызывает: CI — задача flash-evm (.github/workflows/tests.yml): сборка + `git diff --exit-code contracts/out/flash`;
//   локально агентам сборка solc запрещена (contracts/README.md, решение 445).
// От чего зависит: npm solc (contracts/package.json), contracts/FlashCycle.sol, contracts/IFlashLenders.sol,
//   contracts/out/ArbExecutor.bin, contracts/out/v6/ArbExecutor.bin.
// Настройки: нет (параметры сборки — здесь).
//
// EIP-170 — https://eips.ethereum.org/EIPS/eip-170 ; EIP-3860 — https://eips.ethereum.org/EIPS/eip-3860 ;
// вход/выход solc — https://docs.soliditylang.org/en/v0.8.37/using-the-compiler.html#compiler-input-and-output-json-description
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import solc from 'solc';

const dir = dirname(fileURLToPath(import.meta.url));
const files = ['FlashCycle.sol', 'IFlashLenders.sol'];
const EIP170 = 24576;
const EIP3860 = 49152;
const input = {language:'Solidity', sources:Object.fromEntries(files.map(f => [f,{content:readFileSync(join(dir,f),'utf8')}])), settings:{
  optimizer:{enabled:true,runs:200}, viaIR:true, evmVersion:'cancun', metadata:{appendCBOR:false},
  outputSelection:{'*':{'*':['abi','evm.bytecode.object','evm.deployedBytecode.object','evm.deployedBytecode.immutableReferences','storageLayout']}}
}};
const output = JSON.parse(solc.compile(JSON.stringify(input)));
const errors = (output.errors ?? []).filter(e => e.severity === 'error');
assert.equal(errors.length, 0, errors.map(e => e.formattedMessage).join('\n'));
const c = output.contracts['FlashCycle.sol'].FlashCycle;
const runtime = c.evm.deployedBytecode.object;
const bin = c.evm.bytecode.object;
assert.deepEqual(Object.keys(c.evm.deployedBytecode.immutableReferences ?? {}), [], 'FlashCycle has immutables');
assert.deepEqual(c.storageLayout.storage.map(s => [s.label,s.slot,s.offset]), [['owner','0',0],['executor','1',0]], 'FlashCycle layout');
assert.ok(runtime.length / 2 <= EIP170, 'FlashCycle exceeds EIP-170: ' + runtime.length / 2);

// Код создания заёмщика = bin + abi.encode(bytes executorCreation): смещение 32 + длина 32 + данные до кратного 32.
const sizes = ['flash runtime ' + runtime.length / 2, 'flash bin ' + bin.length / 2];
// Решение 584: и с кодом создания исполнителя v7 (out/v7/ из CI-сборки build-v7.mjs; пока его нет в репозитории — строка
// в журнале, а сам предел для v7 проверяет build-v7.mjs по out/flash/FlashCycle.bin).
const v7 = existsSync(join(dir, 'out/v7/ArbExecutor.bin'));
if (!v7) sizes.push('flash+v7: out/v7/ArbExecutor.bin нет — проверка в build-v7.mjs');
for (const [name, path] of [['v5','out/ArbExecutor.bin'],['v6','out/v6/ArbExecutor.bin'],...(v7 ? [['v7','out/v7/ArbExecutor.bin']] : [])]) {
  const exec = readFileSync(join(dir, path), 'utf8').trim().length / 2 + 32; // + abi.encode(address обёртки)
  assert.ok(exec <= EIP3860, name + ' executor creation exceeds EIP-3860: ' + exec);
  const total = bin.length / 2 + 64 + Math.ceil(exec / 32) * 32;
  assert.ok(total <= EIP3860, 'FlashCycle+' + name + ' creation exceeds EIP-3860: ' + total);
  sizes.push('flash+' + name + ' initcode ' + total);
}

const out = join(dir, 'out', 'flash');
mkdirSync(out, {recursive:true});
const manifest = ['solc ' + solc.version()];
const artifacts = {'bin-runtime':runtime, bin, abi:JSON.stringify(c.abi,null,2), 'layout.json':JSON.stringify(c.storageLayout,null,2)};
for (const [suffix, value] of Object.entries(artifacts)) {
  const text = value + '\n';
  writeFileSync(join(out, 'FlashCycle.' + suffix), text);
  manifest.push(createHash('sha256').update(text).digest('hex') + '  FlashCycle.' + suffix);
}
writeFileSync(join(out, 'FlashCycle.sha256'), manifest.join('\n') + '\n');
console.log(sizes.join('\n'));

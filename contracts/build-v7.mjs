// Файл: contracts/build-v7.mjs
// Что делает: решение 584 (Б) — воспроизводимая сборка исполнителя v7 (образец build-v6.mjs): фронт ArbExecutorV7.sol,
//   движок ArbExecutorV6Engine.sol, модуль ArbExecutorV7Native.sol тем же solc-js 0.8.37 и теми же настройками, что v6
//   (via-IR, runs 1, revertStrings strip, без CBOR). Проверяет:
//   - движок v7 == движок v6 побайтно (contracts/out/v6/ArbExecutorV6Engine.bin-runtime);
//   - хранилище: фронт [owner 0, wnative 1, engine 2, native4 3], движок и модуль [owner 0, wnative 1];
//   - transient модуля == transient движка (метка, слот, смещение, тип) — по transientStorageLayout solc; если solc этого
//     вывода не отдал — по объявлениям `transient` исходников (тот же текст, тот же порядок);
//   - EIP-170 (24 576) каждого кода в сети; EIP-3860 (49 152) кода создания фронта с аргументом и кода создания заёмщика
//     FlashCycle с кодом создания v7 аргументом (out/flash/FlashCycle.bin: bin + смещение + длина + данные до 32).
//   Пишет contracts/out/v7/: ArbExecutor.* (фронт), ArbExecutorV6Engine.*, ArbExecutorV7Native.* ({bin,bin-runtime,abi,
//   layout.json}) и ArbExecutor.sha256 (версия solc, SHA-256 каждого файла). Имена и порядок CREATE (движок nonce 1,
//   модуль nonce 2) согласованы с займом 579 эт. 4 (tools/flash_record/flash_versions.py, exec/flash/exec_set.rs).
//   В журнал: размеры и SHA-256 runtime фронта, движка и модуля (их несёт README записи приёмки З7).
// Кто вызывает: CI — .github/workflows/v7-executor.yml (агентам solc локально запрещён — contracts/README.md, решение 445).
// От чего зависит: npm solc (contracts/package.json), contracts/{ArbExecutorV7, ArbExecutorV6Engine, ArbExecutorV7Native,
//   IPools}.sol, contracts/out/v6/ArbExecutorV6Engine.bin-runtime, contracts/out/flash/FlashCycle.bin.
// Настройки: нет.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import solc from 'solc';

const dir = dirname(fileURLToPath(import.meta.url));
const EIP170 = 24576;
const EIP3860 = 49152;
const files = ['ArbExecutorV7.sol', 'ArbExecutorV6Engine.sol', 'ArbExecutorV7Native.sol', 'IPools.sol'];
const input = {language:'Solidity', sources:Object.fromEntries(files.map(f => [f, {content:readFileSync(join(dir,f),'utf8')}])), settings:{
  optimizer:{enabled:true,runs:1}, viaIR:true, evmVersion:'cancun', debug:{revertStrings:'strip'}, metadata:{appendCBOR:false},
  outputSelection:{'*':{'*':['abi','evm.bytecode.object','evm.deployedBytecode.object','evm.deployedBytecode.immutableReferences','storageLayout','transientStorageLayout']}}
}};
const output = JSON.parse(solc.compile(JSON.stringify(input)));
const errors = (output.errors ?? []).filter(e => e.severity === 'error');
assert.equal(errors.length, 0, errors.map(e => e.formattedMessage).join('\n'));
const front = output.contracts[files[0]].ArbExecutorV7;
const engine = output.contracts[files[1]].ArbExecutorV6Engine;
const module = output.contracts[files[2]].ArbExecutorV7Native;

// Движок — v6 побайтно: тот же код в сети, что уже принят записями v6 (И8).
const v6Engine = readFileSync(join(dir, 'out', 'v6', 'ArbExecutorV6Engine.bin-runtime'), 'utf8').trim();
assert.equal(engine.evm.deployedBytecode.object, v6Engine, 'v7 engine runtime differs from out/v6 engine');

// Дополнение И: фронт ведёт к модулю unlockCallback и lockAcquired — селекторы берутся из ABI движка (Solidity
// `.selector`); здесь — что обе функции в ABI движка и модуля есть.
for (const [name, c] of [['engine', engine], ['module', module]]) {
  const fns = c.abi.filter(x => x.type === 'function').map(x => x.name + '(' + x.inputs.map(i => i.type).join(',') + ')');
  for (const f of ['unlockCallback(bytes)', 'lockAcquired(bytes)']) assert.ok(fns.includes(f), name + ' ABI lacks ' + f);
}

const slots = c => c.storageLayout.storage.map(s => [s.label, s.slot, s.offset]);
assert.deepEqual(slots(front), [['owner','0',0],['wnative','1',0],['engine','2',0],['native4','3',0]], 'v7 front layout');
assert.deepEqual(slots(engine), [['owner','0',0],['wnative','1',0]], 'engine layout');
assert.deepEqual(slots(module), [['owner','0',0],['wnative','1',0]], 'module layout');
for (const [name, c] of [['front', front], ['engine', engine], ['module', module]]) {
  assert.deepEqual(Object.keys(c.evm.deployedBytecode.immutableReferences ?? {}), [], name + ' has immutables');
}

// Transient модуля = движка (метка, слот, смещение, тип). Тип — строка solc с номером AST, её не сравниваем: номера
// разные у разных файлов; сравниваем текст типа без номера.
const tLayout = c => c.transientStorageLayout?.storage?.map(s => [s.label, s.slot, s.offset, String(c.transientStorageLayout.types?.[s.type]?.label ?? s.type)]);
const tEngine = tLayout(engine);
const tModule = tLayout(module);
let transientBy;
if (tEngine && tModule) {
  assert.ok(tEngine.length === 6, 'engine transient: 6 variables expected, got ' + JSON.stringify(tEngine));
  assert.deepEqual(tModule, tEngine, 'module transient layout differs from engine');
  transientBy = 'transientStorageLayout ' + JSON.stringify(tEngine);
} else {
  const decl = f => readFileSync(join(dir, f), 'utf8').split('\n').map(l => l.trim()).filter(l => / transient /.test(l) && l.endsWith(';'));
  const de = decl('ArbExecutorV6Engine.sol');
  assert.equal(de.length, 6, 'engine transient declarations: ' + JSON.stringify(de));
  assert.deepEqual(decl('ArbExecutorV7Native.sol'), de, 'module transient declarations differ from engine');
  transientBy = 'объявления исходников (solc не отдал transientStorageLayout) ' + JSON.stringify(de);
}

const lines = ['transient: ' + transientBy];
for (const [name, c] of [['front', front], ['engine', engine], ['module', module]]) {
  const runtime = c.evm.deployedBytecode.object.length / 2;
  assert.ok(runtime <= EIP170, name + ' exceeds EIP-170: ' + runtime);
  lines.push(name + ' runtime ' + runtime + ' bin ' + c.evm.bytecode.object.length / 2);
}
const creation = front.evm.bytecode.object.length / 2 + 32; // + abi.encode(address обёртки)
assert.ok(creation <= EIP3860, 'v7 creation exceeds EIP-3860: ' + creation);
const flashBin = readFileSync(join(dir, 'out', 'flash', 'FlashCycle.bin'), 'utf8').trim().length / 2;
const flashTotal = flashBin + 64 + Math.ceil(creation / 32) * 32;
assert.ok(flashTotal <= EIP3860, 'FlashCycle+v7 creation exceeds EIP-3860: ' + flashTotal);
lines.push('v7 initcode ' + creation, 'flash+v7 initcode ' + flashTotal + ' (EIP-3860 ' + EIP3860 + ')');

const out = join(dir, 'out', 'v7');
mkdirSync(out, {recursive:true});
const manifest = ['solc ' + solc.version()];
for (const [name, c] of [['ArbExecutor', front], ['ArbExecutorV6Engine', engine], ['ArbExecutorV7Native', module]]) {
  const artifacts = {'bin-runtime':c.evm.deployedBytecode.object, bin:c.evm.bytecode.object, abi:JSON.stringify(c.abi,null,2), 'layout.json':JSON.stringify(c.storageLayout,null,2)};
  for (const [suffix, value] of Object.entries(artifacts)) {
    const filename = name + '.' + suffix;
    const text = value + '\n';
    writeFileSync(join(out, filename), text);
    const sha = createHash('sha256').update(text).digest('hex');
    manifest.push(sha + '  ' + filename);
    if (suffix === 'bin-runtime') lines.push('SHA-256 ' + filename + ' ' + sha);
  }
}
writeFileSync(join(out, 'ArbExecutor.sha256'), manifest.join('\n') + '\n');
console.log(lines.join('\n'));

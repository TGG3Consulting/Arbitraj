// Reproducible V6 build. V5 artifacts are left intact.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import solc from 'solc';

const dir = dirname(fileURLToPath(import.meta.url));
const files = ['ArbExecutorV6.sol', 'ArbExecutorV6Engine.sol', 'IPools.sol'];
// V5 is frozen and its older artifact is byte-for-byte reproducible. The V6 engine must share
// every route, transfer and callback instruction; the shell owns only the native-value checks.
const source = file => readFileSync(join(dir,file),'utf8').replaceAll('\r\n','\n').split('pragma solidity 0.8.37;')[1];
const v5Route = source('ArbExecutor.sol')
  .replace('contract ArbExecutor {','contract ArbExecutorV6Engine {')
  .replace(') external returns (uint256 received) {',') external payable returns (uint256 received) {')
  .replace('tokenIn == w && msg.value == amountIn','tokenIn == w')
  .replace('tokenOut == w && msg.value == 0','tokenOut == w');
assert.ok(v5Route === source('ArbExecutorV6Engine.sol'), 'V6 route semantics drifted from the audit of V5; review both engines');
const input = {language:'Solidity', sources:Object.fromEntries(files.map(f => [f, {content:readFileSync(join(dir,f),'utf8')}])), settings:{
  optimizer:{enabled:true,runs:1}, viaIR:true, evmVersion:'cancun', debug:{revertStrings:'strip'}, metadata:{appendCBOR:false},
  outputSelection:{'*':{'*':['abi','evm.bytecode.object','evm.deployedBytecode.object','storageLayout']}}
}};
const output = JSON.parse(solc.compile(JSON.stringify(input)));
const errors = (output.errors ?? []).filter(e => e.severity === 'error');
assert.equal(errors.length, 0, errors.map(e => e.formattedMessage).join('\n'));
const directory = join(dir,'out','v6');
mkdirSync(directory,{recursive:true});
const manifest = ['solc '+solc.version()];
const shell = output.contracts[files[0]].ArbExecutorV6;
const engine = output.contracts[files[1]].ArbExecutorV6Engine;
assert.deepEqual(shell.storageLayout.storage.map(s=>[s.label,s.slot]),[['owner','0'],['wnative','1'],['engine','2']]);
assert.deepEqual(engine.storageLayout.storage.map(s=>[s.label,s.slot]),[['owner','0'],['wnative','1']]);
for (const [name, obj] of [['ArbExecutor',shell],['ArbExecutorV6Engine',engine]]) {
  const runtime = obj.evm.deployedBytecode.object;
  assert.ok(runtime.length / 2 <= 24576, name+' exceeds EIP-170: '+runtime.length/2);
  assert.ok(obj.evm.bytecode.object.length / 2 + 32 <= 49152, name+' exceeds EIP-3860');
  const artifacts = {'bin-runtime':runtime,bin:obj.evm.bytecode.object,abi:JSON.stringify(obj.abi,null,2),'layout.json':JSON.stringify(obj.storageLayout,null,2)};
  for (const [suffix, value] of Object.entries(artifacts)) {
    const filename = name+'.'+suffix;
    const text = value+'\n';
    writeFileSync(join(directory,filename),text);
    manifest.push(createHash('sha256').update(text).digest('hex')+'  '+filename);
  }
}
writeFileSync(join(directory,'ArbExecutor.sha256'),manifest.join('\n')+'\n');

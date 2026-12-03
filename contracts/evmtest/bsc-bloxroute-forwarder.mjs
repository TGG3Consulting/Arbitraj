// Build and exercise a bounded nested transfer in a disposable BSC EVM.
// This does not measure a builder's off-chain bundle score.
import assert from 'node:assert/strict';
import {readFileSync, writeFileSync} from 'node:fs';
import {gunzipSync} from 'node:zlib';
import {AbiCoder, Interface, getBytes, getCreate2Address, hexlify, id, keccak256} from 'ethers';
import {addr, balance, call, chain, compile, fund, here, solc08} from './lib.mjs';

const f=compile(solc08,here+'/..','BscBloxrouteTipForwarder.sol','BscBloxrouteTipForwarder',{
  optimizer:{enabled:true,runs:200},evmVersion:'cancun',metadata:{bytecodeHash:'none'},
});
const load=name=>readFileSync(new URL('../../tests/data/bsc_ur_tip/'+name,import.meta.url));
const state=JSON.parse(gunzipSync(load('swap-prestate.json.gz')));
const pinned=JSON.parse(readFileSync(new URL('fixtures/bsc-tip-recipients.json',import.meta.url)));
const provider=pinned.providers.bloxroute_cloud;
const proxy='0x4e59b44847b379578588920ca78fbf26c0b4956c';
const factoryCode='0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffe03601600081602082378035828234f58015156039578182fd5b8082525050506014600cf3';
assert.equal(keccak256(factoryCode),'0x2fa86add0aed31f33a762c9d88e807c475bd51d0f52bd0955754b2608f7e4989');
const salt=id('Arbitraj/BSC/bloXroute/bounded-fee/v1');
const init='0x'+f.bin;
const forward=getCreate2Address(proxy,salt,keccak256(init)).toLowerCase();
const routerAbi=new Interface(['function execute(bytes commands,bytes[] inputs,uint256 deadline) payable']);
const logsAbi=new Interface(f.abi);
const caller='0x'+'aa'.repeat(20);
const zero='0x'+'00'.repeat(20);
const amount=1234500000000000n;
const routers=[
  ['0xd9c500dff816a1da21a48a732d3498bf09dc9aeb','475a0fac42fef6f5939a066498de529e7b79906eccfbb147ace899c8d21a898b'],
  ['0x1906c1d672b88cd1b9ac7593301ca990f94eae07','4899c516cf2f0b82251ab88630a9b326d1a2668855c553f9f5a0ea2de993e63b'],
];
const c=await chain({chainId:56,strict:true,clz:true});
c.miner=pinned.probe.miner;
async function put(address,code) {
  await fund(c,address,0n);
  await c.sm.putContractCode(addr(address),getBytes(code));
}
await fund(c,caller,10n**20n);
await put(proxy,factoryCode);
const deployment=await call(c,caller,proxy,salt+init.slice(2));
assert.equal(deployment.ok,true,deployment.reason);
assert.equal(deployment.ret.toLowerCase(),forward);
assert.equal(keccak256(await c.sm.getContractCode(addr(forward))),keccak256('0x'+f.runtime));
for(const [a,s] of Object.entries(pinned.probe.state)){
  await put(a,s.code);
  for(const [slot,value] of Object.entries(s.slots)) await c.sm.putContractStorage(addr(a),getBytes(slot),getBytes(value));
}
const payload=AbiCoder.defaultAbiCoder().encode(['address','address','uint256'],[zero,forward,amount]);
const path=(commands,inputs)=>routerAbi.encodeFunctionData('execute',[commands,inputs,(1n<<64n)-1n]);
const accountValues=()=>Promise.all([caller,forward,...Object.keys(pinned.probe.state)].map(a=>balance(c,a)));
const forwarded=[];
c.evm.events.on('beforeMessage',m=>{
  if(!m.delegatecall && m.to?.toString().toLowerCase()===provider.address.toLowerCase() && m.caller.toString().toLowerCase()===forward) {
    forwarded.push(m.gasLimit);
  }
});
const before=await accountValues();
assert.equal((await call(c,caller,forward,'0x',amount)).ok,false);
assert.deepEqual(await accountValues(),before);
for(const [router,hash] of routers) {
  const runtime=state.code[hash]??hexlify(gunzipSync(load('uniswap-router-runtime.bin.gz')));
  assert.equal(keccak256(runtime),'0x'+hash);
  await put(router,runtime);
  const before=await accountValues();
  const rolledBack=await call(c,caller,router,path('0x053f',[payload,'0x']),amount);
  assert.equal(rolledBack.ok,false);
  assert.equal(rolledBack.logs.length,0);
  assert.deepEqual(await accountValues(),before);
  const paid=await call(c,caller,router,path('0x05',[payload]),amount);
  assert.equal(paid.ok,true,paid.reason);
  const events=paid.logs.filter(l=>l.address.toLowerCase()===forward&&l.topics[0]===logsAbi.getEvent('ChannelTipPaid').topicHash);
  assert.equal(events.length,1);
  const event=logsAbi.parseLog(events[0]);
  assert.equal(event.args.recipient.toLowerCase(),provider.address.toLowerCase());
  assert.equal(event.args.amountWei,amount);
  assert.equal(await balance(c,forward),0n);
  assert.equal(before[0]-await balance(c,caller),amount);
}
assert.equal(forwarded.length,4);
assert(forwarded.every(g=>g<=102300n),'100k CALL gas plus EVM value stipend');
const result={chainId:56,compiler:solc08.version(),factory:proxy,factoryCodeHash:keccak256(factoryCode),salt,
  address:forward,creationCode:init,runtimeHash:keccak256('0x'+f.runtime),verifiedRoutes:routers.map(r=>r[0]),
  beneficiary:provider.address,paidWei:amount.toString(),maxForwardedGas:forwarded.reduce((a,b)=>a>b?a:b).toString()};
assert.deepEqual(result,JSON.parse(load('bloxroute-forwarder.json')),'pinned creation code, address, runtime and gas must match');
// Recorded BSC eth_simulateV1 runs use the original trade at its historical state.
const historical=JSON.parse(load('bloxroute-simulation.json'));
assert.deepEqual(historical.stateOverride,{address:forward,runtimeHash:result.runtimeHash});
for(const row of historical.cases){
  const base=JSON.parse(load(row.source));
  const [cmd,inputs,deadline]=routerAbi.decodeFunctionData('execute',base.input);
  const value=BigInt(row.tipped.valueWei);
  const pay=AbiCoder.defaultAbiCoder().encode(['address','address','uint256'],[zero,forward,value]);
  const bytes=routerAbi.encodeFunctionData('execute',['0x05'+cmd.slice(2),[pay,...inputs],deadline]);
  assert.equal(keccak256(bytes),row.tipped.calldataKeccak);
  assert.equal(row.bare.status,'0x1');
  assert.equal(row.tipped.status,'0x1');
  assert.equal(row.impossibleMinimum.status,'0x0');
  assert.equal(row.impossibleMinimum.forwarderEvents.length,0);
  assert.equal(row.tipped.forwarderEvents.length,1);
  const event=logsAbi.parseLog(row.tipped.forwarderEvents[0]);
  assert.equal(event.args.recipient.toLowerCase(),provider.address.toLowerCase());
  assert.equal(event.args.amountWei,value);
  assert(row.tipped.gasUsed-row.bare.gasUsed<=190_000);
}
if(process.env.BLOX_FORWARDER_ARTIFACT)writeFileSync(process.env.BLOX_FORWARDER_ARTIFACT,JSON.stringify(result,null,2));
console.log(JSON.stringify({...result,creationCode:undefined}));

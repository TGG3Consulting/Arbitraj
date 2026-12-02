// Actual V6 bytecode, WETH9 and PancakePair on the EthereumJS Cancun EVM.
import assert from 'node:assert/strict';
import { Interface } from 'ethers';
import { artifact, balance, call, must } from './lib.mjs';
import { E18, OWNER, OTHER, ERC20, bal, exe, nat, settled, v2Out, v2Step, world } from './world.mjs';

const v6 = artifact('out/v6');
const abi = new Interface(v6.abi);
const tipEvent = abi.getEvent('ChannelTipPaid').topicHash;
const tip = 375000000000000n;
const wrapper = (swap,payee=OTHER,amount=tip) => abi.encodeFunctionData('executeWithTip',[swap,payee,amount]);
for (const mode of ['erc20','native-in','native-out']) {
  const {c,w,usdt,coin,pair,pairCU,ex} = await world(v6,{strict:true});
  const tin = mode === 'native-in' ? w : usdt;
  const tout = mode === 'native-out' ? w : mode === 'erc20' ? coin : usdt;
  const pool = mode === 'erc20' ? pairCU : pair;
  const size = E18;
  const value = mode === 'native-in' ? size : 0n;
  const makeSwap = (minOut) => mode === 'erc20' ? exe(tin,size,tout,minOut,[v2Step(pool,tin,tout)]) :
    nat(mode === 'native-in',tin,size,tout,minOut,[v2Step(pool,tin,tout)]);
  await must(c,OWNER,usdt,ERC20.abi,'approve',[ex,2n*size]);
  const expected = await v2Out(c,pool,tin,size);
  const before = await balance(c,OTHER);
  const tokenBefore = await bal(c,usdt,OWNER);
  const invalid = [
    [OWNER, wrapper(makeSwap(expected+1n)), value+tip],
    [OWNER, wrapper(makeSwap(expected)), value+tip-1n],
    [OTHER, wrapper(makeSwap(expected)), value+tip],
    [OWNER, wrapper(makeSwap(expected),pool), value+tip],
    [OWNER, wrapper('0x12345678'), tip],
    [OWNER, makeSwap(expected), value+1n],
  ];
  for (const [sender,data,funds] of invalid) {
    const r = await call(c,sender,ex,data,funds);
    assert.equal(r.ok,false,mode+' rejected call');
    assert.equal(r.logs.length,0,mode+' reverted logs');
    assert.equal(await balance(c,OTHER),before,mode+' reverted transfer');
    assert.equal(await bal(c,usdt,OWNER),tokenBefore,mode+' reverted order');
  }
  const paid = await call(c,OWNER,ex,wrapper(makeSwap(expected)),value+tip);
  assert.equal(paid.ok,true,mode+' paid swap: '+paid.reason);
  assert.equal(BigInt(paid.ret),expected);
  assert.equal(await balance(c,OTHER)-before,tip);
  const events = paid.logs.filter(l=>l.address.toLowerCase()===ex.toLowerCase() && l.topics[0]===tipEvent);
  assert.equal(events.length,1);
  const event = abi.parseLog(events[0]);
  assert.equal(event.args.recipient.toLowerCase(),OTHER);
  assert.equal(event.args.amountWei,tip);
  if (mode !== 'erc20') assert.deepEqual([...settled(paid,ex)],mode === 'native-in'?[size,0n]:[0n,expected]);
  const plain = await call(c,OWNER,ex,makeSwap(1n),value);
  assert.equal(plain.ok,true,mode+' plain swap: '+plain.reason);
  assert.equal(plain.logs.some(l=>l.topics[0]===tipEvent),false);
  assert.equal(await balance(c,OTHER)-before,tip);
  console.log(mode+' tipped / plain EVM gas',paid.gas.toString(),plain.gas.toString());
}

// Exact provider bytecode, ERC-1967 implementation and the storage read by its real receive path.
// Compare isolated identical worlds, maximizing ABI size and including the signed transaction calldata cost.
const { readFileSync, writeFileSync } = await import('node:fs');
const { getBytes, keccak256 } = await import('ethers');
const { addr, fund } = await import('./lib.mjs');
const pinned = JSON.parse(readFileSync(new URL('./fixtures/bsc-tip-recipients.json',import.meta.url)));
const provider = pinned.providers.bloxroute_cloud;
assert.equal(keccak256(provider.code),provider.codeHash);
assert.equal(keccak256(provider.implementation.code),provider.implementation.codeHash);
assert.equal(pinned.probe.state[provider.address.toLowerCase()].slots[provider.implementation.slot].slice(-40),provider.implementation.address.slice(2));
const fresh = '0x'+'da'.repeat(20);
const calldataUpper = raw => getBytes(raw).reduce((sum,x)=>sum+(x ? 40n:10n),0n);
async function runBound(destination, paid, revert, native) {
  const {c,w,usdt,coin,pair,pairCU,ex}=await world(v6,{strict:true,chainId:56});
  c.miner=pinned.probe.miner;
  for(const [address,state] of Object.entries(pinned.probe.state)){
    await fund(c,address,1000000000000000n);
    if(state.code!=='0x') await c.sm.putContractCode(addr(address),getBytes(state.code));
    for(const [slot,value] of Object.entries(state.slots)) await c.sm.putContractStorage(addr(address),getBytes(slot),getBytes(value));
  }
  const tin=native?w:usdt;
  const tout=native?usdt:coin;
  const pool=native?pair:pairCU;
  await must(c,OWNER,usdt,ERC20.abi,'approve',[ex,10n**30n]);
  const min=revert?2n**255n:1n;
  const valid=native?nat(true,tin,E18,tout,min,[v2Step(pool,tin,tout)]):exe(tin,E18,tout,min,[v2Step(pool,tin,tout)]);
  const swap=valid+'ff'.repeat(16384-getBytes(valid).length);
  const outer=paid?wrapper(swap,destination):swap;
  const balances=async()=>Promise.all([destination,...Object.keys(pinned.probe.state)].map(a=>balance(c,a)));
  const before=await balances();
  const r=await call(c,OWNER,ex,outer,(native?E18:0n)+(paid?tip:0n));
  assert.equal(r.ok,!revert,'provider, size bound, rollback '+destination+' '+r.reason);
  assert.equal(r.logs.filter(l=>l.address===ex.toLowerCase()&&l.topics[0]===tipEvent).length,paid&&!revert?1:0);
  if(revert) assert.deepEqual(await balances(),before);
  return r.gas+calldataUpper(outer);
}
const gasMeasurements=[];
for(const [dest,max] of [[fresh,90000n],[provider.address,190000n]]) {
  for(const native of [false,true]) {
    const plain=await runBound(dest,false,false,native);
    const tipped=await runBound(dest,true,false,native);
    assert.ok(tipped>plain && tipped-plain<=max,'charged overhead '+String(tipped-plain)+' <= '+String(max));
    gasMeasurements.push({recipient:dest, route:native?'native':'erc20', calldataBytes:16384, incrementalGas:Number(tipped-plain), maximum:Number(max)});
  }
  await runBound(dest,true,true,false);
}

if(process.env.TIP_GAS_RECORD) writeFileSync(process.env.TIP_GAS_RECORD,JSON.stringify(gasMeasurements,null,2));

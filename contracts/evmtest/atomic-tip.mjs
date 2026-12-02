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

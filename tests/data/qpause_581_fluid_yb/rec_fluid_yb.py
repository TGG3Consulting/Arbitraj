# Запись решения 581 (Р2-1): Fluid DEX Lite (_swapIn) и YieldBasis VirtualPool на одном блоке H через публичный узел
# Ethereum (только чтение). Запуск из этой папки: python rec_fluid_yb.py [блок] [url узла] (rpc.py — из ../qpause_581_llamma).
# Fluid DexLite Ethereum с блока ≤ 26 494 988 не инициализирован (DexNotInitialized) — его запись с архивного узла на блоке,
# где пары живые (25 928 919, как active в tests/data/first_run_dex_2026-11-26/fluid_dex_lite_ethereum.json.gz).
import json,gzip,hashlib,sys
sys.path.insert(0,'../qpause_581_llamma')
import rpc as _r
if len(sys.argv)>2 and sys.argv[2]: _r.URL=sys.argv[2]
from rpc import *
CORE='0xbbcb91440523216e2b87052a99f69c604a7b6e00'; RES='0x99b19a93ba0f516b173eef53d07b3253fbcfd564'
FACTORY='0x370a449febb9411c95bf897021377fe0b7d100c0'
H=int(sys.argv[1]) if len(sys.argv)>1 and sys.argv[1] else int(rpc('eth_blockNumber',[]),16)-4
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
out={'source':_r.URL+' (только чтение)','block':H,'hash':blk['hash'],'timestamp':int(blk['timestamp'],16),'fluid':[],'yb':[]}
def w(x): return int(x,16)
only=sys.argv[3] if len(sys.argv)>3 else ''
# Fluid: пары getAllDexes резолвера, слоты 2/3/4, estimateSwapSingle обеих сторон.
r=bytes.fromhex(rpc('eth_call',[{'to':RES,'data':'0x'+sel('getAllDexes()')},tag])[2:]); n=0 if only=='yb' else int.from_bytes(r[32:64],'big')
for i in range(n):
    o=64+i*96; t0=r[o+12:o+32]; t1=r[o+44:o+64]; salt=r[o+64:o+96]
    key=bytes(12)+t0+bytes(12)+t1+salt; did=k(key)[:8]
    slots=[k(did+bytes(24)+(m).to_bytes(32,'big')) for m in (2,3,4)]
    sv=batch([call(CORE,sel('readFromStorage(bytes32)')+s.hex(),tag) for s in slots])
    dec=[w(x) for x in batch([call('0x'+t.hex(),sel('decimals()'),tag) if t!=b'\xee'*20 else call('0x'+t0.hex(),sel('decimals()'),tag) for t in (t0,t1)])]
    pts=[]
    for z in (True,False):
        d=dec[0] if z else dec[1]
        qs=[10**(d+e) for e in range(-2,7)]
        res=batch([call(RES,sel('estimateSwapSingle((address,address,bytes32),bool,int256)')+key.hex()+enc_u(int(z))+enc_u(q),tag) for q in qs])
        pts.append([[str(q),x] for q,x in zip(qs,res)])
    out['fluid'].append({'token0':'0x'+t0.hex(),'token1':'0x'+t1.hex(),'salt':'0x'+salt.hex(),'slots':sv,'points':pts})
# YieldBasis: рынки фабрики, AMM и пул залога, get_dy виртуального пула обеих сторон.
only=sys.argv[3] if len(sys.argv)>3 else ''
cnt=0 if only=='fluid' else w(rpc('eth_call',[{'to':FACTORY,'data':'0x'+sel('market_count()')},tag]))
for i in range(cnt):
    m=bytes.fromhex(rpc('eth_call',[{'to':FACTORY,'data':'0x'+sel('markets(uint256)')+enc_u(i)},tag])[2:])
    a=lambda j:'0x'+m[32*j+12:32*j+32].hex()
    asset,cp,amm,lt,oracle,vp=a(0),a(1),a(2),a(3),a(4),a(5)
    if int(vp,16)==0: continue
    g=batch([call(amm,sel('get_state()'),tag),call(oracle,sel('price()'),tag),call(amm,sel('fee()'),tag),call(amm,sel('is_killed()'),tag),
             call(cp,sel('decimals()'),tag),call(cp,sel('balances(uint256)')+enc_u(0),tag),call(cp,sel('balances(uint256)')+enc_u(1),tag),
             call(cp,sel('totalSupply()'),tag),call(amm,sel('STABLECOIN()'),tag),call(vp,sel('coins(uint256)')+enc_u(0),tag),call(vp,sel('coins(uint256)')+enc_u(1),tag)])
    pts=[]
    for side in (0,1):
        coin='0x'+g[9+side][-40:]
        d=w(rpc('eth_call',[{'to':coin,'data':'0x'+sel('decimals()')},tag]))
        qs=[10**(d+e) for e in range(-3,6)]
        res=batch([call(vp,sel('get_dy(uint256,uint256,uint256)')+enc_u(side)+enc_u(1-side)+enc_u(q),tag) for q in qs])
        pts.append([[str(q),x] for q,x in zip(qs,res)])
    out['yb'].append({'index':i,'asset':asset,'cryptopool':cp,'amm':amm,'lt':lt,'oracle':oracle,'virtual_pool':vp,
        'get_state':g[0],'price':g[1],'fee':g[2],'is_killed':g[3],'lp_decimals':g[4],'balances':[g[5],g[6]],'totalSupply':g[7],
        'stable':g[8],'coins':[g[9],g[10]],'points':pts})
name=f'{only or "fluid_yb"}_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(json.dumps(out,sort_keys=True).encode())
print(name, hashlib.sha256(open(name,'rb').read()).hexdigest(), len(out['fluid']), len(out['yb']))

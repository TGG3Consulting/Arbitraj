# Запись решения 581 (YieldBasis cryptopool): на блоке H через публичный узел Ethereum (только чтение) — у каждого
# cryptopool рынков фабрики get_dy обеих сторон и чтения, которые делает его VIEW (TwocryptoView): precisions, totalSupply,
# balances, price_scale, A, gamma, D, future_A_gamma_time, last_timestamp, packed_fee_params, POLICY (если есть), коды пула,
# MATH, VIEW. Запуск из этой папки: python rec_yb_crypto.py (rpc.py — из ../qpause_581_llamma).
import json,gzip,hashlib,sys
sys.path.insert(0,'../qpause_581_llamma')
from rpc import *
FACTORY='0x370a449febb9411c95bf897021377fe0b7d100c0'
H=int(rpc('eth_blockNumber',[]),16)-4
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
out={'source':'https://ethereum-rpc.publicnode.com (только чтение)','block':H,'hash':blk['hash'],'timestamp':int(blk['timestamp'],16),'pools':[]}
seen=set()
cnt=int(rpc('eth_call',[{'to':FACTORY,'data':'0x'+sel('market_count()')},tag]),16)
for i in range(cnt):
    m=bytes.fromhex(rpc('eth_call',[{'to':FACTORY,'data':'0x'+sel('markets(uint256)')+enc_u(i)},tag])[2:])
    cp='0x'+m[32+12:64].hex()
    if cp in seen: continue
    seen.add(cp)
    names=['precisions()','totalSupply()','price_scale()','A()','gamma()','D()','future_A_gamma_time()','last_timestamp()',
           'packed_fee_params()','MATH()','VIEW()','POLICY()','coins(uint256)0','coins(uint256)1','balances(uint256)0','balances(uint256)1']
    reqs=[call(cp,sel(n[:-1] if n[-1] in '01' else n)+(enc_u(int(n[-1])) if n[-1] in '01' else ''),tag) for n in names]
    g=dict(zip(names,batch(reqs)))
    codes={}
    for role,key in (('pool',None),('math','MATH()'),('view','VIEW()')):
        a=cp if key is None else '0x'+g[key][-40:]
        codes[role]={'address':a,'code':rpc('eth_getCode',[a,tag])}
    pts=[]
    for side in (0,1):
        coin='0x'+g['coins(uint256)%d'%side][-40:]
        d=int(rpc('eth_call',[{'to':coin,'data':'0x'+sel('decimals()')},tag]),16)
        qs=[10**(d+e) for e in range(-3,6)]
        res=batch([call(cp,sel('get_dy(uint256,uint256,uint256)')+enc_u(side)+enc_u(1-side)+enc_u(q),tag) for q in qs])
        pts.append([[str(q),x] for q,x in zip(qs,res)])
    out['pools'].append({'cryptopool':cp,'market':i,'getters':g,'codes':codes,'points':pts})
    print(i,cp,file=sys.stderr)
name=f'yb_crypto_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(json.dumps(out,sort_keys=True).encode())
print(name, hashlib.sha256(open(name,'rb').read()).hexdigest(), len(out['pools']))

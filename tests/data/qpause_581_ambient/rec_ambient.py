# Запись решения 581 (Ambient): calcImpact (CrocImpact) и все readSlot, которые читает его порт (croc.py), на блоке H через
# публичный узел Ethereum (только чтение). Запуск из этой папки: python rec_ambient.py (порт для выбора слов — croc.py и croc_census.py рядом).
# Слова пишутся побайтно как ответ узла (hex-строка eth_call readSlot).
import json,gzip,hashlib,sys,os
sys.path.insert(0,'../qpause_581_llamma'); sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
from rpc import *
import croc_census as croc
DEX='0xaaaaaaaaa24eeeb8d57d431224f73832bc34f688'; IMPACT='0x3e3edd3ed7621891e574e5d7f47b1f30a994c0d0'
POOLS=[('0x0000000000000000000000000000000000000000','0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48',420),
       ('0x0000000000000000000000000000000000000000','0xdac17f958d2ee523a2206206994597c13d831ec7',420)]
MAXP=21267430153580247136652501917186561138-1; MINP=65538
H=int(rpc('eth_blockNumber',[]),16)-4
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
cache={}
def read(slot):
    if slot not in cache:
        cache[slot]=rpc('eth_call',[{'to':DEX,'data':'0x'+sel('readSlot(uint256)')+enc_u(slot)},tag])
    return int(cache[slot],16)
out={'source':'https://ethereum-rpc.publicnode.com (только чтение)','block':H,'hash':blk['hash'],'pools':[]}
for base,quote,idx in POOLS:
    h=croc.k(bytes(12)+bytes.fromhex(base[2:])+bytes(12)+bytes.fromhex(quote[2:])+idx.to_bytes(32,'big'))
    pts=[]
    for buy in (True,False):
        for exact_in in (True,False):
            for e in range(0,8):
                inbase = buy==exact_in
                q = 10**(12+e) if inbase else 10**(2+e)
                limit = MAXP if buy else MINP
                data=sel('calcImpact(address,address,uint256,bool,bool,uint128,uint16,uint128)')+enc_u(int(base,16))+enc_u(int(quote,16))+enc_u(idx)+enc_u(int(buy))+enc_u(int(inbase))+enc_u(q)+enc_u(0)+enc_u(limit)
                r=rpc('eth_call',[{'to':IMPACT,'data':'0x'+data},tag])
                pts.append({'buy':buy,'inBase':inbase,'qty':str(q),'limit':str(limit),'ret':r})
                spec=read(int.from_bytes(croc.k(h+(65545).to_bytes(32,'big')),'big'))
                s=croc.slot_of(h,65551); w1=read(s); w2=read(s+1)
                c=croc.Curve(w1&croc.U128,w1>>128,w2&croc.U128,(w2>>128)&(2**64-1),w2>>192)
                try: mine=croc.calc_impact(read,h,(spec>>8)&0xffff,(spec>>24)&0xff,c,buy,inbase,q,limit)
                except Exception as ex: mine=repr(ex)
                if isinstance(r,str) and len(r)==194:
                    want=tuple(int(r[2+64*i:66+64*i],16) for i in range(3)); want=(want[0]-2**256 if want[0]>=2**255 else want[0], want[1]-2**256 if want[1]>=2**255 else want[1], want[2])
                else: want=r
                print(quote[:6],buy,inbase,q,'OK' if mine==want else ('DIFF',want,mine),file=sys.stderr)
    out['pools'].append({'base':base,'quote':quote,'index':idx,'poolHash':'0x'+h.hex(),'points':pts})
out['slots']={'0x%064x'%k_:v for k_,v in sorted(cache.items())}
name=f'ambient_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(json.dumps(out,sort_keys=True).encode())
print(name, hashlib.sha256(open(name,'rb').read()).hexdigest(), len(cache))

import json,urllib.request,sys
from Crypto.Hash import keccak
URL='https://ethereum-rpc.publicnode.com'
def k(b):
    h=keccak.new(digest_bits=256); h.update(b); return h.digest()
def sel(sig): return k(sig.encode())[:4].hex()
def rpc(method,params):
    return batch([(method,params)])[0]
def batch(reqs):
    body=[{"jsonrpc":"2.0","id":i,"method":m,"params":p} for i,(m,p) in enumerate(reqs)]
    out=[]
    for s in range(0,len(body),50):
        r=urllib.request.Request(URL,data=json.dumps(body[s:s+50]).encode(),headers={'content-type':'application/json','user-agent':'rec/1'})
        res=json.loads(urllib.request.urlopen(r,timeout=60).read())
        res=sorted(res,key=lambda x:x['id'])
        out+=res
    return [x.get('result', {'error':x.get('error')}) for x in out]
def enc_u(v): return '%064x'%(v % 2**256)
def call(to,data,tag): return ("eth_call",[{"to":to,"data":'0x'+data},tag])

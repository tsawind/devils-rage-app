import struct,json,sys,glob
def notes(paths, jpeg=False):
    base=None
    for p in paths:
        d=open(p,'rb').read(); assert d[:4]==b'REC2'; i=4
        while i+4<=len(d):
            L=struct.unpack('<I',d[i:i+4])[0]; i+=4; note=json.loads(d[i:i+L]); i+=L
            J=struct.unpack('<I',d[i:i+4])[0]; i+=4; jp=d[i:i+J]; i+=J
            s=note['status']
            if isinstance(s,str): s=json.loads(s)
            note['status']=s
            yield note, (jp if jpeg else None)

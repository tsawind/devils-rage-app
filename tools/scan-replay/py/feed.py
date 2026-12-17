import sys,struct,io,glob
sys.path.insert(0, __import__('os').path.dirname(__file__))
from rec import notes
from PIL import Image
ps=sorted(glob.glob(sys.argv[1]))
out=sys.stdout.buffer
for n,jp in notes(ps,True):
    im=Image.open(io.BytesIO(jp)).convert('RGB')
    w,h=im.size
    b=im.tobytes('raw','BGRX')
    out.write(struct.pack('<III',n['ms'],w,h)); out.write(b)
out.flush()

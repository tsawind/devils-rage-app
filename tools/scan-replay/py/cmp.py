import sys,json,glob
sys.path.insert(0, __import__('os').path.dirname(__file__))
from rec import notes
rec=[n for n,_ in notes(sorted(glob.glob('/mnt/user-data/uploads/Devils Rage/Scans/scan2-1797522315-00*.bin')))]
rep=[json.loads(l) for l in open(sys.argv[1])]
def summ(name, rows, get):
    run=[r for r in rows if get(r,'ms')>=31688]
    lost=[r for r in run if not get(r,'placed')]
    paused=[r for r in run if get(r,'paused')]
    print(f"{name}: run frames {len(run)}, not placed {len(lost)} ({100*len(lost)/len(run):.0f}%), paused {len(paused)} ({100*len(paused)/len(run):.0f}%), final cov {get(run[-1],'cov')}")
def grec(n,k):
    s=n['status']; p=s.get('pose') or {}; r=s.get('run') or {}
    return {'ms':n['ms'],'placed':p.get('placed'),'paused':r.get('paused'),'cov':r.get('coverage')}[k]
summ('recorded',rec,grec)
summ('replay',rep,lambda r,k:r[k])
# timeline in 1 s buckets
line=''
for a,b in zip(rec,rep):
    if a['ms']<31688: continue
    pa=(a['status'].get('pose') or {}).get('placed'); pb=b['placed']
    line+= ('#' if pa else '.')
line2=''.join('#' if b['placed'] else '.' for b in rep if b['ms']>=31688)
print('rec ',line); print('rep ',line2)
took=[r['took'] for r in rep if r['ms']>=31688]; took.sort()
print('replay step ms median %.1f p90 %.1f max %.1f'%(took[len(took)//2],took[int(len(took)*.9)],took[-1]))

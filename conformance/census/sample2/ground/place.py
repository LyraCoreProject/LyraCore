import re,tomllib,json
from pathlib import Path
def ground(s,row):
    _,tile,u,v,cx,y,z=row
    x=cx-13.5
    old=tomllib.loads(s)['fixtures'][0]['at']
    def replace(m):
        return f"x = {x+float(m[1])-old['x']:.5f}, y = {y+float(m[2])-old['y']:.5f}, z = {z+float(m[3])-old['z']:.5f}"
    s,n=re.subn(r'x = ([-.0-9]+), y = ([-.0-9]+), z = ([-.0-9]+)',replace,s)
    assert n
    s=s.replace(f"map = {old['map']}, x =",f"map = {int(tile[:3])}, x =")
    p=tomllib.loads(s)['fixtures'][0]['at'];assert p['map']==int(tile[:3]) and abs(p['x']-x)<.01
    return s

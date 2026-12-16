"""One participant, one history. Direct ground pursuit on a clear, flat corridor."""
import math
import struct
from collections import Counter
from compare_sample import unpack
from sample_movement import point

def f32(x):
    return struct.unpack('<f',struct.pack('<f',x))[0]

def reach(obj):
    return max(1.5,struct.unpack('<f',struct.pack('<I',obj['values']['field_130']))[0])

def duration(start,end,speed):
    # G3D Vector3::length and Movement::CommonInitializer.
    x,y,z=[f32(a-b) for a,b in zip(start,end)]
    length=f32(math.sqrt(f32(f32(f32(x*x)+f32(y*y))+f32(z*z))))
    return int(f32(1+f32(length*f32(1000/speed))))

def events(trace):
    return [(p['checkpoint'],p['received_after_ms'],p['opcode'],unpack(p['fields'])) for p in trace['packets']]

def radius(obj):
    return struct.unpack('<f',struct.pack('<I',obj['values']['field_129']))[0]

def inspect(rows,case,player,entry,clock=None):
    created={o['guid']:o for step,ms,op,f in rows if op==169 for o in f.get('objects',[]) if o.get('kind') in (2,3) and 'movement' in o}
    actors=[g for g,o in created.items() if o.get('values',{}).get('field_3')==entry and g>>48==0xf130]
    if len(actors)!=1 or player not in created:return {'binding'},[],[]
    actor=actors[0]
    npc=created[actor];mv=npc['movement']
    contact=max(5,f32(f32(reach(npc)+reach(created[player]))+f32(4/3)))-.5
    target=point(created[player]['movement']['position'])
    home=point(mv['position'])
    steps={s['id']:s.get('send',{}).get('movement') for s in case['steps']}
    errors=set();unknown=set();evidence=[]
    reaction=previous=walk=None
    chasing=False
    running=mv['run_speed']
    blockers={}
    walk_mode=False
    extra={f['attacker'] for _,_,op,f in rows if op in (323,330) and f.get('victim')==player and f['attacker']!=actor}
    starts={'opening':0}
    for step in case['steps']:
        starts[step['id']]=starts.get('next',0)
        starts['next']=starts[step['id']]+step['checkpoint']['window_ms']
    if clock:starts.update(clock)
    before_target=target
    old_step=None
    cause=None
    attacks=set()
    pursuit=set()
    for index,(step,ms,op,f) in enumerate(rows):
        if step!=previous:
            old_step,previous=previous,step
            before_target=target
            if steps.get(step):target=point(steps[step])
        if op==766 and f['guid']==actor:running=f['speed']
        if op in (781,782) and f['guid']==actor:walk_mode=op==782
        if op==316 and f.get('guid')==actor and f['reaction']==2:reaction=(step,ms)
        if op==305 and f.get('caster')==actor and f.get('duration',0)>0: blockers[f['spell']]=(step,ms)
        if op==306 and f.get('caster')==actor and f['spell'] in blockers:
            start=blockers.pop(f['spell'])
            if reaction and start[0]==reaction[0] and start[1]<=reaction[1]+100:reaction=(step,ms)
            cause='cast ended'
        if op in (323,330) and f.get('victim')==player:attacks.add(f['attacker'])
        if op==324:
            attacks.discard(f.get('attacker'))
            pursuit.discard(f.get('attacker'))
        if op==221 and f['guid'] in extra and f.get('flags',0)&256 and f.get('destination'):
            if math.dist(point(f['destination']),target)<=contact+.002:
                pursuit.add(f['guid'])
        if op==766 and f['guid']==actor:cause='speed changed'
        if op!=221 or f['guid']!=actor:continue
        pos=point(f['position'])
        if f['kind']==1:
            walk=None
            continue
        if f['kind']!=0 or 'destination' not in f:
            unknown.add('special path');continue
        end=point(f['destination']);run=bool(f['flags']&256)
        speed=running if run else mv['walk_speed']
        if f.get('offsets'):unknown.add('vertices')
        else:
            expected=duration(pos,end,speed)
            if f['duration']!=expected:
                errors.add('speed');evidence.append(('speed',step,f['duration'],expected,speed))
        if not run:
            if not reaction:
                if math.dist(home[:2],end[:2])>5.002:errors.add('wander')
                walk=(pos,end)
            else:
                a,b=radius(npc),radius(created[player])
                backing=math.dist(pos,target)**2-1<.5*min(a,b)
                if not (walk_mode and backing and abs(math.dist(end,target)-(2*b+a+1))<=.002):
                    unknown.add('combat walk');evidence.append(('walk',a,b,math.dist(pos,target),math.dist(end,target)))
            continue
        if walk and math.dist(walk[1],pos)>.002:
            errors.add('missing stop');evidence.append(('stop',step,math.dist(walk[1],pos)))
        walk=None
        if chasing and last==target and cause is None:
            errors.add('uncaused segment')
        if not chasing and reaction:
            lag=starts[step]+ms-starts[reaction[0]]-reaction[1]
            if reaction[0]!=step and reaction[0]==old_step and ms==0 and -1<=lag<=1:
                target=before_target
            if not 0<=lag<=200:
                errors.add('late chase');evidence.append(('lag',step,lag))
        elif not chasing:unknown.add('anchor')
        chasing=True;last=target;cause=None
        r=math.dist(end,target)
        if abs(r-contact)>.002:
            errors.add('endpoint');evidence.append(('end',step,round(r,4),contact,round(math.dist(pos,target),3)))
        elif math.dist(pos,target)>.01:
            scale=contact/math.dist(pos,target)
            projected=tuple(a+scale*(b-a) for a,b in zip(target,pos))
            error=math.dist(projected,end)
            others=extra.intersection(created,attacks|pursuit)
            # A summoned companion can acquire before its first client-visible swing.
            if not others and extra:
                others={g for g in extra.intersection(created) if g>>48==0xf140 and any(
                    phase==step and code==221 and body['guid']==g and abs(t-ms)<=1
                    for phase,t,code,body in rows)}
            if others and error>.002:
                radii=radius(npc)+radius(created[player])
                angle=.3*math.pi*len(others)/(2*radii)
                if error<=2*contact*math.sin(min(angle,math.pi)/2)+.002:continue
            if error>.002:
                errors.add('bearing');evidence.append(('angle',step,round(math.dist(projected,end),4)))
    return errors,unknown,evidence

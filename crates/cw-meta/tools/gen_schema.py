#!/usr/bin/env python3
"""Generate cw-meta/data/{meta,pso}_schema.txt from CodeWalker's MetaTypes.cs / PsoTypes.cs.

usage: gen_schema.py <CodeWalker.Core/GameFiles/MetaTypes dir> <out dir>
"""
import re, sys, os

src, out = sys.argv[1], sys.argv[2]
rd = lambda f: open(os.path.join(src, f), encoding='utf-8-sig').read()

names = {}
for m in re.finditer(r'^\s*(@?\w+)\s*=\s*(\d+),', rd('MetaNames.cs'), re.M):
    names[m.group(1)] = int(m.group(2))

TYPENAME = dict(VECTOR4=0x33, HASH=0x4a, STRING=0x10, POINTER=0x7, USHORT=0x13, UINT=0x15,
                ARRAYINFO=0x100, BYTE=17, FLOAT=33, PsoPOINTER=12)
META_DT = dict(Boolean=1, SignedByte=0x10, UnsignedByte=0x11, SignedShort=0x12, UnsignedShort=0x13,
               SignedInt=0x14, UnsignedInt=0x15, Float=0x21, Float_XYZ=0x33, Float_XYZW=0x34,
               ByteEnum=0x60, IntEnum=0x62, ShortFlags=0x64, IntFlags1=0x63, IntFlags2=0x65,
               Hash=0x4A, Array=0x52, ArrayOfChars=0x40, ArrayOfBytes=0x50, DataBlockPointer=0x59,
               CharPointer=0x44, StructurePointer=7, Structure=5)
PSO_DT = dict(Bool=0, SByte=1, UByte=2, SShort=3, UShort=4, SInt=5, UInt=6, Float=7, Float2=8,
              Float3=9, Float4=0xa, String=0xb, Structure=0xc, Array=0xd, Enum=0xe, Flags=0xf,
              Map=0x10, Float3a=0x14, Float4a=0x15, HFloat=0x1e, Long=0x20)

def tok(t, dt=None):
    t = t.strip()
    if re.fullmatch(r'-?\d+', t):
        return int(t) & 0xFFFFFFFF
    m = re.fullmatch(r'\(MetaName\)\s*(-?\d+)', t)
    if m: return int(m.group(1)) & 0xFFFFFFFF
    m = re.fullmatch(r'\(MetaName\)\s*(?:\(MetaName\))?MetaTypeName\.(\w+)(?:\s*\+\s*(\d+))?', t)
    if m: return TYPENAME[m.group(1)] + int(m.group(2) or 0)
    m = re.fullmatch(r'\(MetaName\)MetaStructureEntryDataType\.(\w+)', t)
    if m: return META_DT[m.group(1)]
    m = re.fullmatch(r'\(MetaName\)MetaName\.(@?\w+)', t)
    if m: return names[m.group(1)]
    m = re.fullmatch(r'MetaName\.(@?\w+)', t)
    if m: return names[m.group(1)]
    m = re.fullmatch(r'\(uint\)?MetaName\.(@?\w+)', t)
    if m: return names[m.group(1)]
    if dt and t.startswith(dt + '.'):
        return (META_DT if dt.startswith('MetaStructure') else PSO_DT)[t.split('.')[1]]
    raise Exception('bad token: ' + t)

def split_args(s):
    args, depth, cur = [], 0, ''
    for ch in s:
        if ch == '(':
            depth += 1
        elif ch == ')':
            depth -= 1
        if ch == ',' and depth == 0:
            args.append(cur); cur = ''
        else:
            cur += ch
    if cur.strip(): args.append(cur)
    return args

def func_body(text, sig):
    i = text.index(sig)
    j = text.index('switch (name)', i)
    # find end of method by brace matching starting from first '{' after signature
    k = text.index('{', i)
    depth, p = 0, k
    while True:
        c = text[p]
        if c == '{': depth += 1
        elif c == '}':
            depth -= 1
            if depth == 0: break
        p += 1
    body = text[j:p]
    body = re.sub(r'/\*.*?\*/', '', body, flags=re.S)
    body = re.sub(r'//[^\n]*', '', body)
    return body

def parse_cases(body):
    # returns list of (case_token, [constructor args], [entry args...])
    res = []
    for m in re.finditer(r'return new (\w+)\(', body):
        # match parentheses of constructor
        start = m.end()
        depth, p = 1, start
        while depth:
            if body[p] == '(': depth += 1
            elif body[p] == ')': depth -= 1
            p += 1
        res.append((m.group(1), body[start:p-1]))
    return res

def entries_of(args, cls):
    out = []
    for a in args:
        a = a.strip()
        m = re.fullmatch(r'new %s\((.*)\)' % cls, a, re.S)
        if not m: raise Exception('bad entry ' + a)
        out.append(split_args(m.group(1)))
    return out

# ---- Meta
mt = rd('MetaTypes.cs')
lines = []
for cls, ctor in parse_cases(func_body(mt, 'public static MetaStructureInfo GetStructureInfo')):
    a = split_args(ctor)
    head, ents = a[:4], a[4:]
    lines.append('S %d %d %d %d' % (tok(head[0]), tok(head[1]), tok(head[2]), tok(head[3])))
    for e in entries_of(ents, 'MetaStructureEntryInfo_s'):
        dtt = e[2].strip().split('.')[-1]
        lines.append('F %d %d %d %d %d %d' % (tok(e[0]), tok(e[1]), META_DT[dtt], tok(e[3]), tok(e[4]), tok(e[5])))
for cls, ctor in parse_cases(func_body(mt, 'public static MetaEnumInfo GetEnumInfo')):
    a = split_args(ctor)
    lines.append('N %d %d' % (tok(a[0]), tok(a[1])))
    for e in entries_of(a[2:], 'MetaEnumEntryInfo_s'):
        lines.append('V %d %d' % (tok(e[0]), int(e[1].strip())))
open(os.path.join(out, 'meta_schema.txt'), 'w', newline='\n').write('\n'.join(lines) + '\n')
print('meta lines', len(lines))

# ---- PSO
pt = rd('PsoTypes.cs')
lines = []
for cls, ctor in parse_cases(func_body(pt, 'public static PsoStructureInfo GetStructureInfo')):
    if cls != 'PsoStructureInfo': continue
    a = split_args(ctor)
    head, ents = a[:4], a[4:]
    lines.append('S %d %d %d %d' % (tok(head[0]), tok(head[1]), tok(head[2]), tok(head[3])))
    for e in entries_of(ents, 'PsoStructureEntryInfo'):
        dtt = e[1].strip().split('.')[-1]
        lines.append('F %d %d %d %d %d' % (tok(e[0]), PSO_DT[dtt], tok(e[2]), tok(e[3]), tok(e[4])))
for cls, ctor in parse_cases(func_body(pt, 'public static PsoEnumInfo GetEnumInfo')):
    if cls != 'PsoEnumInfo': continue
    a = split_args(ctor)
    lines.append('N %d %d' % (tok(a[0]), tok(a[1])))
    for e in entries_of(a[2:], 'PsoEnumEntryInfo'):
        lines.append('V %d %d' % (tok(e[0]), int(e[1].strip())))
open(os.path.join(out, 'pso_schema.txt'), 'w', newline='\n').write('\n'.join(lines) + '\n')
print('pso lines', len(lines))

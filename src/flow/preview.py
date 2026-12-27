"""Read-only CGNS preview. Binary frames: count u32, material + 3 x xyz i16.
The three frames are the surface, a quarter cut and the longitudinal section.
"""
import hashlib, io, itertools, math, pathlib, struct, sys
import h5py
import numpy as np


def clip(poly, axis, sign):
    points = []
    for a, b in zip(poly, [*poly[1:], poly[0]]):
        if sign * a[axis] >= 0:
            points.append(a)
        if a[axis] * b[axis] < 0:
            points.append(a + (b-a)*(a[axis]/(a[axis]-b[axis])))
    return points


def fan(poly, key, stream):
    for j in range(1, len(poly)-1):
        stream.append([key, *poly[0], *poly[j], *poly[j+1]])


def data(g, name, limit):
    # No external links or virtual datasets. Never import scripts from a job.
    for key in name.split('/'):
        if not isinstance(g.get(key, getlink=True), h5py.HardLink):
            raise ValueError('link')
        g = g[key]
    if (g.size > limit or g.dtype.kind not in 'ifu' or g.external or g.is_virtual):
        raise ValueError('dataset')
    return g[()].reshape(-1)


def read(f, axis):
    cols = [data(f, 'Flow/fluid/GridCoordinates/Coordinate'+q+'/ data', 250000) for q in 'XYZ']
    v = np.column_stack(cols).astype(np.float64)
    if not np.isfinite(v).all():
        raise ValueError('nonfinite')
    v -= .5*(v.max(axis=0)+v.min(axis=0))
    v /= np.max(np.abs(v))
    v[np.abs(v)<1e-8] = 0
    # Use the inlet axis, not a project name. Preserve right-handed coordinates.
    if axis == 'y':
        v = np.column_stack((v[:,1], v[:,0], -v[:,2]))
    if axis == 'z':
        v = np.column_stack((v[:,2], v[:,1], -v[:,0]))

    def triangles(name, size):
        conn = data(f, 'Flow/fluid/'+name+'/ElementConnectivity/ data', 720000)
        if conn.min()<1 or conn.max()>len(v) or conn.dtype.kind not in 'iu':
            raise ValueError('index')
        return v[conn.reshape((-1, size))-1]

    full, cut, section = [], [], []
    for key, group in [(0,'Wall'),(1,'inlet'),(2,'outlet'),(3,'symmetry'),(0,'ground')]:
        if group not in f['Flow/fluid']:
            continue
        faces = triangles(group,3)
        if len(faces)+len(full)>150000:
            raise ValueError('surface budget')
        full.extend(np.column_stack([np.full(len(faces),key),faces.reshape((-1,9))]))
        for tri in faces:
            if tri[:,1].max()<=0 or tri[:,2].max()<=0:
                fan(tri, key, cut)
            elif tri[:,1].min()<0 or tri[:,2].min()<0:
                fan(clip(tri,1,-1),key,cut)
                upper = clip(tri,1,1)
                if upper:
                    fan(clip(upper,2,-1),key,cut)
    verts = triangles('fluid_cells',4)
    for plane, side in [(1,2),(2,1)]:
        dist = verts[:,:,plane]
        for tet in verts[(dist.min(1)<0)&(dist.max(1)>=0)]:
            pts = [a for a in tet if a[plane]==0]
            for a,b in itertools.combinations(tet,2):
                if a[plane]*b[plane]<0:
                    pts.append(a+(b-a)*(a[plane]/(a[plane]-b[plane])))
            if len(pts)<3:
                continue
            centre = np.mean(pts,0)
            pts.sort(key=lambda a:math.atan2(a[side]-centre[side],a[0]-centre[0]))
            fan(clip(pts,side,1),4,cut)
            if plane==2:
                fan(pts,4,section)
    return full,cut,section


def main():
    with pathlib.Path(sys.argv[1]).open('rb') as src:
        buf = src.read(64*1024*1024+1)
    if len(buf)>64*1024*1024 or hashlib.sha256(buf).hexdigest()!=sys.argv[2]:
        raise ValueError('digest')
    with h5py.File(io.BytesIO(buf),'r') as f:
        frames = read(f,sys.argv[3])
    for frame in frames:
        if len(frame)>240000:
            raise ValueError('preview budget')
        a = np.asarray(frame,dtype=float).reshape((-1,10))
        a[:,1:] *= 30000
        sys.stdout.buffer.write(struct.pack('<I',len(a)))
        sys.stdout.buffer.write(np.rint(a).astype('<i2').tobytes())


if __name__ == '__main__':
    main()

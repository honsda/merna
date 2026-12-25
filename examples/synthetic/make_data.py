"""Generate the synthetic example dataset: dem.tif, rivers.geojson, lakes.geojson.

The output files are checked in, so `merna build scene.toml` runs without running
this script. Regenerate them with:

    python make_data.py

Layout: a 7.2 km x 5.4 km tile in Web Mercator (EPSG:3857), 30 m blocks ->
240 x 180 blocks. A main river meanders from the north into the sea on the
south coast; two tributaries join it; one lake sits in the valley. The DEM is
15 m (two samples per block, tiled, deflate), the vector layers are WGS84
GeoJSON so the builder reprojects them.
"""
import json
import numpy as np
import rasterio
from rasterio.transform import from_origin
from pyproj import Transformer

W, H = 7200.0, 5400.0          # scene extent, metres in EPSG:3857
RES = 15.0                     # DEM sample size (two samples per 30 m block)
SX, SY = int(W / RES), int(H / RES)

xs = (np.arange(SX) + 0.5) * RES
ys = H - (np.arange(SY) + 0.5) * RES     # row 0 is the north edge
X, Y = np.meshgrid(xs, ys)
u, v = X / W, Y / H                      # 0..1, v = 0 at the south edge


def smooth(t):
    t = np.clip(t, 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def river_u(vv):
    """Longitude fraction of the main river centre line at northing fraction vv."""
    return 0.5 + 0.07 * np.sin(6.0 * np.pi * vv) + 0.03 * np.sin(13.0 * np.pi * vv)


# --- DEM -----------------------------------------------------------------
base = 12.0 + 300.0 * v ** 1.5
ridge = 140.0 * np.exp(-((u - (0.22 + 0.06 * np.sin(5.0 * v))) / 0.10) ** 2) * smooth((v - 0.25) / 0.6)
valley = np.exp(-((u - river_u(v)) / 0.055) ** 2)
floor = 18.0 + 55.0 * v ** 1.2
elev = base + ridge
elev = elev * (1.0 - valley) + floor * valley
elev -= 70.0 * smooth((0.17 - v) / 0.17)          # south coast drops below sea level
elev = elev.astype(np.float32)

profile = dict(driver="GTiff", height=SY, width=SX, count=1, dtype="float32",
               crs="EPSG:3857", transform=from_origin(0.0, H, RES, RES),
               nodata=-9999.0, compress="deflate", tiled=True,
               blockxsize=128, blockysize=128)
with rasterio.open("dem.tif", "w", **profile) as dst:
    dst.write(elev, 1)

to_wgs84 = Transformer.from_crs("EPSG:3857", "EPSG:4326", always_xy=True)


def lonlat(px, py):
    lon, lat = to_wgs84.transform(px, py)
    return [round(lon, 7), round(lat, 7)]


def line(vs, us, q):
    return {
        "type": "Feature",
        "properties": {"name": "synthetic", "Q": round(float(q), 1)},
        "geometry": {"type": "LineString",
                     "coordinates": [lonlat(uu * W, vv * H) for uu, vv in zip(us, vs)]},
    }


# --- rivers (geometry order is upstream -> downstream) ---------------------
main_v = np.linspace(1.0, 0.17, 70)
main = line(main_v, river_u(main_v), 200.0)

t1 = np.linspace(0.62, 0.50, 14)
t1_u = 0.85 + (river_u(0.50) - 0.85) * smooth((0.62 - t1) / 0.12)
trib1 = line(t1, t1_u, 18.0)

t2 = np.linspace(0.42, 0.32, 14)
t2_u = 0.12 + (river_u(0.32) - 0.12) * smooth((0.42 - t2) / 0.10)
trib2 = line(t2, t2_u, 25.0)

rivers = {"type": "FeatureCollection", "features": [main, trib1, trib2]}
with open("rivers.geojson", "w", encoding="utf-8") as fh:
    json.dump(rivers, fh, indent=1)

# --- lake ------------------------------------------------------------------
lv = 0.68
cx, cy = float(river_u(lv)) * W, lv * H
ring = []
for a in np.linspace(0.0, 2.0 * np.pi, 25)[:-1]:
    ring.append(lonlat(cx + 260.0 * np.cos(a), cy + 170.0 * np.sin(a)))
ring.append(ring[0])
lake = {
    "type": "FeatureCollection",
    "features": [{
        "type": "Feature",
        "properties": {"name": "Synthetic lake", "AreaSqKm": round(np.pi * 260 * 170 / 1e6, 2)},
        "geometry": {"type": "Polygon", "coordinates": [ring]},
    }],
}
with open("lakes.geojson", "w", encoding="utf-8") as fh:
    json.dump(lake, fh, indent=1)

print(f"dem.tif {SX}x{SY} {elev.min():.1f}..{elev.max():.1f} m; "
      f"rivers {len(rivers['features'])} features; lake at ({cx:.0f}, {cy:.0f})")

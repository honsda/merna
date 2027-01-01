use crate::world::WorldMap;

pub fn smooth_heights(w: &mut WorldMap, passes: u32) {
    let (wu, hu) = (w.width as usize, w.height as usize);
    if wu < 3 || hu < 3 || passes == 0 {
        return;
    }
    let n = wu * hu;
    let min_y = w.min_y() as f32;
    let max_y = w.max_y() as f32;
    let mut src = w.heights.clone();
    let mut tmp = vec![0f32; n];
    let kernel = |a: f32, b: f32, c: f32| a * 0.25 + b * 0.5 + c * 0.25;
    for _ in 0..passes {
        // Horizontal.
        for z in 0..hu {
            let row = z * wu;
            for x in 0..wu {
                let l = src[row + x.saturating_sub(1)];
                let m = src[row + x];
                let r = src[row + (x + 1).min(wu - 1)];
                tmp[row + x] = kernel(l, m, r);
            }
        }
        // Vertical.
        for z in 0..hu {
            let zu = z.saturating_sub(1);
            let zd = (z + 1).min(hu - 1);
            for x in 0..wu {
                src[z * wu + x] = kernel(tmp[zu * wu + x], tmp[z * wu + x], tmp[zd * wu + x]);
            }
        }
    }
    for i in 0..n {
        let was_wet = w.water[i] > w.heights[i];
        let h = src[i].clamp(min_y, max_y);
        w.heights[i] = h;
        if was_wet {
            // Keep the old water sheet, but never leave a wet column with water below the land.
            w.water[i] = w.water[i].max(h);
        } else if w.water[i] > h {
            w.water[i] = h;
        }
    }
}

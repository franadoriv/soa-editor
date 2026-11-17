//! NMDM motions (Ninja's NJS_MOTION) and their key interpolation.
//!
//! Header: mdata +0, frame count +4, type +8 (channels: 1 position, 2 angles, 0x20 16-bit angles,
//! 0x2000 quaternion, 4 scale), inp_fn +0x0A (low bits: channels per node; 0xC0: spline). mdata holds
//! one record per object in walk order (objects with eval flag 0x40 have none): n key-table pointers,
//! then n key counts. Rules from extern/ninja/src/ninja/ninja.c (fn_80293B4C, fn_8029557C,
//! fn_802951D4) and nj-03_ninja.inc (fn_802939C4, fn_80293F20); the interpolator tables at
//! 0x803469F8.. hold fn_802946D0/fn_80293F20 for vectors, fn_80294360 for angles and fn_80294210 for
//! 16-bit angles. The game calls fn_802947CC(1), so angle keys interpolate by their full 32-bit
//! difference.

use super::Res;

#[allow(dead_code)] // inp is kept raw beside the decoded channel count and spline flag
pub struct Motion<'a> {
    pub r: Res<'a>,
    pub mdata: usize,
    pub frames: u32,
    pub kind: u16,
    pub inp: u16,
    pub channels: usize,
    pub spline: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Rot {
    Angles([i32; 3]),
    Quat([f32; 4]),
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Keys {
    pub pos: Option<[f32; 3]>,
    pub rot: Option<Rot>,
    pub scl: Option<[f32; 3]>,
}

pub fn parse(r: Res) -> Result<Motion, String> {
    let mdata = r.ptr(0)?.ok_or("motion without data")?;
    let frames = r.u32(4)?;
    let kind = r.u16(8)?;
    let inp = r.u16(10)?;
    let channels = (inp & !0xC0) as usize;
    if channels == 0 || channels > 16 {
        return Err(format!("implausible channel count {channels}"));
    }
    Ok(Motion { r, mdata, frames, kind, inp, channels, spline: inp & 0xC0 != 0 })
}

/// fn_802939C4: the last key whose frame <= t, the next key (wrapping to the first) and the fraction.
fn search(r: &Res, table: usize, stride: usize, count: usize, t: f32, frame16: bool) -> Result<(usize, usize, f32), String> {
    let frame = |i: usize| -> Result<u32, String> {
        if frame16 { r.u16(table + i * stride).map(|v| v as u32) } else { r.u32(table + i * stride) }
    };
    let key = if t <= 0.0 { 0 } else { t as u32 };
    let (mut lo, mut hi) = (0usize, count);
    while hi - lo > 1 {
        let mid = (lo + hi) >> 1;
        if key >= frame(mid)? { lo = mid } else { hi = mid }
    }
    let next = if lo + 1 < count { lo + 1 } else { 0 };
    let fa = frame(lo)?;
    let d = if frame16 { (frame(next)? as u16 as i16 as i32) - (fa as u16 as i16 as i32) } else { frame(next)?.wrapping_sub(fa) as i32 };
    let frac = if d > 0 { (t - fa as f32) / d as f32 } else { t - fa as f32 };
    Ok((table + lo * stride, table + next * stride, frac))
}

impl<'a> Motion<'a> {
    fn table(&self, record: usize, ch: usize) -> Result<Option<(usize, usize)>, String> {
        let base = self.mdata + record * self.channels * 8;
        let keys = self.r.ptr(base + 4 * ch)?;
        let count = self.r.u32(base + 4 * self.channels + 4 * ch)? as usize;
        Ok(match keys {
            Some(k) if count > 0 => Some((k, count)),
            _ => None,
        })
    }

    fn vector(&self, table: usize, count: usize, t: f32) -> Result<[f32; 3], String> {
        let r = &self.r;
        if self.spline {
            // fn_80293F20: cyclic Catmull-Rom over keys i-1, i, i+1, i+2
            let (lo, _, _) = search(r, table, 16, count, t, false)?;
            let i = (lo - table) / 16;
            let k = |j: usize| table + (j % count) * 16;
            let (k0, k1, k2) = (k(i + count - 1), k(i + 1), k(i + 2));
            let kf = r.u32(lo)?;
            let d = r.u32(k1)?.wrapping_sub(kf) as i32;
            let u = (t - kf as f32) / if d > 0 { d as f32 } else { 1.0 };
            let (u2, u3) = (u * u, u * u * u);
            let b0 = 0.5 * ((-u3 + 2.0 * u2) - u);
            let b1 = 1.0 + (1.5 * u3 - 2.5 * u2);
            let b2 = 0.5 * u + (-1.5 * u3 + 2.0 * u2);
            let b3 = 0.5 * (u3 - u2);
            let mut out = [0.0; 3];
            for (c, o) in out.iter_mut().enumerate() {
                let f = |base: usize| r.f32(base + 4 + 4 * c);
                *o = b3 * f(k2)? + b2 * f(k1)? + b0 * f(k0)? + b1 * f(lo)?;
            }
            Ok(out)
        } else {
            // fn_802946D0
            let (lo, hi, frac) = search(r, table, 16, count, t, false)?;
            let mut out = [0.0; 3];
            for (c, o) in out.iter_mut().enumerate() {
                let a = r.f32(lo + 4 + 4 * c)?;
                *o = a + frac * (r.f32(hi + 4 + 4 * c)? - a);
            }
            Ok(out)
        }
    }

    /// Keys of one object record at frame t.
    pub fn sample(&self, record: usize, t: f32) -> Result<Keys, String> {
        let mut keys = Keys::default();
        let mut ch = 0;
        let take = |ch: &mut usize| -> Result<Option<(usize, usize)>, String> {
            if *ch >= self.channels {
                return Err("motion type needs more channels than inp_fn declares".into());
            }
            let t = self.table(record, *ch);
            *ch += 1;
            t
        };
        if self.kind & 1 != 0
            && let Some((tb, n)) = take(&mut ch)? {
                keys.pos = Some(self.vector(tb, n, t)?);
            }
        if self.kind & 2 != 0 {
            if let Some((tb, n)) = take(&mut ch)? {
                // fn_80294360 with lbl_80347E68 = 1
                let (lo, hi, frac) = search(&self.r, tb, 16, n, t, false)?;
                let mut a = [0; 3];
                for (c, o) in a.iter_mut().enumerate() {
                    let l = self.r.i32(lo + 4 + 4 * c)?;
                    let h = self.r.i32(hi + 4 + 4 * c)?;
                    *o = (frac * h.wrapping_sub(l) as f32 + l as f32) as i32;
                }
                keys.rot = Some(Rot::Angles(a));
            }
        } else if self.kind & 0x20 != 0 {
            if let Some((tb, n)) = take(&mut ch)? {
                // fn_80294210: u16 frame, three s16 angles
                let (lo, hi, frac) = search(&self.r, tb, 8, n, t, true)?;
                let mut a = [0; 3];
                for (c, o) in a.iter_mut().enumerate() {
                    let l = self.r.i16(lo + 2 + 2 * c)?;
                    let h = self.r.i16(hi + 2 + 2 * c)?;
                    *o = (frac * h.wrapping_sub(l) as f32 + l as f32) as i16 as i32;
                }
                keys.rot = Some(Rot::Angles(a));
            }
        } else if self.kind & 0x2000 != 0
            && let Some((tb, n)) = take(&mut ch)? {
                // fn_80294770: u32 frame, four floats, fn_80291CF8 = C_QUATSlerp
                let (lo, hi, frac) = search(&self.r, tb, 20, n, t, false)?;
                let mut a = [0.0; 4];
                let mut b = [0.0; 4];
                for c in 0..4 {
                    a[c] = self.r.f32(lo + 4 + 4 * c)?;
                    b[c] = self.r.f32(hi + 4 + 4 * c)?;
                }
                keys.rot = Some(Rot::Quat(slerp(a, b, frac)));
            }
        if self.kind & 4 != 0
            && let Some((tb, n)) = take(&mut ch)? {
                keys.scl = Some(self.vector(tb, n, t)?);
            }
        Ok(keys)
    }

    /// Key-row size of each channel this motion's type uses, in channel order.
    fn strides(&self) -> Vec<usize> {
        let mut s = Vec::new();
        if self.kind & 1 != 0 {
            s.push(16);
        }
        if self.kind & 2 != 0 {
            s.push(16);
        } else if self.kind & 0x20 != 0 {
            s.push(8);
        } else if self.kind & 0x2000 != 0 {
            s.push(20);
        }
        if self.kind & 4 != 0 {
            s.push(16);
        }
        s
    }

    /// Check that `records` object records fit and their key tables are bounded.
    pub fn validate(&self, records: usize) -> Result<(), String> {
        let strides = self.strides();
        if strides.len() > self.channels {
            return Err("motion type needs more channels than inp_fn declares".into());
        }
        for rec in 0..records {
            for (ch, &stride) in strides.iter().enumerate() {
                if let Some((tb, n)) = self.table(rec, ch)? {
                    if n > 100_000 {
                        return Err("implausible key count".into());
                    }
                    self.r.d.get(tb..tb + n * stride).ok_or("key table outside the motion")?;
                }
            }
        }
        Ok(())
    }
}

/// C_QUATSlerp (x, y, z, w).
pub fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mut cos = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut b = b;
    if cos < 0.0 {
        cos = -cos;
        b = b.map(|v| -v);
    }
    let (wa, wb) = if cos > 0.9999 {
        (1.0 - t, t)
    } else {
        let theta = cos.acos();
        let s = theta.sin();
        (((1.0 - t) * theta).sin() / s, (t * theta).sin() / s)
    };
    [0, 1, 2, 3].map(|i| wa * a[i] + wb * b[i])
}

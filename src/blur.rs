//! 画面の撮影とぼかし
//!
//! 開いた瞬間の画面を撮り、その場でぼかす。壁紙を変えても、動く壁紙でも同じように使える。

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;

/// BGRA の画像
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// 画面の指定した範囲を撮る(物理ピクセル)
pub fn capture(rc: RECT) -> Option<Image> {
    let w = (rc.right - rc.left) as usize;
    let h = (rc.bottom - rc.top) as usize;
    unsafe {
        let screen = GetDC(HWND::default());
        let mem = CreateCompatibleDC(screen);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // 上から下の並び
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let result = match CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(hbm) => {
                let old = SelectObject(mem, hbm);
                let ok = BitBlt(mem, 0, 0, w as i32, h as i32, screen, rc.left, rc.top, SRCCOPY).is_ok();
                let img = if ok && !bits.is_null() {
                    let mut px = std::slice::from_raw_parts(bits as *const u8, w * h * 4).to_vec();
                    // 透明度は不透明にそろえる
                    for a in px.iter_mut().skip(3).step_by(4) {
                        *a = 255;
                    }
                    Some(Image { w, h, px })
                } else {
                    None
                };
                SelectObject(mem, old);
                let _ = DeleteObject(hbm);
                img
            }
            Err(_) => None,
        };
        let _ = DeleteDC(mem);
        ReleaseDC(HWND::default(), screen);
        result
    }
}

/// ぼかす。sigma は物理ピクセルでのぼかしの強さ(CSS の blur(Npx) とおおよそ同じ)。
/// 速さのため、半分に縮めてからぼかす(描く時に元の大きさへ引き伸ばす)。
pub fn blur(img: Image, sigma: f32) -> Image {
    if sigma < 0.5 {
        return img;
    }
    let f = 2usize;
    let t0 = std::time::Instant::now();
    let mut small = downscale(&img, f);
    let t_down = t0.elapsed();
    // 箱型のぼかしを3回重ねると、ガウスぼかしに近くなる。
    // 3回重ねた時の広がりは sqrt(r(r+1)) なので、目標の強さから r を逆算する。
    let t = sigma / f as f32;
    let r = (((1.0 + 4.0 * t * t).sqrt() - 1.0) / 2.0).round().max(1.0) as usize;
    for _ in 0..3 {
        box_h(&mut small, r);
        box_v(&mut small, r);
    }
    if std::env::var("WL_BLURTIME").is_ok() {
        println!("  縮小 {:?} / ぼかし {:?} (r={r})", t_down, t0.elapsed() - t_down);
    }
    small
}

fn downscale(img: &Image, f: usize) -> Image {
    let w = img.w / f;
    let h = img.h / f;
    let mut px = vec![0u8; w * h * 4];
    let n = (f * f) as u32;
    for y in 0..h {
        for x in 0..w {
            let mut s = [0u32; 3];
            for dy in 0..f {
                let row = (y * f + dy) * img.w;
                for dx in 0..f {
                    let i = (row + x * f + dx) * 4;
                    s[0] += img.px[i] as u32;
                    s[1] += img.px[i + 1] as u32;
                    s[2] += img.px[i + 2] as u32;
                }
            }
            let o = (y * w + x) * 4;
            px[o] = (s[0] / n) as u8;
            px[o + 1] = (s[1] / n) as u8;
            px[o + 2] = (s[2] / n) as u8;
            px[o + 3] = 255;
        }
    }
    Image { w, h, px }
}

/// 横方向の箱型ぼかし(端は端の色を伸ばす)。1行ずつ、3色まとめて足し引きする
fn box_h(img: &mut Image, r: usize) {
    let w = img.w;
    let inv = recip(r);
    let last = w as isize - 1;
    let mut line = vec![0u8; w * 4];
    for y in 0..img.h {
        let row = &img.px[y * w * 4..(y + 1) * w * 4];
        let at = |x: isize| (x.clamp(0, last) as usize) * 4;
        let mut sum = [0u32; 3];
        for x in -(r as isize)..=r as isize {
            let i = at(x);
            sum[0] += row[i] as u32;
            sum[1] += row[i + 1] as u32;
            sum[2] += row[i + 2] as u32;
        }
        for x in 0..w {
            let o = x * 4;
            line[o] = ((sum[0] * inv) >> 16) as u8;
            line[o + 1] = ((sum[1] * inv) >> 16) as u8;
            line[o + 2] = ((sum[2] * inv) >> 16) as u8;
            line[o + 3] = 255;
            let a = at(x as isize + r as isize + 1);
            let b = at(x as isize - r as isize);
            for c in 0..3 {
                sum[c] = sum[c] + row[a + c] as u32 - row[b + c] as u32;
            }
        }
        img.px[y * w * 4..(y + 1) * w * 4].copy_from_slice(&line);
    }
}

/// 縦方向の箱型ぼかし。列ごとに飛び飛びに読むと遅いので、
/// 全部の列の合計を1行分持ち、上から1行ずつ足し引きする
fn box_v(img: &mut Image, r: usize) {
    let (w, h) = (img.w, img.h);
    let stride = w * 4;
    let inv = recip(r);
    let last = h as isize - 1;
    let src = img.px.clone();
    let row = |y: isize| &src[(y.clamp(0, last) as usize) * stride..][..stride];
    let mut sum = vec![0u32; stride];
    for y in -(r as isize)..=r as isize {
        for (s, &p) in sum.iter_mut().zip(row(y)) {
            *s += p as u32;
        }
    }
    for y in 0..h {
        let out = &mut img.px[y * stride..(y + 1) * stride];
        for (o, &s) in out.iter_mut().zip(&sum) {
            *o = ((s * inv) >> 16) as u8;
        }
        let add = row(y as isize + r as isize + 1);
        let sub = row(y as isize - r as isize);
        for i in 0..stride {
            sum[i] = sum[i] + add[i] as u32 - sub[i] as u32;
        }
    }
    // 透明度は不透明のまま(合計÷幅 で 255 になる)
}

/// 「÷(2r+1)」を「×inv して 16 ビット右へずらす」に置き換えるための値(割り算は遅いため)。
/// 合計は最大 255×(2r+1) なので、×inv しても u32 に収まる(r が 60 未満の範囲)。
fn recip(r: usize) -> u32 {
    let d = (2 * r + 1) as u32;
    (65536 + d - 1) / d
}

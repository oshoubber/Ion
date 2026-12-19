fn main() {
    let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut vec = vec![0u8, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = vec![];
    for n in sizes {
        let mut blob = vec![];
        for i in [40u32, n, n * 2, 0x200001, 0, n * n * 4, 0, 0, 0, 0] {
            blob.extend(i.to_le_bytes())
        }
        for j in (0..n).rev() {
            for i in 0..n {
                let mut c = [0.; 4];
                for a in 0..4 {
                    for b in 0..4 {
                        let x = (i as f64 + (a as f64 + 0.5) / 4.) / n as f64 - 0.5;
                        let y = (j as f64 + (b as f64 + 0.5) / 4.) / n as f64 - 0.5;
                        let u = (x - y) * 0.707;
                        let v = (x + y) * 0.707;
                        let body = u > -0.20
                            && u < 0.608
                            && v.abs()
                                < if u > 0.324 {
                                    0.162 * ((0.608 - u) / 0.284).powf(0.76)
                                } else {
                                    0.20 * (1. - ((u + 0.01) / 0.57).powi(2)).sqrt()
                                }
                            && (u - 0.17).hypot(v) > 0.098;
                        let wing = u > -0.318
                            && u < 0.092
                            && v.abs() < 0.37 - 1.62 * (u + 0.25).powi(2)
                            && v.abs() > 0.21;
                        let flame = ((u + 0.365) * 0.58).hypot(v) < 0.082
                            || u < -0.35 && u > -0.58 && v.abs() < 0.39 * (u + 0.58);
                        if body || wing || flame {
                            let col = if flame {
                                [255., 110. + (u + 0.6) * 330., 105.]
                            } else if wing {
                                [157., 128., 255.]
                            } else if u > 0.324 - 0.36 * v * v {
                                [255., 94. + (0.17 - v) * 230., 133. + (0.17 - v) * 190.]
                            } else if u > 0.285 - 0.36 * v * v {
                                [81., 118., 191.]
                            } else {
                                [110. + (0.2 - v) * 315., 247. + v * 41., 255.]
                            };
                            for k in 0..3 {
                                c[k] += col[k]
                            }
                            c[3] += 1.;
                        }
                    }
                }
                for k in (0..3).rev() {
                    blob.push((c[k] / c[3]) as u8)
                }
                blob.push((c[3] * 255. / 16.) as u8)
            }
        }
        blob.resize(blob.len() + (n.div_ceil(32) * 4 * n) as usize, 0);
        vec.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        vec.extend((blob.len() as u32).to_le_bytes());
        vec.extend(((6 + 16 * sizes.len() + data.len()) as u32).to_le_bytes());
        data.extend(blob)
    }
    vec.extend(data);
    std::fs::write("assets/rocket.ico", vec).unwrap()
}

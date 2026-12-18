pub fn render_hero_bgra(width: usize, height: usize) -> Vec<u8> {
    let w = width.max(1);
    let h = height.max(1);
    let mut out = vec![0u8; w * h * 4];
    let fw = w as f32;
    let fh = h as f32;

    let cx = fw * 0.50;
    let cy = fh * 0.44;
    let unit = fw.min(fh);

    let stars: &[(f32, f32, f32, f32)] = &[
        (0.14, 0.12, 1.0, 0.55),
        (0.82, 0.10, 1.2, 0.70),
        (0.28, 0.20, 0.8, 0.40),
        (0.73, 0.24, 1.0, 0.50),
        (0.11, 0.34, 0.9, 0.45),
        (0.89, 0.32, 1.1, 0.60),
        (0.19, 0.58, 1.0, 0.50),
        (0.84, 0.56, 0.9, 0.45),
        (0.25, 0.72, 1.2, 0.65),
        (0.77, 0.70, 0.8, 0.40),
        (0.15, 0.84, 1.0, 0.45),
        (0.66, 0.81, 1.1, 0.55),
        (0.42, 0.14, 0.8, 0.35),
        (0.58, 0.76, 0.9, 0.40),
        (0.91, 0.64, 0.8, 0.35),
        (0.08, 0.66, 0.8, 0.35),
    ];

    let cos_t = 0.866_f32;
    let sin_t = -0.500_f32;

    for y in 0..h {
        let fy = y as f32 + 0.5;
        let v = fy / fh;

        let base_r = 10.0 + 6.0 * (1.0 - (v - 0.44).abs() * 1.4).max(0.0);
        let base_g = 17.0 + 18.0 * (1.0 - (v - 0.44).abs() * 1.3).max(0.0);
        let base_b = 14.0 + 12.0 * (1.0 - (v - 0.44).abs() * 1.3).max(0.0);

        for x in 0..w {
            let fx = x as f32 + 0.5;
            let dx = fx - cx;
            let dy = fy - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let norm_d = dist / (unit * 0.55).max(1.0);

            let mut r = base_r;
            let mut g = base_g;
            let mut b = base_b;

            let nebula = (-norm_d * norm_d * 1.8).exp();
            r += 8.0 * nebula;
            g += 46.0 * nebula;
            b += 28.0 * nebula;

            let rx = dx * cos_t - dy * sin_t;
            let ry = dx * sin_t + dy * cos_t;

            let disk_r = ((rx / (unit * 0.39)).powi(2) + (ry / (unit * 0.115)).powi(2)).sqrt();
            let ring_outer = (-((disk_r - 1.0) * 6.5).powi(2)).exp();
            let ring_inner = (-((disk_r - 0.68) * 7.5).powi(2)).exp();
            let disk_glow = (-((disk_r - 0.88) * 3.0).powi(2)).exp();

            let angle_boost = 0.72 + 0.28 * (rx / (unit * 0.40).max(1.0)).clamp(-1.0, 1.0);
            let disk_energy = (ring_outer * 0.85 + ring_inner * 0.65 + disk_glow * 0.35) * angle_boost;
            r += 42.0 * disk_energy;
            g += 195.0 * disk_energy;
            b += 118.0 * disk_energy;

            let jet_perp = rx.abs() / (unit * 0.045 + ry.abs() * 0.14).max(1.0);
            let jet_len = (ry.abs() / (unit * 0.58).max(1.0)).min(2.0);
            let jet = (-jet_perp * jet_perp * 1.9).exp() * (-jet_len * jet_len * 1.35).exp();
            r += 34.0 * jet;
            g += 148.0 * jet;
            b += 132.0 * jet;

            let orbit_r = dist / (unit * 0.34).max(1.0);
            let orbit = (-((orbit_r - 1.0) * 28.0).powi(2)).exp() * 0.22;
            r += 90.0 * orbit;
            g += 225.0 * orbit;
            b += 155.0 * orbit;

            let core = (-(dist / (unit * 0.115).max(1.0)).powi(2) * 1.9).exp();
            let hot_core = (-(dist / (unit * 0.045).max(1.0)).powi(2) * 2.2).exp();
            r += 60.0 * core + 165.0 * hot_core;
            g += 210.0 * core + 150.0 * hot_core;
            b += 140.0 * core + 145.0 * hot_core;

            let grid_step = (unit * 0.11).max(14.0);
            let gx = (fx % grid_step).min(grid_step - (fx % grid_step));
            let gy = (fy % grid_step).min(grid_step - (fy % grid_step));
            if gx < 0.7 || gy < 0.7 {
                let fade = (1.0 - norm_d * 0.65).clamp(0.0, 1.0) * 0.06;
                r += 76.0 * fade;
                g += 224.0 * fade;
                b += 118.0 * fade;
            }

            let idx = (y * w + x) * 4;
            out[idx] = b.clamp(0.0, 255.0) as u8;
            out[idx + 1] = g.clamp(0.0, 255.0) as u8;
            out[idx + 2] = r.clamp(0.0, 255.0) as u8;
            out[idx + 3] = 255;
        }
    }

    for &(sx, sy, sr, intensity) in stars {
        let px = sx * fw;
        let py = sy * fh;
        let radius = (sr * (unit / 180.0).clamp(0.75, 1.75)).max(0.8);
        let rad_i = (radius * 2.5).ceil() as isize;
        let cx_i = px.round() as isize;
        let cy_i = py.round() as isize;
        for dy in -rad_i..=rad_i {
            let yy = cy_i + dy;
            if yy < 0 || yy >= h as isize {
                continue;
            }
            for dx in -rad_i..=rad_i {
                let xx = cx_i + dx;
                if xx < 0 || xx >= w as isize {
                    continue;
                }
                let d2 = ((xx as f32 + 0.5 - px).powi(2) + (yy as f32 + 0.5 - py).powi(2))
                    / (radius * radius);
                let glow = (-d2 * 1.8).exp() * intensity;
                if glow > 0.01 {
                    let idx = (yy as usize * w + xx as usize) * 4;
                    out[idx] = (f32::from(out[idx]) + 210.0 * glow).min(255.0) as u8;
                    out[idx + 1] = (f32::from(out[idx + 1]) + 248.0 * glow).min(255.0) as u8;
                    out[idx + 2] = (f32::from(out[idx + 2]) + 225.0 * glow).min(255.0) as u8;
                }
            }
        }
    }

    out
}



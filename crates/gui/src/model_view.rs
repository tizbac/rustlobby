// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Software 3D rendering of unit models (3DO/DAE meshes) into egui, with an
//! optional texture atlas built from game archive textures.

use std::collections::HashMap;

use egui::{Color32, Mesh, TextureHandle};
use lobby_unitsync::model3do::Mesh3d;

/// Texture atlas plus per-texture uv rectangles (0..1).
pub struct Atlas {
    pub tex: TextureHandle,
    pub rects: HashMap<String, (f32, f32, f32, f32)>,
}

const CELL: usize = 256;
const COLS: usize = 4;

/// Build an atlas texture from decoded images, one cell per image.
pub fn build_atlas(
    ctx: &egui::Context,
    images: Vec<(String, egui::ColorImage)>,
) -> Option<Atlas> {
    if images.is_empty() {
        return None;
    }
    let rows = images.len().div_ceil(COLS).min(8);
    let w = COLS * CELL;
    let h = rows * CELL;
    let mut buf = vec![Color32::TRANSPARENT; w * h];
    let mut rects = HashMap::new();
    for (i, (name, img)) in images.iter().enumerate() {
        let cx = (i % COLS) * CELL;
        let cy = (i / COLS) * CELL;
        if cy >= h {
            break;
        }
        // fit into cell preserving aspect
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        if iw <= 0.0 || ih <= 0.0 {
            continue;
        }
        let scale = (CELL as f32 / iw).min(CELL as f32 / ih);
        let dw = (iw * scale) as usize;
        let dh = (ih * scale) as usize;
        let ox = cx + (CELL - dw) / 2;
        let oy = cy + (CELL - dh) / 2;
        let src = img.as_raw();
        for y in 0..dh {
            for x in 0..dw {
                let sx = ((x as f32 / scale as f32) as usize).min(img.width() as usize - 1);
                let sy = ((y as f32 / scale as f32) as usize).min(img.height() as usize - 1);
                let si = (sy * img.width() as usize + sx) * 4;
                buf[(oy + y) * w + ox + x] = Color32::from_rgba_unmultiplied(
                    src[si],
                    src[si + 1],
                    src[si + 2],
                    src[si + 3],
                );
            }
        }
        rects.insert(
            name.clone(),
            (
                ox as f32 / w as f32,
                oy as f32 / h as f32,
                dw as f32 / w as f32,
                dh as f32 / h as f32,
            ),
        );
    }
    let mut rgba: Vec<u8> = Vec::with_capacity(w * h * 4);
    for c in &buf {
        rgba.push(c.r());
        rgba.push(c.g());
        rgba.push(c.b());
        rgba.push(c.a());
    }
    let tex = ctx.load_texture(
        "unit_model_atlas",
        egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba),
        egui::TextureOptions::LINEAR,
    );
    Some(Atlas { tex, rects })
}

/// Draw a mesh with drag-rotation state supplied by the caller (yaw/pitch/zoom
/// mutated in place are NOT handled here; the caller passes current values).
pub fn draw_mesh(
    painter: &egui::Painter,
    rect: egui::Rect,
    mesh: &Mesh3d,
    atlas: Option<&Atlas>,
    yaw: f32,
    pitch: f32,
    zoom: f32,
) {
    if mesh.verts.is_empty() {
        return;
    }
    // bounds
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for v in &mesh.verts {
        for k in 0..3 {
            min[k] = min[k].min(v[k]);
            max[k] = max[k].max(v[k]);
        }
    }
    let cx = (min[0] + max[0]) / 2.0;
    let cy = (min[1] + max[1]) / 2.0;
    let cz = (min[2] + max[2]) / 2.0;
    // Tight bounding sphere around the mesh center so every model (flat or
    // tall) fills the preview canvas without clipping.
    let radius = mesh
        .verts
        .iter()
        .map(|v| {
            let dx = v[0] - cx;
            let dy = v[1] - cy;
            let dz = v[2] - cz;
            (dx * dx + dy * dy + dz * dz).sqrt()
        })
        .fold(1.0f32, f32::max);
    let scale = (rect.width().min(rect.height()) * 0.42 * zoom) / radius;
    let (cyaw, syaw) = (yaw.cos(), yaw.sin());
    let (cpit, spit) = (pitch.cos(), pitch.sin());
    let center = rect.center();

    let mut tverts: Vec<[f32; 3]> = Vec::with_capacity(mesh.verts.len());
    let mut screen: Vec<egui::Pos2> = Vec::with_capacity(mesh.verts.len());
    for v in &mesh.verts {
        let x = v[0] - cx;
        let y = v[1] - cy;
        let z = v[2] - cz;
        let x1 = x * cyaw - z * syaw;
        let z1 = x * syaw + z * cyaw;
        let y2 = y * cpit - z1 * spit;
        let z2 = y * spit + z1 * cpit;
        tverts.push([x1, y2, z2]);
        screen.push(egui::pos2(
            center.x + x1 * scale,
            center.y - y2 * scale,
        ));
    }
    let light = [-0.4f32, 0.8f32, 0.45f32];
    let mut tris: Vec<(f32, egui::Mesh)> = Vec::with_capacity(mesh.tris.len());
    for t in &mesh.tris {
        if t.v[0] as usize >= mesh.verts.len()
            || t.v[1] as usize >= mesh.verts.len()
            || t.v[2] as usize >= mesh.verts.len()
        {
            continue;
        }
        let a = t.v[0] as usize;
        let b = t.v[1] as usize;
        let c = t.v[2] as usize;
        let depth = (tverts[a][2] + tverts[b][2] + tverts[c][2]) / 3.0;
        // normal in view space for shading
        let e1 = [
            tverts[b][0] - tverts[a][0],
            tverts[b][1] - tverts[a][1],
            tverts[b][2] - tverts[a][2],
        ];
        let e2 = [
            tverts[c][0] - tverts[a][0],
            tverts[c][1] - tverts[a][1],
            tverts[c][2] - tverts[a][2],
        ];
        let n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
        let dot = (n[0] * light[0] + n[1] * light[1] + n[2] * light[2]) / nl;
        let shade = (0.55 + 0.45 * dot.abs()).clamp(0.3, 1.0);

        let mut m = match atlas {
            Some(at) => Mesh::with_texture(at.tex.id()),
            None => Mesh::default(),
        };
        let base = m.vertices.len() as u32;
        for (k, idx) in [a, b, c].iter().enumerate() {
            let uv = if let Some(at) = atlas {
                let (rx, ry, rw, rh) = at
                    .rects
                    .get(&t.texture)
                    .copied()
                    .unwrap_or((0.0, 0.0, 0.0, 0.0));
                if rw > 0.0 {
                    let (mu, mv) = if !mesh.uvs.is_empty() && (t.uv[k] as usize) < mesh.uvs.len() {
                        let uvv = mesh.uvs[t.uv[k] as usize];
                        (uvv[0].clamp(0.0, 1.0), 1.0 - uvv[1].clamp(0.0, 1.0))
                    } else {
                        let u = (mesh.verts[*idx][0] - min[0]) / (max[0] - min[0]).max(1e-6);
                        let v = (mesh.verts[*idx][2] - min[2]) / (max[2] - min[2]).max(1e-6);
                        (u, 1.0 - v)
                    };
                    (rx + mu * rw, ry + mv * rh)
                } else {
                    (0.5, 0.5)
                }
            } else {
                (0.0, 0.0)
            };
            let color = if atlas.is_some() {
                let s = (shade * 255.0) as u8;
                Color32::from_rgb(s, s, s)
            } else {
                let s = (shade * 235.0) as u8;
                Color32::from_rgb(s, (s as f32 * 0.97) as u8, (s as f32 * 0.9) as u8)
            };
            m.vertices.push(egui::epaint::Vertex {
                pos: screen[*idx],
                uv: egui::pos2(uv.0, uv.1),
                color,
            });
        }
        m.indices.push(base);
        m.indices.push(base + 1);
        m.indices.push(base + 2);
        tris.push((depth, m));
    }
    // far first so nearer triangles paint over
    tris.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, m) in tris {
        painter.add(egui::Shape::mesh(m));
    }
}